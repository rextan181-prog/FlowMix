//! Dedicated serial disk/policy worker. Submission and completion polling are
//! nonblocking for MTA/UI. Actual native calls are serviced on MTA via bridge.
use crate::{
    bridge::{bridge, NativeMailbox, Permit},
    policy::{
        Begin, Coordinator, Outcome, PolicyError, PolicyToken, Reason, ReviewAction, ReviewTicket,
    },
    schema::{LegacyCandidate, NativeValue, Scope, Snapshot},
    store::{JournalIo, JournalStore, Loaded},
};
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    thread,
    time::{Duration, Instant},
};
const QUEUE_LIMIT: usize = 16;
#[derive(Clone, Debug)]
pub enum Job {
    Effect {
        scope: Scope,
        epoch: u64,
        explicit_rearm: bool,
        intended: NativeValue,
    },
    Restore {
        scope: Scope,
        epoch: u64,
    },
    ManualOverride {
        scope: Scope,
    },
    Snapshot,
    Evidence,
    Observe {
        scope: Scope,
    },
    OfferReview {
        scope: Scope,
        expected_revision: u64,
        suspend_current_owner: bool,
        action: ReviewAction,
    },
    OfferLegacyReview {
        hint: LegacyCandidate,
        scope: Scope,
        expected_revision: u64,
    },
    ConfirmReview {
        ticket: u64,
    },
}
#[derive(Clone, Debug)]
pub enum Reply {
    Outcome(Outcome),
    Unissued, // exact cancellation before any setter/with no ownership pending
    Effect {
        outcome: Outcome,
        baseline: Option<NativeValue>,
    },
    ManualAcknowledged(bool),
    Snapshot(Snapshot),
    Evidence(Loaded),
    Observation(Option<crate::policy::Observation>),
    Review(Option<ReviewProposal>),
}
#[derive(Clone, Debug)]
pub struct ReviewProposal {
    pub ticket: u64,
    pub scope: Scope,
    pub current: NativeValue,
    pub baseline: NativeValue,
    pub revision: u64,
    pub expires_in_secs: u64,
    pub legacy: bool,
    pub action: ReviewAction,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerFault {
    QueueFull,
    Closed,
    Expired,
    Initialization,
    Policy(PolicyError),
}
struct Request {
    job: Job,
    permit: Permit,
    reply: SyncSender<Result<Reply, WorkerFault>>,
}
pub struct Pending {
    permit: Permit,
    rx: Receiver<Result<Reply, WorkerFault>>,
}
impl Pending {
    /// Runtime must revoke immediately on manual/topology/policy change; the
    /// worker's later tombstone is only persistent evidence, not the live barrier.
    pub fn revoke(&self) {
        self.permit.revoke();
    }
    pub fn cancel_unclaimed(&self) -> bool {
        self.permit.cancel_unclaimed()
    }
    pub fn poll(&self) -> Option<Result<Reply, WorkerFault>> {
        match self.rx.try_recv() {
            Ok(reply) => Some(reply),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(WorkerFault::Closed)),
        }
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.permit.revoke();
    }
}
pub struct Worker {
    tx: SyncSender<Request>,
}
impl Worker {
    pub fn spawn<I, F>(
        open: F,
        run: String,
        native_timeout: Duration,
    ) -> Result<(Self, NativeMailbox), std::io::Error>
    where
        I: JournalIo + Send + 'static,
        F: FnOnce() -> Result<JournalStore<I>, WorkerFault> + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<Request>(QUEUE_LIMIT);
        let (native, mailbox) = bridge(native_timeout);
        thread::Builder::new()
            .name("flowmix-recovery-journal".into())
            .spawn(move || {
                let init = open().and_then(|store| {
                    Coordinator::new(store, native, run).map_err(WorkerFault::Policy)
                });
                let mut coordinator = init;
                let mut state = WorkerState::default();
                let start = Instant::now();
                while let Ok(request) = rx.recv() {
                    let result = if !request.permit.active() {
                        if matches!(request.job, Job::Effect { .. }) {
                            Ok(Reply::Unissued)
                        } else {
                            Err(WorkerFault::Expired)
                        }
                    } else {
                        match &mut coordinator {
                            Err(e) => Err(e.clone()),
                            Ok(c) => {
                                c.native_mut().use_permit(request.permit.clone());
                                execute(c, &mut state, request.job, start, &request.permit)
                                    .map_err(WorkerFault::Policy)
                            }
                        }
                    };
                    // A failed caller cannot accidentally grant another write;
                    // native permit was revoked if caller disappeared.
                    let _ = request.reply.try_send(result);
                }
            })?;
        Ok((Self { tx }, mailbox))
    }
    #[cfg(windows)]
    pub fn spawn_disk(
        root: std::path::PathBuf,
        run: String,
        native_timeout: Duration,
    ) -> Result<(Self, NativeMailbox), std::io::Error> {
        Self::spawn_disk_with_archive_count(root, run, native_timeout)
            .map(|(worker, mailbox, _)| (worker, mailbox))
    }
    #[cfg(windows)]
    pub fn spawn_disk_with_archive_count(
        root: std::path::PathBuf,
        run: String,
        native_timeout: Duration,
    ) -> Result<
        (
            Self,
            NativeMailbox,
            std::sync::Arc<std::sync::atomic::AtomicUsize>,
        ),
        std::io::Error,
    > {
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let worker_count = count.clone();
        let (worker, mailbox) = Self::spawn(
            move || {
                let mut io =
                    crate::disk::DiskIo::open(&root).map_err(|_| WorkerFault::Initialization)?;
                io.archive_uncommitted_legacy()
                    .map_err(|_| WorkerFault::Initialization)?;
                let retained = io
                    .unconfirmed_archive_count()
                    .map_err(|_| WorkerFault::Initialization)?;
                worker_count.store(retained, std::sync::atomic::Ordering::Release);
                let mut store = JournalStore::new(io);
                store
                    .migrate_legacy()
                    .map_err(|_| WorkerFault::Initialization)?;
                Ok(store)
            },
            run,
            native_timeout,
        )?;
        Ok((worker, mailbox, count))
    }
    /// Deadline includes queue delay and disk work before any native call.
    pub fn submit(&self, job: Job, timeout: Duration) -> Result<Pending, WorkerFault> {
        let permit = Permit::bounded(timeout).ok_or(WorkerFault::Expired)?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request {
                job,
                permit: permit.clone(),
                reply,
            })
            .map_err(|e| match e {
                TrySendError::Full(_) => WorkerFault::QueueFull,
                TrySendError::Disconnected(_) => WorkerFault::Closed,
            })?;
        Ok(Pending { permit, rx })
    }
}
#[derive(Default)]
struct WorkerState {
    tokens: BTreeMap<Scope, (u64, PolicyToken)>,
    review: BTreeMap<u64, ReviewTicket>,
}
const REVIEW_TTL: u64 = 20;
impl WorkerState {
    fn proposal(&mut self, ticket: Option<ReviewTicket>, now: u64) -> Reply {
        let Some(t) = ticket else {
            return Reply::Review(None);
        };
        self.review
            .retain(|_, old| old.expires_at() >= now && old.scope() != t.scope());
        let p = ReviewProposal {
            ticket: t.nonce(),
            scope: t.scope().clone(),
            current: t.current_value(),
            baseline: t.desired_value(),
            revision: t.revision(),
            expires_in_secs: t.expires_at().saturating_sub(now),
            legacy: t.legacy_hint().is_some(),
            action: t.action(),
        };
        self.review.insert(p.ticket, t);
        Reply::Review(Some(p))
    }
}
fn execute<I: JournalIo>(
    c: &mut Coordinator<I, crate::bridge::BridgeNativeIo>,
    state: &mut WorkerState,
    job: Job,
    start: Instant,
    permit: &Permit,
) -> Result<Reply, PolicyError> {
    let now = start.elapsed().as_secs();
    let tokens = &mut state.tokens;
    match job {
        Job::Snapshot => Ok(Reply::Snapshot(c.snapshot()?)),
        Job::Evidence => Ok(Reply::Evidence(c.read_evidence()?)),
        Job::Observe { scope } => Ok(Reply::Observation(c.review_observe(&scope))),
        Job::OfferReview {
            scope,
            expected_revision,
            suspend_current_owner,
            action,
        } => {
            if c.snapshot()?.revision != expected_revision {
                return Ok(Reply::Review(None));
            }
            if suspend_current_owner {
                tokens.remove(&scope);
                c.suspend_for_review(&scope);
            }
            let ticket = match action {
                ReviewAction::Restore => c.offer_review(&scope, now, REVIEW_TTL)?,
                ReviewAction::AcknowledgeCurrent => c.offer_acknowledge(&scope, now, REVIEW_TTL)?,
            }
            .filter(|t| t.revision() == expected_revision);
            Ok(state.proposal(ticket, start.elapsed().as_secs()))
        }
        Job::OfferLegacyReview {
            hint,
            scope,
            expected_revision,
        } => {
            if c.snapshot()?.revision != expected_revision {
                return Ok(Reply::Review(None));
            }
            let ticket = c
                .offer_legacy_review(&hint, &scope, now, REVIEW_TTL)?
                .filter(|t| t.revision() == expected_revision);
            Ok(state.proposal(ticket, start.elapsed().as_secs()))
        }
        Job::ConfirmReview { ticket } => {
            let Some(t) = state.review.remove(&ticket) else {
                return Ok(Reply::Outcome(Outcome::NoWrite(Reason::ExpiredTicket)));
            };
            let deadline = start
                .checked_add(Duration::from_secs(t.expires_at()))
                .ok_or(PolicyError::CounterExhausted)?;
            c.native_mut().use_permit(permit.for_review_until(deadline));
            Ok(Reply::Outcome(c.confirm_review(t, now)?))
        }
        Job::ManualOverride { scope } => {
            tokens.remove(&scope);
            state.review.retain(|_, t| t.scope() != &scope);
            Ok(Reply::ManualAcknowledged(c.manual_override(&scope)))
        }
        Job::Effect {
            scope,
            epoch,
            explicit_rearm,
            intended,
        } => {
            let token = match tokens.get(&scope) {
                Some((e, token)) if *e == epoch => Some(token.clone()),
                _ => c
                    .authorize_scope(&scope, epoch, explicit_rearm)?
                    .inspect(|token| {
                        tokens.insert(scope.clone(), (epoch, token.clone()));
                    }),
            };
            let Some(token) = token else {
                return Ok(Reply::Outcome(Outcome::NoWrite(Reason::NoLease)));
            };
            let (outcome, baseline) = match c.begin_effect(&token, intended)? {
                Begin::End(outcome) => {
                    if !permit.active()
                        && permit.never_claimed()
                        && c.snapshot()?.get(&scope).is_none_or(|e| e.phase.terminal())
                    {
                        tokens.remove(&scope);
                        return Ok(Reply::Unissued);
                    }
                    (outcome, None)
                }
                Begin::Prepared(prepared) => {
                    let baseline = prepared.baseline();
                    let outcome = c.finish((*prepared).clone());
                    if !permit.active()
                        && permit.never_claimed()
                        && c.cancel_unissued_first(&prepared)
                    {
                        tokens.remove(&scope);
                        return Ok(Reply::Unissued);
                    }
                    let baseline = matches!(outcome, Outcome::Owned(_)).then_some(baseline);
                    (outcome, baseline)
                }
            };
            Ok(Reply::Effect { outcome, baseline })
        }
        Job::Restore { scope, epoch } => {
            let Some((_, token)) = tokens.get(&scope).filter(|(e, _)| *e == epoch) else {
                return Ok(Reply::Outcome(Outcome::NoWrite(Reason::NoLease)));
            };
            let result = match c.begin_restore(token)? {
                Begin::End(outcome) => outcome,
                Begin::Prepared(prepared) => c.finish(*prepared),
            };
            if matches!(
                result,
                Outcome::Restored(_) | Outcome::AlreadyDesired | Outcome::Superseded
            ) {
                tokens.remove(&scope);
            }
            Ok(Reply::Outcome(result))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bridge::{MtaNativeIo, Poll, WriteGuard},
        policy::{NativeFault, Observation},
        schema::{Field, Stamp},
        store::fake::{FakeIo, WriteFailure},
        tests::{scope, value},
    };
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Instant,
    };
    struct Fake {
        observed: Observation,
        writes: usize,
        review_writes: usize,
        store_writes: Arc<AtomicUsize>,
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
                return Err(NativeFault("native changed"));
            }
            assert!(
                self.store_writes.load(Ordering::SeqCst) > self.writes * 2,
                "durable prepare before every setter"
            );
            let _claim = guard.claim().ok_or(NativeFault("claim denied"))?;
            self.writes += 1;
            if guard.is_explicit_review() {
                self.review_writes += 1;
            }
            self.observed.value = intended;
            Ok(())
        }
    }
    struct CountingIo {
        inner: FakeIo,
        writes: Arc<AtomicUsize>,
    }
    impl JournalIo for CountingIo {
        fn read_slot(
            &mut self,
            s: crate::store::Slot,
        ) -> Result<Option<Vec<u8>>, crate::store::IoFault> {
            self.inner.read_slot(s)
        }
        fn write_slot(
            &mut self,
            s: crate::store::Slot,
            b: &[u8],
        ) -> Result<(), crate::store::IoFault> {
            self.inner.write_slot(s, b)?;
            self.writes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
    fn setup(failure: Option<WriteFailure>) -> (Worker, NativeMailbox, Fake) {
        let s = scope(Field::Volume, "session");
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let (w, m) = Worker::spawn(
            move || {
                Ok(JournalStore::new(CountingIo {
                    inner: FakeIo {
                        fail: failure,
                        ..Default::default()
                    },
                    writes: c,
                }))
            },
            "run-a".into(),
            Duration::from_secs(1),
        )
        .unwrap();
        let n = Fake {
            observed: Observation {
                scope: s,
                value: value(0.8),
                run: "run-a".into(),
                external_generation: 1,
                topology_generation: 1,
                app_key: "music.exe".into(),
            },
            writes: 0,
            review_writes: 0,
            store_writes: count,
        };
        (w, m, n)
    }
    fn drive(p: &Pending, m: &NativeMailbox, n: &mut Fake) -> Result<Reply, WorkerFault> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = p.poll() {
                return result;
            }
            assert!(Instant::now() < deadline);
            if m.service_one(n) == Poll::Empty {
                thread::yield_now();
            }
        }
    }
    fn effect(n: &Fake, t: &Worker) -> Pending {
        t.submit(
            Job::Effect {
                scope: n.observed.scope.clone(),
                epoch: 1,
                explicit_rearm: true,
                intended: value(0.2),
            },
            Duration::from_secs(2),
        )
        .unwrap()
    }
    #[test]
    fn actual_policy_roundtrip_through_serial_worker_and_mta() {
        let (w, m, mut n) = setup(None);
        assert!(matches!(
            drive(&effect(&n, &w), &m, &mut n),
            Ok(Reply::Effect {
                outcome: Outcome::Owned(_),
                baseline: Some(_)
            })
        ));
        assert_eq!(n.writes, 1);
        let p = w
            .submit(
                Job::Restore {
                    scope: n.observed.scope.clone(),
                    epoch: 1,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&p, &m, &mut n),
            Ok(Reply::Outcome(Outcome::Restored(_)))
        ));
        assert_eq!(n.observed.value, value(0.8));
        assert_eq!(n.writes, 2);
    }
    #[test]
    fn disk_failure_before_prepare_never_writes_native() {
        let (w, m, mut n) = setup(Some(WriteFailure::BeforeTemp));
        assert!(drive(&effect(&n, &w), &m, &mut n).is_err());
        assert_eq!(n.writes, 0);
        assert_eq!(n.observed.value, value(0.8));
    }
    #[test]
    fn canceled_operation_stays_read_only_even_while_worker_waits() {
        let (w, m, mut n) = setup(None);
        let p = effect(&n, &w);
        p.revoke();
        let _ = drive(&p, &m, &mut n);
        assert_eq!(n.writes, 0);
    }
    #[test]
    fn manual_override_is_durable_and_old_effect_epoch_cannot_rearm() {
        let (w, m, mut n) = setup(None);
        assert!(matches!(
            drive(&effect(&n, &w), &m, &mut n),
            Ok(Reply::Effect {
                outcome: Outcome::Owned(_),
                baseline: Some(_)
            })
        ));
        n.observed.external_generation += 1;
        n.observed.value = value(0.5);
        let p = w
            .submit(
                Job::ManualOverride {
                    scope: n.observed.scope.clone(),
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&p, &m, &mut n),
            Ok(Reply::ManualAcknowledged(true))
        ));
        let p = w
            .submit(
                Job::Restore {
                    scope: n.observed.scope.clone(),
                    epoch: 1,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&p, &m, &mut n),
            Ok(Reply::Outcome(Outcome::NoWrite(Reason::NoLease)))
        ));
        assert_eq!(n.writes, 1);
        assert_eq!(n.observed.value, value(0.5));
    }
    #[test]
    fn cancel_after_durable_first_prepare_before_setter_terminalizes_and_rearms() {
        let (w, m, mut n) = setup(None);
        let pending = effect(&n, &w);
        let cutoff = Instant::now() + Duration::from_secs(2);
        while m.service_one(&mut n) == Poll::Empty {
            assert!(Instant::now() < cutoff);
            thread::yield_now();
        }
        // Exactly the first observation was serviced. Wait for disk receipt
        // while deliberately not servicing second native observation/setter.
        while n.store_writes.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < cutoff);
            thread::yield_now();
        }
        assert!(pending.cancel_unclaimed());
        assert!(matches!(drive(&pending, &m, &mut n), Ok(Reply::Unissued)));
        assert_eq!(n.writes, 0);
        let evidence = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
        let Reply::Snapshot(snapshot) = drive(&evidence, &m, &mut n).unwrap() else {
            panic!("snapshot");
        };
        assert_eq!(
            snapshot.get(&n.observed.scope).unwrap().phase,
            crate::schema::Phase::Resolved
        );
        let next = w
            .submit(
                Job::Effect {
                    scope: n.observed.scope.clone(),
                    epoch: 2,
                    explicit_rearm: true,
                    intended: value(0.3),
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&next, &m, &mut n),
            Ok(Reply::Effect {
                outcome: Outcome::Owned(_),
                baseline: Some(_)
            })
        ));
        assert_eq!(n.writes, 1);
    }
    fn prior_review() -> (Worker, NativeMailbox, Fake) {
        prior_review_with_fault(None)
    }
    fn prior_review_with_fault(fault: Option<WriteFailure>) -> (Worker, NativeMailbox, Fake) {
        let e = crate::tests::entry(Field::Volume, "session");
        let s = e.scope.clone();
        let count = Arc::new(AtomicUsize::new(0));
        let c = count.clone();
        let (w, m) = Worker::spawn(
            move || {
                let mut store = JournalStore::new(CountingIo {
                    inner: FakeIo::default(),
                    writes: c,
                });
                store.commit(0, &Snapshot::default().with_entry(e)).unwrap();
                store.io_mut().inner.fail = fault;
                Ok(store)
            },
            "run-a".into(),
            Duration::from_secs(1),
        )
        .unwrap();
        let n = Fake {
            observed: Observation {
                scope: s,
                value: value(0.3),
                run: "run-a".into(),
                external_generation: 1,
                topology_generation: 1,
                app_key: "music.exe".into(),
            },
            writes: 0,
            review_writes: 0,
            store_writes: count,
        };
        (w, m, n)
    }
    fn offer(w: &Worker, m: &NativeMailbox, n: &mut Fake, revision: u64) -> Option<ReviewProposal> {
        offer_action(w, m, n, revision, ReviewAction::Restore)
    }
    fn offer_action(
        w: &Worker,
        m: &NativeMailbox,
        n: &mut Fake,
        revision: u64,
        action: ReviewAction,
    ) -> Option<ReviewProposal> {
        offer_action_with_suspend(w, m, n, revision, action, false)
    }
    fn offer_action_with_suspend(
        w: &Worker,
        m: &NativeMailbox,
        n: &mut Fake,
        revision: u64,
        action: ReviewAction,
        suspend_current_owner: bool,
    ) -> Option<ReviewProposal> {
        let p = w
            .submit(
                Job::OfferReview {
                    scope: n.observed.scope.clone(),
                    expected_revision: revision,
                    suspend_current_owner,
                    action,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        let Reply::Review(proposal) = drive(&p, m, n).unwrap() else {
            panic!("review proposal");
        };
        proposal
    }
    #[test]
    fn suspended_current_run_owner_can_restore_without_rearming_old_epoch() {
        let (w, m, mut n) = setup(None);
        assert!(matches!(
            drive(&effect(&n, &w), &m, &mut n),
            Ok(Reply::Effect {
                outcome: Outcome::Owned(_),
                baseline: Some(_)
            })
        ));
        assert_eq!(n.writes, 1);
        assert!(offer_action_with_suspend(
            &w,
            &m,
            &mut n,
            1,
            ReviewAction::Restore,
            true
        )
        .is_none());
        assert!(offer(&w, &m, &mut n, 2).is_none());
        let ticket =
            offer_action_with_suspend(&w, &m, &mut n, 2, ReviewAction::Restore, true).unwrap();
        assert_eq!(ticket.current, value(0.2));
        assert_eq!(ticket.baseline, value(0.8));
        assert_eq!(n.writes, 1);
        assert!(matches!(
            drive(&effect(&n, &w), &m, &mut n),
            Ok(Reply::Outcome(Outcome::NoWrite(Reason::NoLease)))
        ));
        assert_eq!(n.writes, 1);
        let confirm = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(
            matches!(drive(&confirm,&m,&mut n),Ok(Reply::Outcome(Outcome::Restored(v))) if v==value(0.8))
        );
        assert_eq!(n.writes, 2);
        assert_eq!(n.review_writes, 1);
        assert_eq!(n.observed.value, value(0.8));
        let duplicate = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&duplicate, &m, &mut n),
            Ok(Reply::Outcome(Outcome::NoWrite(Reason::ExpiredTicket)))
        ));
        assert!(matches!(
            drive(&effect(&n, &w), &m, &mut n),
            Ok(Reply::Outcome(Outcome::NoWrite(Reason::NoLease)))
        ));
        let p = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
        let Reply::Snapshot(snapshot) = drive(&p, &m, &mut n).unwrap() else {
            panic!("snapshot");
        };
        assert_eq!(
            snapshot.get(&n.observed.scope).unwrap().phase,
            crate::schema::Phase::Resolved
        );
        assert_eq!(n.writes, 2);
        let next = w
            .submit(
                Job::Effect {
                    scope: n.observed.scope.clone(),
                    epoch: 2,
                    explicit_rearm: true,
                    intended: value(0.3),
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&next, &m, &mut n),
            Ok(Reply::Effect {
                outcome: Outcome::Owned(_),
                baseline: Some(_)
            })
        ));
        assert_eq!(n.writes, 3);
    }
    #[test]
    fn suspended_current_run_owner_can_acknowledge_without_native_setter() {
        for (live, phase) in [
            (value(0.8), crate::schema::Phase::Resolved),
            (value(0.5), crate::schema::Phase::Superseded),
        ] {
            let (w, m, mut n) = setup(None);
            assert!(matches!(
                drive(&effect(&n, &w), &m, &mut n),
                Ok(Reply::Effect {
                    outcome: Outcome::Owned(_),
                    baseline: Some(_)
                })
            ));
            n.observed.value = live;
            n.observed.external_generation += 1;
            assert!(offer_action(&w, &m, &mut n, 2, ReviewAction::AcknowledgeCurrent).is_none());
            let ticket = offer_action_with_suspend(
                &w,
                &m,
                &mut n,
                2,
                ReviewAction::AcknowledgeCurrent,
                true,
            )
            .unwrap();
            assert_eq!(ticket.current, live);
            assert_eq!(ticket.baseline, value(0.8));
            assert!(matches!(
                drive(&effect(&n, &w), &m, &mut n),
                Ok(Reply::Outcome(Outcome::NoWrite(Reason::NoLease)))
            ));
            let confirm = w
                .submit(
                    Job::ConfirmReview {
                        ticket: ticket.ticket,
                    },
                    Duration::from_secs(2),
                )
                .unwrap();
            let confirmed = drive(&confirm, &m, &mut n);
            if phase == crate::schema::Phase::Resolved {
                assert!(matches!(
                    confirmed,
                    Ok(Reply::Outcome(Outcome::AlreadyDesired))
                ));
            } else {
                assert!(matches!(
                    confirmed,
                    Ok(Reply::Outcome(Outcome::Superseded))
                ));
            }
            assert!(matches!(
                drive(&effect(&n, &w), &m, &mut n),
                Ok(Reply::Outcome(Outcome::NoWrite(Reason::NoLease)))
            ));
            let p = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
            let Reply::Snapshot(snapshot) = drive(&p, &m, &mut n).unwrap() else {
                panic!("snapshot");
            };
            assert_eq!(snapshot.get(&n.observed.scope).unwrap().phase, phase);
            assert_eq!(n.writes, 1);
            assert_eq!(n.review_writes, 0);
            assert_eq!(n.observed.value, live);
        }
    }
    #[test]
    fn exact_explicit_ticket_worker_fresh_revision_durable_readback_once() {
        let (w, m, mut n) = prior_review();
        assert!(offer(&w, &m, &mut n, 0).is_none());
        let ticket = offer(&w, &m, &mut n, 1).unwrap();
        assert_eq!(ticket.current, value(0.3));
        assert_eq!(ticket.baseline, value(0.8));
        assert_eq!(n.writes, 0);
        let confirm = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(
            matches!(drive(&confirm,&m,&mut n),Ok(Reply::Outcome(Outcome::Restored(v))) if v==value(0.8))
        );
        assert_eq!(n.writes, 1);
        assert_eq!(n.review_writes, 1);
        let duplicate = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&duplicate, &m, &mut n),
            Ok(Reply::Outcome(Outcome::NoWrite(Reason::ExpiredTicket)))
        ));
        assert_eq!(n.writes, 1);
        let p = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
        let Reply::Snapshot(snapshot) = drive(&p, &m, &mut n).unwrap() else {
            panic!("snapshot");
        };
        assert_eq!(
            snapshot.get(&n.observed.scope).unwrap().phase,
            crate::schema::Phase::Resolved
        );
    }
    #[test]
    fn exact_review_rejects_same_value_external_generation_change() {
        let (w, m, mut n) = prior_review();
        let ticket = offer(&w, &m, &mut n, 1).unwrap();
        n.observed.external_generation += 1;
        let confirm = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&confirm, &m, &mut n),
            Ok(Reply::Outcome(Outcome::NoWrite(Reason::StaleOperation)))
        ));
        assert_eq!(n.writes, 0);
    }
    #[test]
    fn exact_acknowledge_already_desired_resolves_durably_without_setter() {
        let (w, m, mut n) = prior_review();
        n.observed.value = value(0.8);
        assert!(offer(&w, &m, &mut n, 1).is_none());
        let ticket = offer_action(&w, &m, &mut n, 1, ReviewAction::AcknowledgeCurrent).unwrap();
        assert_eq!(ticket.action, ReviewAction::AcknowledgeCurrent);
        assert_eq!(ticket.current, ticket.baseline);
        let confirm = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&confirm, &m, &mut n),
            Ok(Reply::Outcome(Outcome::AlreadyDesired))
        ));
        assert_eq!(n.writes, 0);
        assert_eq!(n.review_writes, 0);
        let p = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
        let Reply::Snapshot(snapshot) = drive(&p, &m, &mut n).unwrap() else {
            panic!("snapshot");
        };
        assert_eq!(
            snapshot.get(&n.observed.scope).unwrap().phase,
            crate::schema::Phase::Resolved
        );
    }
    #[test]
    fn exact_acknowledge_different_live_preserves_current_and_supersedes_without_setter() {
        let (w, m, mut n) = prior_review();
        n.observed.value = value(0.5);
        assert!(offer(&w, &m, &mut n, 1).is_none());
        let ticket = offer_action(&w, &m, &mut n, 1, ReviewAction::AcknowledgeCurrent).unwrap();
        assert_ne!(ticket.current, ticket.baseline);
        let confirm = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&confirm, &m, &mut n),
            Ok(Reply::Outcome(Outcome::Superseded))
        ));
        assert_eq!(n.writes, 0);
        assert_eq!(n.observed.value, value(0.5));
        let p = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
        let Reply::Snapshot(snapshot) = drive(&p, &m, &mut n).unwrap() else {
            panic!("snapshot");
        };
        assert_eq!(
            snapshot.get(&n.observed.scope).unwrap().phase,
            crate::schema::Phase::Superseded
        );
    }
    #[test]
    fn acknowledge_stale_generation_cannot_terminalize_prior_record() {
        let (w, m, mut n) = prior_review();
        n.observed.value = value(0.5);
        let ticket = offer_action(&w, &m, &mut n, 1, ReviewAction::AcknowledgeCurrent).unwrap();
        n.observed.external_generation += 1;
        let confirm = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&confirm, &m, &mut n),
            Ok(Reply::Outcome(Outcome::NoWrite(Reason::StaleOperation)))
        ));
        assert_eq!(n.writes, 0);
        let p = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
        let Reply::Snapshot(snapshot) = drive(&p, &m, &mut n).unwrap() else {
            panic!("snapshot");
        };
        assert_eq!(
            snapshot.get(&n.observed.scope).unwrap().phase,
            crate::schema::Phase::Owned
        );
    }
    #[test]
    fn acknowledge_durable_commit_failure_never_reports_terminal_or_writes_audio() {
        let (w, m, mut n) = prior_review_with_fault(Some(WriteFailure::BeforeTemp));
        n.observed.value = value(0.5);
        let ticket = offer_action(&w, &m, &mut n, 1, ReviewAction::AcknowledgeCurrent).unwrap();
        let confirm = w
            .submit(
                Job::ConfirmReview {
                    ticket: ticket.ticket,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(
            drive(&confirm, &m, &mut n),
            Ok(Reply::Outcome(Outcome::Pending(Reason::StorageUnconfirmed)))
        ));
        assert_eq!(n.writes, 0);
        assert_eq!(n.observed.value, value(0.5));
        let p = w.submit(Job::Snapshot, Duration::from_secs(2)).unwrap();
        let Reply::Snapshot(snapshot) = drive(&p, &m, &mut n).unwrap() else {
            panic!("snapshot");
        };
        assert_eq!(
            snapshot.get(&n.observed.scope).unwrap().phase,
            crate::schema::Phase::Owned
        );
    }
    #[test]
    fn acknowledge_replacement_scope_never_matches_old_row() {
        let (w, m, mut n) = prior_review();
        let old = n.observed.scope.clone();
        n.observed.scope = scope(Field::Volume, "replacement");
        n.observed.value = value(0.5);
        let p = w
            .submit(
                Job::OfferReview {
                    scope: old,
                    expected_revision: 1,
                    suspend_current_owner: false,
                    action: ReviewAction::AcknowledgeCurrent,
                },
                Duration::from_secs(2),
            )
            .unwrap();
        assert!(matches!(drive(&p, &m, &mut n), Ok(Reply::Review(None))));
        assert_eq!(n.writes, 0);
    }
}
