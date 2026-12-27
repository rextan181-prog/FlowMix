//! Nonblocking native bridge: the disk/policy worker can wait for MTA, but
//! the MTA never waits for the worker. Deadline and cancellation travel with
//! each request; stale requests cannot invoke a setter.
use crate::policy::{NativeFault, NativeIo, Observation};
use crate::schema::{NativeValue, Scope, Stamp};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    mpsc::{self, Receiver, SyncSender, TryRecvError},
    Arc,
};
use std::time::{Duration, Instant};

const LIVE: u8 = 0;
const CLAIMED: u8 = 1;
const AFTER_CLAIM: u8 = 2;
const CANCELED_UNCLAIMED: u8 = 3;
const REVOKED_AFTER_CLAIM: u8 = 4;
#[derive(Clone, Debug)]
pub struct Permit {
    state: Arc<AtomicU8>,
    deadline: Option<Instant>,
    review: bool,
}
impl Default for Permit {
    fn default() -> Self {
        Self {
            state: Arc::new(AtomicU8::new(LIVE)),
            deadline: None,
            review: false,
        }
    }
}
impl Permit {
    pub fn bounded(timeout: Duration) -> Option<Self> {
        Some(Self {
            state: Arc::new(AtomicU8::new(LIVE)),
            deadline: Some(Instant::now().checked_add(timeout)?),
            review: false,
        })
    }
    /// One-shot explicit review uses the same atomic permit state but a
    /// tighter worker-clock ticket deadline, enforced at the native claim.
    pub(crate) fn for_review_until(&self, deadline: Instant) -> Self {
        Self {
            state: self.state.clone(),
            deadline: Some(self.deadline.map_or(deadline, |d| d.min(deadline))),
            review: true,
        }
    }
    pub fn revoke(&self) {
        loop {
            let old = self.state.load(Ordering::SeqCst);
            let next = match old {
                LIVE => CANCELED_UNCLAIMED,
                CLAIMED | AFTER_CLAIM => REVOKED_AFTER_CLAIM,
                _ => return,
            };
            if self
                .state
                .compare_exchange(old, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                return;
            }
        }
    }
    pub fn active(&self) -> bool {
        self.state.load(Ordering::SeqCst) < CANCELED_UNCLAIMED
            && self.deadline.is_none_or(|d| Instant::now() < d)
    }
    pub fn never_claimed(&self) -> bool {
        matches!(self.state.load(Ordering::SeqCst), LIVE | CANCELED_UNCLAIMED)
    }
    /// Ordinary release cancels only a setter not yet claimed. If it already
    /// started, keep readback/commit possible so a confirmed owner can restore.
    pub fn cancel_unclaimed(&self) -> bool {
        self.state
            .compare_exchange(LIVE, CANCELED_UNCLAIMED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}
/// Adapter must call claim after all potentially slow native preflight reads,
/// immediately before its one setter. Once claimed, cancellation cannot undo
/// a native call; failed/late completion is uncertain evidence.
pub struct WriteGuard<'a> {
    permit: &'a Permit,
    deadline: Instant,
}
pub struct WriteClaim<'a> {
    permit: &'a Permit,
}
impl Drop for WriteClaim<'_> {
    fn drop(&mut self) {
        let _ = self.permit.state.compare_exchange(
            CLAIMED,
            AFTER_CLAIM,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
}
impl WriteGuard<'_> {
    pub fn is_explicit_review(&self) -> bool {
        self.permit.review
    }

    pub fn claim(&self) -> Option<WriteClaim<'_>> {
        if !self.permit.active() || Instant::now() >= self.deadline {
            return None;
        }
        self.permit
            .state
            .compare_exchange(LIVE, CLAIMED, Ordering::SeqCst, Ordering::SeqCst)
            .ok()?;
        // Deadline may have elapsed between check and CAS; no setter yet.
        if Instant::now() >= self.deadline
            || self.permit.deadline.is_some_and(|d| Instant::now() >= d)
        {
            self.permit.revoke();
            return None;
        }
        Some(WriteClaim {
            permit: self.permit,
        })
    }
}
pub trait MtaNativeIo {
    fn observe(&mut self, scope: &Scope) -> Result<Option<Observation>, NativeFault>;
    fn write_guarded(
        &mut self,
        expected: &Observation,
        intended: NativeValue,
        stamp: &Stamp,
        guard: &WriteGuard<'_>,
    ) -> Result<(), NativeFault>;
}
enum NativeCall {
    Observe(Scope, SyncSender<Result<Option<Observation>, NativeFault>>),
    Write(
        Box<Observation>,
        NativeValue,
        Stamp,
        SyncSender<Result<(), NativeFault>>,
    ),
}
struct Request {
    deadline: Instant,
    permit: Permit,
    call: NativeCall,
}
pub struct BridgeNativeIo {
    tx: SyncSender<Request>,
    timeout: Duration,
    permit: Permit,
}
pub struct NativeMailbox {
    rx: Receiver<Request>,
}
pub fn bridge(timeout: Duration) -> (BridgeNativeIo, NativeMailbox) {
    let (tx, rx) = mpsc::sync_channel(1);
    (
        BridgeNativeIo {
            tx,
            timeout,
            permit: Permit::default(),
        },
        NativeMailbox { rx },
    )
}
impl BridgeNativeIo {
    pub fn use_permit(&mut self, permit: Permit) {
        self.permit = permit;
    }
    fn request<T>(
        &self,
        make: impl FnOnce(SyncSender<Result<T, NativeFault>>) -> NativeCall,
    ) -> Result<T, NativeFault> {
        if !self.permit.active() {
            return Err(NativeFault("native operation canceled"));
        }
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or(NativeFault("native deadline overflow"))?;
        let (reply, result) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request {
                deadline,
                permit: self.permit.clone(),
                call: make(reply),
            })
            .map_err(|_| NativeFault("native mailbox unavailable"))?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        match result.recv_timeout(remaining) {
            Ok(value) => value,
            Err(_) => {
                // A late/scheduled request may be queued. Revocation is shared
                // with the MTA; a setter already in progress is still uncertain.
                self.permit.revoke();
                Err(NativeFault("native operation result unconfirmed"))
            }
        }
    }
}
impl NativeIo for BridgeNativeIo {
    fn observe(&mut self, scope: &Scope) -> Result<Option<Observation>, NativeFault> {
        self.request(|reply| NativeCall::Observe(scope.clone(), reply))
    }
    fn write_verified(
        &mut self,
        expected: &Observation,
        intended: NativeValue,
        stamp: &Stamp,
    ) -> Result<(), NativeFault> {
        self.request(|reply| {
            NativeCall::Write(Box::new(expected.clone()), intended, stamp.clone(), reply)
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Poll {
    Empty,
    Disconnected,
    Handled,
}
impl NativeMailbox {
    /// Service at most one call; no blocking on channel or disk. The native
    /// adapter must verify exact scope, same-value events, and current epoch
    /// again immediately in write_verified; the bridge is not that proof.
    pub fn service_one(&self, native: &mut impl MtaNativeIo) -> Poll {
        let request = match self.rx.try_recv() {
            Ok(request) => request,
            Err(TryRecvError::Empty) => return Poll::Empty,
            Err(TryRecvError::Disconnected) => return Poll::Disconnected,
        };
        let valid = || request.permit.active() && Instant::now() < request.deadline;
        match request.call {
            NativeCall::Observe(scope, reply) => {
                let result = if valid() {
                    native.observe(&scope)
                } else {
                    Err(NativeFault("stale native observation request"))
                };
                let _ = reply.try_send(result);
            }
            NativeCall::Write(expected, intended, stamp, reply) => {
                let result = if valid() {
                    native.write_guarded(
                        &expected,
                        intended,
                        &stamp,
                        &WriteGuard {
                            permit: &request.permit,
                            deadline: request.deadline,
                        },
                    )
                } else {
                    Err(NativeFault("stale native write request"))
                };
                let result = if result.is_ok()
                    && expected.value() != intended
                    && request.permit.never_claimed()
                {
                    Err(NativeFault(
                        "native adapter acknowledged without setter claim",
                    ))
                } else {
                    result
                };
                let _ = reply.try_send(result);
            }
        }
        Poll::Handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        schema::Field,
        tests::{scope, value},
    };
    use std::{thread, time::Duration};
    struct Fake {
        observed: Observation,
        writes: usize,
    }
    impl MtaNativeIo for Fake {
        fn observe(&mut self, _: &Scope) -> Result<Option<Observation>, NativeFault> {
            Ok(Some(self.observed.clone()))
        }
        fn write_guarded(
            &mut self,
            expected: &Observation,
            intended: NativeValue,
            _: &Stamp,
            guard: &WriteGuard<'_>,
        ) -> Result<(), NativeFault> {
            if &self.observed != expected {
                return Err(NativeFault("external changed"));
            }
            let _claim = guard.claim().ok_or(NativeFault("native claim denied"))?;
            self.writes += 1;
            self.observed.value = intended;
            Ok(())
        }
    }
    fn fake() -> Fake {
        Fake {
            observed: Observation {
                scope: scope(Field::Volume, "instance"),
                value: value(0.8),
                run: "run-a".into(),
                external_generation: 1,
                topology_generation: 1,
                app_key: "music.exe".into(),
            },
            writes: 0,
        }
    }
    fn stamp() -> Stamp {
        Stamp {
            run: "run-a".into(),
            operation: 1,
            external_generation: 1,
            topology_generation: 1,
            policy_generation: 1,
        }
    }
    fn service(mailbox: &NativeMailbox, native: &mut Fake) {
        let cutoff = Instant::now() + Duration::from_secs(2);
        while mailbox.service_one(native) == Poll::Empty {
            assert!(Instant::now() < cutoff);
            thread::yield_now();
        }
    }
    #[test]
    fn canceled_queued_write_never_touches_native() {
        let (mut bridge, mailbox) = bridge(Duration::from_secs(1));
        let permit = Permit::default();
        bridge.use_permit(permit.clone());
        let mut native = fake();
        let start = native.observed.clone();
        let t = thread::spawn(move || bridge.write_verified(&start, value(0.2), &stamp()));
        permit.revoke();
        // either canceled before enqueue or service drains a stale request
        let cutoff = Instant::now() + Duration::from_secs(2);
        while !t.is_finished() && Instant::now() < cutoff {
            mailbox.service_one(&mut native);
            thread::yield_now();
        }
        assert!(t.join().unwrap().is_err());
        assert_eq!(native.writes, 0);
    }
    #[test]
    fn expired_write_drained_after_timeout_is_never_executed() {
        let (mut bridge, mailbox) = bridge(Duration::from_millis(5));
        let mut native = fake();
        let start = native.observed.clone();
        assert!(bridge.write_verified(&start, value(0.2), &stamp()).is_err());
        assert_eq!(mailbox.service_one(&mut native), Poll::Handled);
        assert_eq!(native.writes, 0);
    }
    #[test]
    fn external_change_after_queue_rejected_by_exact_preflight() {
        let (mut bridge, mailbox) = bridge(Duration::from_secs(1));
        let mut native = fake();
        let start = native.observed.clone();
        let task = thread::spawn(move || bridge.write_verified(&start, value(0.2), &stamp()));
        native.observed.external_generation += 1;
        service(&mailbox, &mut native);
        assert!(task.join().unwrap().is_err());
        assert_eq!(native.writes, 0);
    }
    #[test]
    fn fresh_request_roundtrip_and_idle_poll() {
        let (mut bridge, mailbox) = bridge(Duration::from_secs(1));
        let mut native = fake();
        assert_eq!(mailbox.service_one(&mut native), Poll::Empty);
        let scope = native.observed.scope.clone();
        let task = thread::spawn(move || {
            let start = bridge.observe(&scope).unwrap().unwrap();
            bridge.write_verified(&start, value(0.2), &stamp())
        });
        service(&mailbox, &mut native);
        service(&mailbox, &mut native);
        assert!(task.join().unwrap().is_ok());
        assert_eq!(native.writes, 1);
        assert_eq!(native.observed.value, value(0.2));
    }
    #[test]
    fn permit_revoked_during_preflight_cannot_claim_setter() {
        struct BarrierNative {
            started: SyncSender<()>,
            proceed: Receiver<()>,
            writes: usize,
        }
        impl MtaNativeIo for BarrierNative {
            fn observe(&mut self, _: &Scope) -> Result<Option<Observation>, NativeFault> {
                Ok(None)
            }
            fn write_guarded(
                &mut self,
                _: &Observation,
                _: NativeValue,
                _: &Stamp,
                guard: &WriteGuard<'_>,
            ) -> Result<(), NativeFault> {
                self.started.send(()).unwrap();
                self.proceed.recv_timeout(Duration::from_secs(2)).unwrap();
                let _claim = guard
                    .claim()
                    .ok_or(NativeFault("claim canceled during preflight"))?;
                self.writes += 1;
                Ok(())
            }
        }
        let (mut bridge, mailbox) = bridge(Duration::from_secs(2));
        let permit = Permit::default();
        bridge.use_permit(permit.clone());
        let (a, b) = mpsc::sync_channel(1);
        let (c, d) = mpsc::sync_channel(1);
        let mut native = BarrierNative {
            started: a,
            proceed: d,
            writes: 0,
        };
        let start = fake().observed;
        let worker = thread::spawn(move || bridge.write_verified(&start, value(0.2), &stamp()));
        let cancel = thread::spawn(move || {
            b.recv_timeout(Duration::from_secs(2)).unwrap();
            permit.revoke();
            c.send(()).unwrap();
        });
        let cutoff = Instant::now() + Duration::from_secs(2);
        while mailbox.service_one(&mut native) == Poll::Empty {
            assert!(Instant::now() < cutoff);
            thread::yield_now();
        }
        cancel.join().unwrap();
        assert!(worker.join().unwrap().is_err());
        assert_eq!(native.writes, 0);
    }
    #[test]
    fn ticket_deadline_in_native_permit_prevents_expired_setter() {
        let (mut bridge, mailbox) = bridge(Duration::from_secs(1));
        let permit = Permit::default().for_review_until(Instant::now());
        bridge.use_permit(permit);
        let mut native = fake();
        let start = native.observed.clone();
        assert!(bridge.write_verified(&start, value(0.2), &stamp()).is_err());
        assert_eq!(mailbox.service_one(&mut native), Poll::Empty);
        assert_eq!(native.writes, 0);
    }
}
