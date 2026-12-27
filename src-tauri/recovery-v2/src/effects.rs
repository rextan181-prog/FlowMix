//! MTA-side effect scheduler. No disk waits, only one in-flight job globally.
//! Latest intent coalesces, restoration and manual supersession outrank new
//! effects. This does not acquire native identity; caller must use exact scope.
use crate::{
    policy::{Outcome, Reason},
    schema::{Field, NativeValue, Scope, MAX_ENTRIES},
    worker::{Job, Pending, Reply, Worker, WorkerFault},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Waiting,
    Owned,
    Suppressed,
    ReviewRequired,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Intent {
    target: NativeValue,
    epoch: u64,
    explicit: bool,
}
#[derive(Debug)]
struct Slot {
    desired: Option<Intent>,
    attempted: Option<Intent>,
    owned: Option<(u64, NativeValue, NativeValue)>, // epoch, last-confirmed native, baseline
    manual_pending: bool,
    manual_interrupted: bool,
    manual_absence_pending: bool,
    suppressed_through: u64,
    present: bool,
    state: State,
}
impl Default for Slot {
    fn default() -> Self {
        Self {
            desired: None,
            attempted: None,
            owned: None,
            manual_pending: false,
            manual_interrupted: false,
            manual_absence_pending: false,
            suppressed_through: 0,
            present: true,
            state: State::Idle,
        }
    }
}
#[derive(Clone, Copy)]
enum Action {
    Effect(Intent),
    Restore(u64),
    Manual,
}
struct Flight {
    scope: Scope,
    action: Action,
    pending: Pending,
}
#[derive(Default)]
pub struct Scheduler {
    slots: BTreeMap<Scope, Slot>,
    active: Option<Flight>,
    blocked: bool,
    round_robin: Option<Scope>,
}
impl Scheduler {
    pub fn state(&self, scope: &Scope) -> State {
        self.slots.get(scope).map_or(State::Idle, |s| s.state)
    }
    pub fn user_baseline(&self, scope: &Scope) -> Option<NativeValue> {
        self.confirmed_values(scope).map(|(_, base)| base)
    }
    pub fn confirmed_values(&self, scope: &Scope) -> Option<(NativeValue, NativeValue)> {
        let slot = self.slots.get(scope)?;
        if !matches!(slot.state, State::Owned | State::Waiting) {
            return None;
        }
        slot.owned.map(|(_, last, base)| (last, base))
    }
    pub fn review_scopes(&self) -> BTreeSet<Scope> {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.state == State::ReviewRequired)
            .map(|(scope, _)| scope.clone())
            .collect()
    }
    pub fn tracked_scopes(&self) -> Vec<Scope> {
        self.slots.keys().cloned().collect()
    }
    pub fn needs_service(&self) -> bool {
        self.active.is_some() || self.choose().is_some()
    }
    pub fn review_eligible(&self, scope: &Scope) -> bool {
        !self.active.as_ref().is_some_and(|f| &f.scope == scope)
            && self.slots.get(scope).is_none_or(|s| {
                !s.manual_pending && !matches!(s.state, State::Owned | State::Waiting)
            })
    }
    /// In-memory exclusion only; do not write a supersession tombstone before
    /// consuming the exact user review ticket (it deliberately pins revision).
    pub fn reserve_review(&mut self, scope: &Scope) -> bool {
        if !self.review_eligible(scope) {
            return false;
        }
        let Some(s) = self.slot(scope) else {
            return false;
        };
        s.desired = None;
        s.attempted = None;
        s.state = State::ReviewRequired;
        true
    }
    /// Durable terminal review has already committed in worker. Keep the
    /// current automatic episode suppressed; only a new epoch may re-arm.
    pub fn finish_review(&mut self, scope: &Scope, epoch: u64) {
        if let Some(s) = self.slots.get_mut(scope) {
            if s.manual_pending {
                return;
            }
            s.desired = None;
            s.attempted = None;
            s.owned = None;
            s.manual_interrupted = false;
            s.manual_absence_pending = false;
            s.suppressed_through = s.suppressed_through.max(epoch);
            s.state = State::Suppressed;
        }
    }
    pub fn uncertain(&mut self, scope: &Scope) {
        if let Some(f) = &self.active {
            if &f.scope == scope {
                f.pending.revoke();
            }
        }
        if let Some(s) = self.slots.get_mut(scope) {
            s.desired = None;
            s.state = State::ReviewRequired;
        }
    }
    pub fn review_required(&self) -> bool {
        self.blocked
            || self
                .slots
                .values()
                .any(|s| s.state == State::ReviewRequired)
    }
    pub fn idle(&self) -> bool {
        self.active.is_none()
            && !self.slots.values().any(|s| {
                s.manual_pending
                    || s.owned.is_some() && s.present && s.state != State::ReviewRequired
            })
    }
    fn slot(&mut self, scope: &Scope) -> Option<&mut Slot> {
        if !scope.valid() {
            return None;
        }
        if !self.slots.contains_key(scope) && self.slots.len() >= MAX_ENTRIES {
            self.blocked = true;
            if let Some(f) = &self.active {
                f.pending.revoke();
            }
            return None;
        }
        Some(self.slots.entry(scope.clone()).or_default())
    }
    /// Exact scopes only. New target changes within the same active policy
    /// coalesce; they do not create competing ownership epochs.
    pub fn want(
        &mut self,
        scope: &Scope,
        target: NativeValue,
        epoch: u64,
        explicit_rearm: bool,
    ) -> bool {
        if epoch == 0 || !target.valid() || target.field() != scope.field || self.blocked {
            return false;
        }
        let Some(slot) = self.slot(scope) else {
            return false;
        };
        slot.present = true;
        if slot.state == State::ReviewRequired
            || slot.manual_pending
            || epoch <= slot.suppressed_through
        {
            return false;
        }
        if slot.state == State::Suppressed && !explicit_rearm {
            return false;
        }
        if slot.state == State::Suppressed {
            slot.state = State::Idle;
        }
        let epoch = slot
            .desired
            .filter(|old| old.target == target && slot.owned.is_some())
            .map_or(epoch, |old| old.epoch);
        slot.desired = Some(Intent {
            target,
            epoch,
            explicit: explicit_rearm,
        });
        true
    }
    /// Ordinary release coalesces. An already-dispatched write can still report
    /// its durable outcome; the next action restores that exact owner first.
    pub fn release(&mut self, scope: &Scope) {
        if let Some(f) = &self.active {
            if &f.scope == scope
                && matches!(f.action, Action::Effect(_))
                && self.slots.get(scope).is_none_or(|s| s.owned.is_none())
            {
                f.pending.cancel_unclaimed();
            }
        }

        if let Some(s) = self.slots.get_mut(scope) {
            s.desired = None;
            s.attempted = None;
        }
    }
    pub fn release_all(&mut self) {
        if let Some(f) = &self.active {
            if matches!(f.action, Action::Effect(_))
                && self.slots.get(&f.scope).is_none_or(|s| s.owned.is_none())
            {
                f.pending.cancel_unclaimed();
            }
        }

        for slot in self.slots.values_mut() {
            slot.desired = None;
            slot.attempted = None;
        }
    }
    /// Before an explicit user setter, revoke automatic work without committing
    /// a terminal tombstone: an HRESULT/readback may fail. Existing ownership
    /// stays review-only until user intent is confirmed or explicitly reviewed.
    pub fn begin_manual(&mut self, scope: &Scope, epoch: u64, prior_unresolved: bool) {
        let flight = self.active.as_ref().is_some_and(|f| {
            &f.scope == scope && !matches!(f.action, Action::Manual)
        });
        if flight {
            self.active.as_ref().unwrap().pending.revoke();
        }
        let Some(slot) = self.slot(scope) else { return; };
        let already_review = slot.state == State::ReviewRequired;
        slot.desired = None;
        slot.attempted = None;
        slot.suppressed_through = slot.suppressed_through.max(epoch);
        if slot.manual_pending {
            // Previous confirmed manual action still owns its pending tombstone.
            return;
        }
        slot.manual_interrupted |= flight && !already_review;
        slot.state = if slot.owned.is_some() || flight || prior_unresolved || already_review {
            State::ReviewRequired
        } else {
            State::Suppressed
        };
    }

    /// Only confirmed direct setter readback (including a genuine user no-op)
    /// may enqueue the durable manual supersession. An unknown prior snapshot
    /// is handled conservatively by the caller as possible unresolved evidence.
    pub fn confirm_manual(&mut self, scope: &Scope, epoch: u64, prior_or_unknown: bool) {
        let Some(slot) = self.slot(scope) else { return; };
        let needed = slot.owned.is_some() || slot.state == State::ReviewRequired
            || slot.manual_interrupted || prior_or_unknown;
        slot.desired = None;
        slot.attempted = None;
        slot.owned = None;
        slot.suppressed_through = slot.suppressed_through.max(epoch);
        slot.manual_interrupted = false;
        slot.manual_absence_pending = false;
        slot.manual_pending |= needed;
        slot.state = State::Suppressed;
    }

    /// Capture checks BEFORE submitting a new worker evidence request. A cached
    /// or older queued snapshot cannot clear a late interrupted operation.
    pub fn manual_absence_checks(&self)->BTreeSet<Scope>{
        self.slots.iter().filter(|(scope,slot)|slot.manual_absence_pending
            &&!slot.manual_pending&&slot.state==State::ReviewRequired&&slot.owned.is_none()
            &&!self.active.as_ref().is_some_and(|f|&f.scope==*scope))
            .map(|(scope,_)|scope.clone()).collect()
    }
    /// Caller supplies a fresh healthy journal snapshot requested after the
    /// late reply was consumed. Only exact absence/terminal evidence clears
    /// the phantom blocker; prior unresolved records are never discarded.
    pub fn reconcile_manual_absence(&mut self,scope:&Scope,snapshot:&crate::schema::Snapshot){
        if self.active.as_ref().is_some_and(|f|&f.scope==scope){return;}
        let Some(slot)=self.slots.get_mut(scope)else{return;};
        if !slot.manual_absence_pending||slot.manual_pending||slot.owned.is_some()||slot.state!=State::ReviewRequired{return;}
        if snapshot.get(scope).is_none_or(|entry|entry.phase.terminal()){
            slot.manual_absence_pending=false;
            slot.state=State::Suppressed;
        }
    }

    /// A separately verified foreign change already superseded the old owner.
    /// Keep this path distinct from attempted direct native manual commands.
    pub fn manual_override(&mut self, scope: &Scope, epoch: u64) {
        if let Some(f) = &self.active {
            if &f.scope == scope {
                f.pending.revoke();
            }
        }
        let Some(slot) = self.slot(scope) else {
            return;
        };
        if slot.state == State::Suppressed
            && slot.suppressed_through >= epoch
            && slot.owned.is_none()
        {
            return;
        }
        slot.desired = None;
        slot.attempted = None;
        slot.owned = None;
        slot.suppressed_through = slot.suppressed_through.max(epoch);
        slot.manual_pending = true;
        slot.manual_interrupted = false;
        slot.manual_absence_pending = false;
        slot.state = State::Suppressed;
    }
    /// An absent/unverified native session cannot inherit or transfer ownership.
    pub fn unavailable(&mut self, scope: &Scope) {
        let flight = self.active.as_ref().is_some_and(|f| &f.scope == scope);
        if flight {
            self.active.as_ref().unwrap().pending.revoke();
        }
        if let Some(slot) = self.slots.get_mut(scope) {
            slot.present = false;
            slot.desired = None;
            if slot.owned.is_some() || flight {
                slot.state = State::ReviewRequired;
            }
        }
    }
    /// Solo desire is read-only planning: target only non-selected verified
    /// session mute fields, never touch a selected, already manually-muted
    /// session and never change persistent app/pinned preferences.
    pub fn set_solo(
        &mut self,
        sessions: &[(Scope, String)],
        selected: &BTreeSet<String>,
        epoch: u64,
    ) {
        let active: BTreeSet<_> = sessions
            .iter()
            .filter(|(s, _)| s.field == Field::Mute)
            .map(|(s, _)| s.clone())
            .collect();
        let prior: Vec<_> = self
            .slots
            .keys()
            .filter(|s| s.field == Field::Mute && !active.contains(*s))
            .cloned()
            .collect();
        for scope in prior {
            self.unavailable(&scope);
        }
        for (scope, app) in sessions.iter().filter(|(s, _)| s.field == Field::Mute) {
            if selected.is_empty() || selected.contains(app) {
                self.release(scope);
            } else {
                self.want(scope, NativeValue::Mute(true), epoch, true);
            }
        }
    }
    /// Process one completed operation, then submit at most one new operation.
    /// No synchronous blocking I/O.
    pub fn tick(&mut self, worker: &Worker) {
        self.tick_with_gate(worker, true);
    }
    pub fn tick_with_gate(&mut self, worker: &Worker, native_ready: bool) {
        self.tick_review_gate(worker, native_ready, true);
    }
    pub fn tick_review_gate(
        &mut self,
        worker: &Worker,
        native_ready: bool,
        allow_new_effects: bool,
    ) {
        if let Some(result) = self.active.as_ref().and_then(|f| f.pending.poll()) {
            let flight = self.active.take().unwrap();
            self.complete(&flight.scope, flight.action, result);
        }
        if self.active.is_some() {
            return;
        }
        let candidate = self.choose();
        let Some((scope, action)) = candidate else {
            return;
        };
        if !native_ready && !matches!(action, Action::Manual) {
            return;
        }
        if !allow_new_effects && matches!(action, Action::Effect(_)) {
            return;
        }

        let job = match action {
            Action::Manual => Job::ManualOverride {
                scope: scope.clone(),
            },
            Action::Restore(epoch) => Job::Restore {
                scope: scope.clone(),
                epoch,
            },
            Action::Effect(intent) => Job::Effect {
                scope: scope.clone(),
                epoch: intent.epoch,
                explicit_rearm: intent.explicit,
                intended: intent.target,
            },
        };
        match worker.submit(job, Duration::from_secs(3)) {
            Ok(pending) => {
                if !matches!(action, Action::Manual) {
                    self.slots.get_mut(&scope).unwrap().state = State::Waiting;
                }
                self.round_robin = Some(scope.clone());
                self.active = Some(Flight {
                    scope,
                    action,
                    pending,
                });
            }
            Err(WorkerFault::QueueFull) => {} // no write enqueued; next tick may retry
            Err(_) => {
                let slot = self.slots.get_mut(&scope).unwrap();
                slot.state = State::ReviewRequired;
                slot.manual_pending = false;
            }
        }
    }
    fn choose(&self) -> Option<(Scope, Action)> {
        // Persistence of explicit manual supersession first.
        if let Some((scope, _)) = self.slots.iter().find(|(_, s)| s.manual_pending) {
            return Some((scope.clone(), Action::Manual));
        }
        // Restore before replacing an owner or scheduling a new effect.
        if let Some((scope, epoch)) = self.slots.iter().find_map(|(scope, s)| {
            let (epoch, _, _) = s.owned?;
            (s.present
                && s.state != State::ReviewRequired
                && s.desired.is_none_or(|d| d.epoch != epoch))
            .then(|| (scope.clone(), epoch))
        }) {
            return Some((scope, Action::Restore(epoch)));
        }
        if self.blocked {
            return None;
        }
        let eligible = |(scope, s): (&Scope, &Slot)| {
            let intent = s.desired?;
            if !s.present
                || matches!(s.state, State::ReviewRequired | State::Suppressed)
                || s.attempted == Some(intent)
                || s.owned.is_some_and(|(epoch, applied, _)| {
                    epoch == intent.epoch && applied == intent.target
                })
            {
                return None;
            }
            Some((scope.clone(), Action::Effect(intent)))
        };
        // Round-robin across exact sessions to avoid high-frequency volume
        // ramps starving discrete mute/restore work for another scope.
        self.slots
            .iter()
            .filter(|(scope, _)| self.round_robin.as_ref().is_none_or(|prior| *scope > prior))
            .find_map(eligible)
            .or_else(|| self.slots.iter().find_map(eligible))
    }
    fn complete(&mut self, scope: &Scope, action: Action, result: Result<Reply, WorkerFault>) {
        let Some(s) = self.slots.get_mut(scope) else {
            return;
        };
        if matches!(action, Action::Manual) {
            s.manual_pending = false;
            s.state = if matches!(result, Ok(Reply::ManualAcknowledged(true))) {
                State::Suppressed
            } else {
                State::ReviewRequired
            };
            return;
        }
        // A direct manual command arrived while this job was running. Never
        // re-assert automation from its late completion; tombstone is next.
        if s.manual_pending {
            return;
        }
        if s.state == State::ReviewRequired {
            if s.manual_interrupted {
                s.manual_interrupted = false;
                // A canceled/unchanged first effect may have no evidence: wait
                // for a fresh healthy snapshot. A completed restore has a durable
                // terminal receipt. Other late outcomes stay review-only.
                let terminal = match (action, &result) {
                    (Action::Effect(_), Ok(Reply::Unissued|Reply::Effect{outcome:Outcome::NoWrite(Reason::NoChange),..})) => {
                        s.manual_absence_pending=s.owned.is_none();
                        false
                    },
                    (Action::Restore(_), Ok(Reply::Outcome(
                        Outcome::Restored(_) | Outcome::AlreadyDesired | Outcome::Superseded,
                    ))) => true,
                    _ => false,
                };
                if terminal {
                    s.owned = None;
                    s.state = State::Suppressed;
                }
            }
            return;
        }
        if !s.present {
            s.state = State::ReviewRequired;
            return;
        }
        match (action, result) {
            (Action::Effect(_), Ok(Reply::Unissued)) if s.owned.is_none() => {
                s.attempted = None;
                s.state = State::Idle;
            }

            (
                Action::Effect(intent),
                Ok(Reply::Effect {
                    outcome: Outcome::Owned(value),
                    baseline: Some(base),
                }),
            ) => {
                s.owned = Some((intent.epoch, value, base));
                s.attempted = Some(intent);
                s.state = State::Owned;
            }
            (
                Action::Effect(intent),
                Ok(Reply::Effect {
                    outcome: Outcome::NoWrite(Reason::NoChange),
                    ..
                }),
            ) => {
                s.attempted = Some(intent);
                s.state = if s.owned.is_some() {
                    State::Owned
                } else {
                    State::Idle
                };
            }
            (
                Action::Restore(_),
                Ok(Reply::Outcome(Outcome::Restored(_) | Outcome::AlreadyDesired)),
            ) => {
                s.owned = None;
                s.attempted = None;
                s.state = State::Idle;
            }
            (
                Action::Effect(_),
                Ok(Reply::Effect {
                    outcome: Outcome::Superseded,
                    ..
                }),
            )
            | (Action::Restore(_), Ok(Reply::Outcome(Outcome::Superseded))) => {
                s.suppressed_through = s.suppressed_through.max(s.desired.map_or(0, |d| d.epoch));
                s.owned = None;
                s.desired = None;
                s.attempted = None;
                s.state = State::Suppressed;
            }
            _ => s.state = State::ReviewRequired,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bridge::{MtaNativeIo, WriteGuard},
        policy::{NativeFault, Observation},
        schema::Stamp,
        store::{fake::FakeIo, JournalStore},
        tests::{scope, value},
    };
    use std::{thread, time::Instant};
    struct Fake {
        observations: BTreeMap<Scope, Observation>,
        writes: Vec<(Scope, NativeValue)>,
    }
    impl MtaNativeIo for Fake {
        fn observe(&mut self, s: &Scope) -> Result<Option<Observation>, NativeFault> {
            Ok(self.observations.get(s).cloned())
        }
        fn write_guarded(
            &mut self,
            expected: &Observation,
            intended: NativeValue,
            _: &Stamp,
            guard: &WriteGuard<'_>,
        ) -> Result<(), NativeFault> {
            if self.observations.get(&expected.scope) != Some(expected) {
                return Err(NativeFault("native changed"));
            }
            let _claim = guard.claim().ok_or(NativeFault("claim denied"))?;
            self.writes.push((expected.scope.clone(), intended));
            self.observations.get_mut(&expected.scope).unwrap().value = intended;
            Ok(())
        }
    }
    fn add(n: &mut Fake, scope: &Scope, value: NativeValue, app: &str) {
        n.observations.insert(
            scope.clone(),
            Observation {
                scope: scope.clone(),
                value,
                run: "run-a".into(),
                external_generation: 1,
                topology_generation: 1,
                app_key: app.into(),
            },
        );
    }
    fn setup() -> (Worker, crate::bridge::NativeMailbox, Scheduler, Fake) {
        let (w, m) = Worker::spawn(
            || Ok(JournalStore::new(FakeIo::default())),
            "run-a".into(),
            Duration::from_secs(1),
        )
        .unwrap();
        (
            w,
            m,
            Scheduler::default(),
            Fake {
                observations: BTreeMap::new(),
                writes: vec![],
            },
        )
    }
    fn drive(
        w: &Worker,
        m: &crate::bridge::NativeMailbox,
        s: &mut Scheduler,
        n: &mut Fake,
        ready: impl Fn(&Scheduler, &Fake) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready(s, n) {
            assert!(Instant::now() < deadline);
            s.tick(w);
            m.service_one(n);
            thread::yield_now();
        }
    }
    #[test]
    fn solo_mixed_peer_original_muted_preserved_and_selected_never_unmuted() {
        let (w, m, mut s, mut n) = setup();
        let selected = scope(Field::Mute, "selected");
        let a = scope(Field::Mute, "a");
        let b = scope(Field::Mute, "b");
        add(&mut n, &selected, NativeValue::Mute(true), "voice");
        add(&mut n, &a, NativeValue::Mute(false), "music");
        add(&mut n, &b, NativeValue::Mute(true), "music");
        let sessions = vec![
            (selected.clone(), "voice".into()),
            (a.clone(), "music".into()),
            (b.clone(), "music".into()),
        ];
        s.set_solo(&sessions, &BTreeSet::from(["voice".into()]), 1);
        drive(&w, &m, &mut s, &mut n, |s, _| {
            s.state(&a) == State::Owned && s.slots[&b].attempted.is_some()
        });
        assert_eq!(n.writes, vec![(a.clone(), NativeValue::Mute(true))]);
        s.set_solo(&sessions, &BTreeSet::new(), 2);
        drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
        assert_eq!(
            n.writes,
            vec![
                (a.clone(), NativeValue::Mute(true)),
                (a, NativeValue::Mute(false))
            ]
        );
        assert_eq!(n.observations[&selected].value, NativeValue::Mute(true));
        assert_eq!(n.observations[&b].value, NativeValue::Mute(true));
    }
    #[test]
    fn gain_requests_coalesce_and_restore_confirmed_native_baseline() {
        let (w, m, mut s, mut n) = setup();
        let a = scope(Field::Volume, "a");
        add(&mut n, &a, value(0.8), "music");
        s.want(&a, value(0.4), 1, true);
        s.tick(&w);
        s.want(&a, value(0.3), 1, true);
        s.want(&a, value(0.2), 1, true);
        drive(&w, &m, &mut s, &mut n, |s, n| {
            s.state(&a) == State::Owned && n.observations[&a].value == value(0.2)
        });
        assert_eq!(s.user_baseline(&a), Some(value(0.8)));
        assert!(!n.writes.iter().any(|(_, v)| *v == value(0.3)));
        s.release_all();
        drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
        assert_eq!(n.observations[&a].value, value(0.8));
    }
    #[test]
    fn manual_precedence_no_old_restore_and_no_rearm_same_epoch() {
        let (w, m, mut s, mut n) = setup();
        let a = scope(Field::Volume, "a");
        add(&mut n, &a, value(0.8), "music");
        s.want(&a, value(0.2), 1, true);
        drive(&w, &m, &mut s, &mut n, |s, _| s.state(&a) == State::Owned);
        s.begin_manual(&a, 1, true);
        n.observations.get_mut(&a).unwrap().external_generation += 1;
        n.observations.get_mut(&a).unwrap().value = value(0.5);
        s.confirm_manual(&a, 1, true);
        assert!(!s.want(&a, value(0.2), 1, true));
        drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
        s.release_all();
        s.tick(&w);
        assert_eq!(n.observations[&a].value, value(0.5));
        assert_eq!(n.writes.len(), 1);
    }
    fn read_snapshot(w: &Worker) -> crate::schema::Snapshot {
        let pending = w.submit(Job::Snapshot, Duration::from_secs(3)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = pending.poll() {
                if let Reply::Snapshot(snapshot) = result.unwrap() { return snapshot; }
                panic!("unexpected journal reply");
            }
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
    }

    #[test]
    fn failed_manual_volume_and_solo_keep_owned_journal_review_only() {
        for (field, base, temporary) in [
            (Field::Volume, value(0.8), value(0.2)),
            (Field::Mute, NativeValue::Mute(false), NativeValue::Mute(true)),
        ] {
            let (w, m, mut s, mut n) = setup();
            let a = scope(field, "a");
            add(&mut n, &a, base, "music");
            s.want(&a, temporary, 1, true);
            drive(&w, &m, &mut s, &mut n, |s, _| s.state(&a) == State::Owned);
            // Direct call failed or readback could not confirm it: no confirm.
            s.begin_manual(&a, 1, true);
            n.observations.get_mut(&a).unwrap().external_generation += 1;
            assert_eq!(s.state(&a), State::ReviewRequired);
            assert!(s.review_eligible(&a));
            s.release_all();
            assert!(!s.want(&a, temporary, 1, true));
            s.tick(&w);
            let snap = read_snapshot(&w);
            let entry = snap.get(&a).unwrap();
            assert!(!entry.phase.terminal());
            assert_eq!(entry.desired, base);
            assert_eq!(n.writes.len(), 1);
            // Later successful manual readback, even a deliberate no-op,
            // retires the evidence without replaying the old owner.
            s.begin_manual(&a, 1, true);
            s.confirm_manual(&a, 1, true);
            drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
            assert_eq!(read_snapshot(&w).get(&a).unwrap().phase, crate::schema::Phase::Superseded);
            assert!(!s.want(&a, temporary, 1, true));
            assert_eq!(n.writes.len(), 1);
        }
    }

    #[test]
    fn failed_manual_during_unissued_first_effect_has_no_phantom_review() {
        let (w, m, mut s, mut n) = setup();
        let a = scope(Field::Volume, "a");
        add(&mut n, &a, value(0.8), "music");
        s.want(&a, value(0.2), 1, true);
        s.tick(&w);
        s.begin_manual(&a, 1, false);
        drive(&w, &m, &mut s, &mut n, |s, _| s.active.is_none());
        assert_eq!(s.state(&a), State::ReviewRequired);
        assert!(s.manual_absence_checks().contains(&a));
        let snap=read_snapshot(&w);
        assert!(snap.get(&a).is_none_or(|e| e.phase.terminal()));
        s.reconcile_manual_absence(&a,&snap);
        assert_eq!(s.state(&a),State::Suppressed);
        assert!(!s.want(&a, value(0.2), 1, true));
        assert!(n.writes.is_empty());
    }

    #[test]
    fn late_no_change_after_failed_manual_needs_fresh_absence_proof() {
        let (w,m,mut s,mut n)=setup();
        let a=scope(Field::Volume,"a");
        add(&mut n,&a,value(0.2),"music");
        s.want(&a,value(0.2),1,true);
        s.tick(&w);
        let deadline=Instant::now()+Duration::from_secs(3);
        while m.service_one(&mut n)==crate::bridge::Poll::Empty {
            assert!(Instant::now()<deadline);thread::yield_now();
        }
        let completed_no_change=read_snapshot(&w);
        assert!(completed_no_change.get(&a).is_none());
        assert!(s.active.is_some()); // reply not consumed by scheduler yet
        s.begin_manual(&a,1,false);
        s.tick(&w);
        assert_eq!(s.state(&a),State::ReviewRequired);
        assert!(s.manual_absence_checks().contains(&a));
        assert!(n.writes.is_empty());
        // A newly requested proof, not the snapshot read before begin_manual.
        let proof=read_snapshot(&w);
        s.reconcile_manual_absence(&a,&proof);
        assert_eq!(s.state(&a),State::Suppressed);
        assert!(!s.want(&a,value(0.2),1,true));
        assert!(!s.review_required());
    }

    #[test]
    fn failed_manual_after_claim_retains_prepared_evidence() {
        let (w, m, mut s, mut n) = setup();
        let a = scope(Field::Volume, "a");
        add(&mut n, &a, value(0.8), "music");
        s.want(&a, value(0.2), 1, true);
        // Stop immediately after the fake native setter but before servicing
        // the worker's readback. The permit has been claimed.
        drive(&w, &m, &mut s, &mut n, |_, n| n.writes.len()==1);
        assert!(s.active.is_some());
        s.begin_manual(&a, 1, false);
        n.observations.get_mut(&a).unwrap().external_generation += 1;
        drive(&w, &m, &mut s, &mut n, |s, _| s.active.is_none());
        assert_eq!(s.state(&a), State::ReviewRequired);
        assert!(!read_snapshot(&w).get(&a).unwrap().phase.terminal());
        assert!(!s.want(&a, value(0.2), 1, true));
        assert_eq!(n.writes.len(),1);
    }

    #[test]
    fn prior_run_manual_failure_without_scheduler_slot_preserves_evidence() {
        let (w, m, mut old, mut n) = setup();
        let a = scope(Field::Volume,"a");
        add(&mut n,&a,value(0.8),"music");
        old.want(&a,value(0.2),1,true);
        drive(&w,&m,&mut old,&mut n,|s,_|s.state(&a)==State::Owned);
        let mut prior=read_snapshot(&w);
        prior.revision=0;
        let mut seeded=JournalStore::new(FakeIo::default());
        seeded.commit(0,&prior).unwrap();
        let crate::store::Loaded::Ready{snapshot:snap,..}=seeded.load().unwrap()else{panic!("fixture must be healthy")};
        assert_eq!(snap.revision,1);
        assert_eq!(snap.get(&a).unwrap().phase,crate::schema::Phase::Owned);
        let io=seeded.into_io();
        let (new_worker,_new_mailbox)=Worker::spawn(move||Ok(JournalStore::new(io)),"run-b".into(),Duration::from_secs(1)).unwrap();
        let mut scheduler=Scheduler::default();
        scheduler.begin_manual(&a,0,true);
        scheduler.tick(&new_worker);
        assert_eq!(scheduler.state(&a),State::ReviewRequired);
        assert!(scheduler.review_eligible(&a));
        assert_eq!(read_snapshot(&new_worker),snap);
    }

    #[test]
    fn confirmed_manual_durable_failure_stays_review_only() {
        use crate::store::{IoFault,JournalIo,Slot};
        use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
        struct FailingIo{inner:FakeIo,fail:Arc<AtomicBool>}
        impl JournalIo for FailingIo{
            fn read_slot(&mut self,slot:Slot)->Result<Option<Vec<u8>>,IoFault>{self.inner.read_slot(slot)}
            fn write_slot(&mut self,slot:Slot,bytes:&[u8])->Result<(),IoFault>{
                if self.fail.load(Ordering::Acquire){return Err(IoFault("test write failure".into()));}
                self.inner.write_slot(slot,bytes)
            }
        }
        let fail=Arc::new(AtomicBool::new(false));
        let worker_fail=fail.clone();
        let (w,m)=Worker::spawn(move||Ok(JournalStore::new(FailingIo{inner:FakeIo::default(),fail:worker_fail})), "run-a".into(),Duration::from_secs(1)).unwrap();
        let mut s=Scheduler::default();
        let mut n=Fake{observations:BTreeMap::new(),writes:vec![]};
        let a=scope(Field::Mute,"a");
        add(&mut n,&a,NativeValue::Mute(false),"music");
        s.want(&a,NativeValue::Mute(true),1,true);
        drive(&w,&m,&mut s,&mut n,|s,_|s.state(&a)==State::Owned);
        let before=read_snapshot(&w);
        s.begin_manual(&a,1,true);
        s.confirm_manual(&a,1,true);
        fail.store(true,Ordering::Release);
        drive(&w,&m,&mut s,&mut n,|s,_|s.state(&a)==State::ReviewRequired&&!s.needs_service());
        assert_eq!(read_snapshot(&w),before);
        assert!(!s.want(&a,NativeValue::Mute(true),1,true));
        assert_eq!(n.writes.len(),1);
    }

    #[test]
    fn untracked_failed_manual_does_not_create_phantom_recovery() {
        let (w, _m, mut s, _n) = setup();
        let a = scope(Field::Volume, "a");
        s.begin_manual(&a, 1, false);
        assert_eq!(s.state(&a), State::Suppressed);
        assert!(!s.review_required());
        assert!(!s.want(&a, value(0.2), 1, true));
        assert!(read_snapshot(&w).get(&a).is_none());
        assert!(s.want(&a, value(0.3), 2, true));
    }

    #[test]
    fn vanished_scope_never_retargets_replacement() {
        let (w, m, mut s, mut n) = setup();
        let a = scope(Field::Mute, "a");
        let replacement = scope(Field::Mute, "replacement");
        add(&mut n, &a, NativeValue::Mute(false), "music");
        add(&mut n, &replacement, NativeValue::Mute(false), "music");
        s.want(&a, NativeValue::Mute(true), 1, true);
        drive(&w, &m, &mut s, &mut n, |s, _| s.state(&a) == State::Owned);
        n.observations.remove(&a);
        s.unavailable(&a);
        s.release_all();
        s.tick(&w);
        assert!(s.review_required());
        assert_eq!(n.observations[&replacement].value, NativeValue::Mute(false));
        assert_eq!(n.writes.len(), 1);
    }
    #[test]
    fn release_before_first_native_claim_does_not_apply_new_attenuation() {
        let (w, m, mut s, mut n) = setup();
        let a = scope(Field::Volume, "a");
        add(&mut n, &a, value(0.8), "music");
        s.want(&a, value(0.2), 1, true);
        s.tick(&w);
        s.release_all();
        drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
        assert_eq!(n.writes.len(), 0);
        assert_eq!(n.observations[&a].value, value(0.8));
        assert!(!s.review_required());
        assert!(s.want(&a, value(0.3), 2, true));
        drive(&w, &m, &mut s, &mut n, |s, _| s.state(&a) == State::Owned);
        s.release_all();
        drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
        assert_eq!(n.observations[&a].value, value(0.8));
        assert_eq!(n.writes.len(), 2);
        // A second completed episode needs its own fresh epoch.
        assert!(s.want(&a, value(0.2), 3, true));
        drive(&w, &m, &mut s, &mut n, |s, _| s.state(&a) == State::Owned);
        s.release_all();
        drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
        assert_eq!(n.writes.len(), 4);
    }
    #[test]
    fn release_during_owned_update_finishes_then_restores_exact_baseline() {
        let (w, m, mut s, mut n) = setup();
        let a = scope(Field::Volume, "a");
        add(&mut n, &a, value(0.8), "music");
        s.want(&a, value(0.4), 1, true);
        drive(&w, &m, &mut s, &mut n, |s, _| s.state(&a) == State::Owned);
        s.want(&a, value(0.2), 1, true);
        s.tick(&w);
        s.release_all();
        drive(&w, &m, &mut s, &mut n, |s, _| s.idle());
        assert_eq!(n.observations[&a].value, value(0.8));
        assert!(!s.review_required());
    }
    #[test]
    fn review_reservation_excludes_auto_and_terminal_review_needs_new_epoch() {
        let (_w, _m, mut scheduler, _n) = setup();
        let scope = scope(Field::Volume, "prior-review");
        assert!(scheduler.reserve_review(&scope));
        assert_eq!(scheduler.state(&scope), State::ReviewRequired);
        assert!(!scheduler.want(&scope, value(0.2), 4, true));
        scheduler.finish_review(&scope, 4);
        assert_eq!(scheduler.state(&scope), State::Suppressed);
        assert!(!scheduler.want(&scope, value(0.2), 4, true));
        assert!(!scheduler.want(&scope, value(0.2), 5, false));
        assert!(scheduler.want(&scope, value(0.2), 5, true));
    }
}
