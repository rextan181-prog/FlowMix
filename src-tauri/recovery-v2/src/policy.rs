//! Guarded owner/coordinator. This is native-adapter-independent foundation,
//! not a WASAPI implementation or atomic OS compare-and-set guarantee.
use crate::schema::{
    Entry, LegacyCandidate, NativeValue, Phase, Scope, Snapshot, Stamp, MAX_ENTRIES,
};
use crate::store::{JournalIo, JournalStore, StoreError};
use std::collections::{BTreeMap, BTreeSet};

pub use crate::identity::Observation;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeFault(pub &'static str);
pub trait NativeIo {
    /// None for absent/ambiguous/unverified identity or unknown observation.
    /// Adapter must verify exact held process/session/endpoint, real instance ID,
    /// and continuity, not UI grouping or synthetic session identifiers.
    fn observe(&mut self, scope: &Scope) -> Result<Option<Observation>, NativeFault>;
    /// Revalidate exact observation and event context immediately before setter;
    /// HRESULT alone does not establish ownership. No OS compare-and-set exists.
    fn write_verified(
        &mut self,
        expected: &Observation,
        intended: NativeValue,
        stamp: &Stamp,
    ) -> Result<(), NativeFault>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyError {
    Store(StoreError),
    Invalid,
    CounterExhausted,
    ResourceLimit,
}
impl From<StoreError> for PolicyError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NoLease,
    StaleOperation,
    UnknownObservation,
    UnexpectedState,
    PriorRun,
    UserSuperseded,
    NativeFailure,
    ReadbackUnconfirmed,
    StorageUnconfirmed,
    ExpiredTicket,
    NoReview,
    NoChange,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Owned(NativeValue),
    Restored(NativeValue),
    /// Read-only confirmation that no native write is needed; terminal commit succeeded.
    AlreadyDesired,
    Superseded,
    NoWrite(Reason),
    /// Do not claim completion. A native setter may already have applied value.
    Pending(Reason),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyToken {
    scope: Scope,
    run: String,
    epoch: u64,
}
#[derive(Clone, Copy, Debug)]
struct Lease {
    epoch: u64,
    explicit_rearm: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    entry: Entry,
    expected: Observation,
    token: Option<PolicyToken>,
}
impl Prepared {
    pub fn baseline(&self) -> NativeValue {
        self.entry.desired
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Begin {
    Prepared(Box<Prepared>),
    End(Outcome),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assessment {
    Terminal,
    UnknownOrAbsent,
    AlreadyDesired,
    DifferentLive,
    UserConfirmationRequired,
}

/// Restart assessment is read-only. Same currently observed value is not proof
/// a previous run owned it; never automatically restore across a crash.
pub fn assess(entry: &Entry, observed: Option<&Observation>) -> Assessment {
    if entry.phase.terminal() {
        return Assessment::Terminal;
    }
    let Some(o) = observed.filter(|o| {
        o.scope == entry.scope && o.value.valid() && o.value.field() == entry.scope.field
    }) else {
        return Assessment::UnknownOrAbsent;
    };
    if o.value == entry.desired {
        return Assessment::AlreadyDesired;
    }
    if o.value == entry.before || o.value == entry.intended || Some(o.value) == entry.last_owned {
        return Assessment::UserConfirmationRequired;
    }
    Assessment::DifferentLive
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TicketSource {
    V2(Entry),
    Acknowledge(Entry, Assessment),
    Legacy(LegacyCandidate, String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewAction {
    Restore,
    AcknowledgeCurrent,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewTicket {
    nonce: u64,
    expires: u64,
    revision: u64,
    observed: Observation,
    desired: NativeValue,
    source: TicketSource,
}
impl ReviewTicket {
    pub fn scope(&self) -> &Scope {
        &self.observed.scope
    }
    pub fn current_value(&self) -> NativeValue {
        self.observed.value
    }
    pub fn desired_value(&self) -> NativeValue {
        self.desired
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn nonce(&self) -> u64 {
        self.nonce
    }
    pub fn expires_at(&self) -> u64 {
        self.expires
    }
    pub fn action(&self) -> ReviewAction {
        if matches!(self.source, TicketSource::Acknowledge(..)) {
            ReviewAction::AcknowledgeCurrent
        } else {
            ReviewAction::Restore
        }
    }
    pub fn legacy_hint(&self) -> Option<&LegacyCandidate> {
        match &self.source {
            TicketSource::Legacy(l, _) => Some(l),
            _ => None,
        }
    }
}

pub struct Coordinator<I, N> {
    store: JournalStore<I>,
    native: N,
    run: String,
    next_operation: u64,
    next_nonce: u64,
    leases: BTreeMap<Scope, Lease>,
    revoked: BTreeSet<Scope>,
    tickets: BTreeMap<u64, ReviewTicket>,
    finished_operations: BTreeMap<Scope, u64>,
    // If even the cancellation set is exhausted, fail closed for automatic
    // mutations for this run; ordinary manual actions remain available.
    automatic_blocked: bool,
}
impl<I: JournalIo, N: NativeIo> Coordinator<I, N> {
    pub fn new(store: JournalStore<I>, native: N, run: String) -> Result<Self, PolicyError> {
        if run.is_empty() || run.len() > 256 || run.contains('\0') {
            return Err(PolicyError::Invalid);
        }
        Ok(Self {
            store,
            native,
            run,
            next_operation: 0,
            next_nonce: 0,
            leases: BTreeMap::new(),
            revoked: BTreeSet::new(),
            tickets: BTreeMap::new(),
            finished_operations: BTreeMap::new(),
            automatic_blocked: false,
        })
    }
    pub fn into_parts(self) -> (JournalStore<I>, N) {
        (self.store, self.native)
    }
    pub fn review_observe(&mut self, scope: &Scope) -> Option<Observation> {
        self.observe(scope)
    }
    pub fn read_evidence(&mut self) -> Result<crate::store::Loaded, PolicyError> {
        Ok(self.store.load()?)
    }
    pub fn snapshot(&mut self) -> Result<Snapshot, PolicyError> {
        Ok(self.store.load()?.ready()?)
    }
    // Crate-private bridge permit updates and deterministic adapter tests.
    pub(crate) fn native_mut(&mut self) -> &mut N {
        &mut self.native
    }
    #[cfg(test)]
    pub(crate) fn store_mut(&mut self) -> &mut JournalStore<I> {
        &mut self.store
    }

    fn observe(&mut self, scope: &Scope) -> Option<Observation> {
        self.native
            .observe(scope)
            .ok()
            .flatten()
            .filter(|o| o.current_for(scope, &self.run))
    }
    fn op(&mut self) -> Result<u64, PolicyError> {
        self.next_operation = self
            .next_operation
            .checked_add(1)
            .ok_or(PolicyError::CounterExhausted)?;
        Ok(self.next_operation)
    }
    fn stamp(&mut self, obs: &Observation, epoch: u64) -> Result<Stamp, PolicyError> {
        Ok(Stamp {
            run: self.run.clone(),
            operation: self.op()?,
            external_generation: obs.external_generation,
            topology_generation: obs.topology_generation,
            policy_generation: epoch,
        })
    }
    fn commit_entry(&mut self, snap: &Snapshot, e: Entry) -> Result<(), PolicyError> {
        self.store.commit(snap.revision, &snap.with_entry(e))?;
        Ok(())
    }
    fn finish_phase(
        &mut self,
        entry: &Entry,
        phase: Phase,
        last_owned: Option<NativeValue>,
    ) -> bool {
        let Ok(current) = self.snapshot() else {
            return false;
        };
        if current.get(&entry.scope) != Some(entry) {
            return false;
        }
        let mut next = entry.clone();
        next.phase = phase;
        next.last_owned = last_owned;
        self.commit_entry(&current, next).is_ok()
    }
    fn revoke(&mut self, scope: &Scope) {
        if self.revoked.len() >= MAX_ENTRIES && !self.revoked.contains(scope) {
            self.automatic_blocked = true;
        } else {
            self.revoked.insert(scope.clone());
        }
        self.tickets.retain(|_, t| t.scope() != scope);
    }
    fn supersede(&mut self, entry: &Entry) -> Outcome {
        self.revoke(&entry.scope);
        if self.finish_phase(entry, Phase::Superseded, entry.last_owned) {
            Outcome::Superseded
        } else {
            Outcome::Pending(Reason::StorageUnconfirmed)
        }
    }
    fn blocked(&mut self, entry: &Entry, reason: Reason) -> Outcome {
        self.revoke(&entry.scope);
        if self.finish_phase(entry, Phase::Blocked, entry.last_owned) {
            Outcome::Pending(reason)
        } else {
            Outcome::Pending(Reason::StorageUnconfirmed)
        }
    }
    /// Fresh policy boundary supplied by the actual trigger/profile coordinator.
    /// Superseded state requires explicit re-arm. Do not silently mint a lease
    /// for a stale queued gesture. A current owned operation must finish first.
    pub fn authorize_scope(
        &mut self,
        scope: &Scope,
        epoch: u64,
        explicit_rearm: bool,
    ) -> Result<Option<PolicyToken>, PolicyError> {
        if !scope.valid() || epoch == 0 {
            return Err(PolicyError::Invalid);
        }
        if self.automatic_blocked
            || (!self.leases.contains_key(scope) && self.leases.len() >= MAX_ENTRIES)
        {
            return Err(PolicyError::ResourceLimit);
        }
        if self.leases.get(scope).is_some_and(|l| epoch <= l.epoch) {
            return Ok(None);
        }
        if self.revoked.contains(scope) && !explicit_rearm {
            return Ok(None);
        }
        let snap = self.snapshot()?;
        if let Some(e) = snap.get(scope) {
            if !e.phase.terminal() {
                return Ok(None);
            }
            if e.stamp.run == self.run && epoch <= e.stamp.policy_generation {
                return Ok(None);
            }
            if e.phase == Phase::Superseded && !explicit_rearm {
                return Ok(None);
            }
        }
        self.revoked.remove(scope);
        self.leases.insert(
            scope.clone(),
            Lease {
                epoch,
                explicit_rearm,
            },
        );
        Ok(Some(PolicyToken {
            scope: scope.clone(),
            run: self.run.clone(),
            epoch,
        }))
    }
    fn lease_valid(&self, t: &PolicyToken) -> bool {
        !self.automatic_blocked
            && t.run == self.run
            && !self.revoked.contains(&t.scope)
            && self
                .leases
                .get(&t.scope)
                .is_some_and(|l| l.epoch == t.epoch)
    }
    /// A retained lease is also the epoch high-watermark, even after revoke.
    /// Only a live exact owner blocks explicit review.
    fn active_owned_lease(&self, entry: &Entry) -> bool {
        entry.stamp.run == self.run
            && entry.phase == Phase::Owned
            && self.lease_valid(&PolicyToken {
                scope: entry.scope.clone(),
                run: self.run.clone(),
                epoch: entry.stamp.policy_generation,
            })
    }
    /// When a direct user command is received, revoke BEFORE its native API.
    /// Failure to persist this tombstone must not prevent ordinary manual use;
    /// return false for honest UI status and keep revocation in memory.
    pub fn manual_override(&mut self, scope: &Scope) -> bool {
        if !scope.valid() {
            return false;
        }
        self.revoke(scope);
        let Ok(snap) = self.snapshot() else {
            return false;
        };
        match snap.get(scope) {
            None => true,
            Some(e) if e.phase == Phase::Superseded => true,
            Some(e) => self.finish_phase(e, Phase::Superseded, e.last_owned),
        }
    }
    fn same_owned(&self, e: &Entry, o: &Observation, t: &PolicyToken) -> bool {
        e.stamp.run == self.run
            && e.stamp.policy_generation == t.epoch
            && e.stamp.external_generation == o.external_generation
            && e.stamp.topology_generation == o.topology_generation
            && Some(o.value) == e.last_owned
    }
    pub fn begin_effect(
        &mut self,
        t: &PolicyToken,
        intended: NativeValue,
    ) -> Result<Begin, PolicyError> {
        if !intended.valid() || intended.field() != t.scope.field {
            return Err(PolicyError::Invalid);
        }
        if !self.lease_valid(t) {
            return Ok(Begin::End(Outcome::NoWrite(Reason::NoLease)));
        }
        let snap = self.snapshot()?;
        let old = snap.get(&t.scope);
        let Some(observed) = self.observe(&t.scope) else {
            return Ok(Begin::End(Outcome::Pending(Reason::UnknownObservation)));
        };
        let previous_owned = match old {
            None => None,
            Some(e) if e.phase == Phase::Owned => {
                if e.stamp.run != self.run {
                    return Ok(Begin::End(Outcome::NoWrite(Reason::PriorRun)));
                }
                if !self.same_owned(e, &observed, t) {
                    return Ok(Begin::End(self.supersede(e)));
                }
                Some(e)
            }
            Some(e) if e.phase.terminal() => {
                if e.stamp.run == self.run && t.epoch <= e.stamp.policy_generation {
                    return Ok(Begin::End(Outcome::NoWrite(Reason::StaleOperation)));
                }
                if e.phase == Phase::Superseded && !self.leases[&t.scope].explicit_rearm {
                    return Ok(Begin::End(Outcome::NoWrite(Reason::UserSuperseded)));
                }
                None
            }
            _ => return Ok(Begin::End(Outcome::Pending(Reason::UnexpectedState))),
        };
        if observed.value == intended {
            return Ok(Begin::End(Outcome::NoWrite(Reason::NoChange)));
        }
        let stamp = self.stamp(&observed, t.epoch)?;
        let e = Entry {
            scope: t.scope.clone(),
            phase: Phase::Prepared,
            stamp,
            desired: previous_owned.map_or(observed.value, |e| e.desired),
            before: observed.value,
            intended,
            last_owned: previous_owned.and_then(|e| e.last_owned),
        };
        self.commit_entry(&snap, e.clone())?;
        Ok(Begin::Prepared(Box::new(Prepared {
            entry: e,
            expected: observed,
            token: Some(t.clone()),
        })))
    }
    pub fn begin_restore(&mut self, t: &PolicyToken) -> Result<Begin, PolicyError> {
        if !self.lease_valid(t) {
            return Ok(Begin::End(Outcome::NoWrite(Reason::NoLease)));
        }
        let snap = self.snapshot()?;
        let Some(old) = snap.get(&t.scope) else {
            return Ok(Begin::End(Outcome::NoWrite(Reason::UnexpectedState)));
        };
        if old.phase != Phase::Owned {
            return Ok(Begin::End(Outcome::Pending(Reason::UnexpectedState)));
        }
        if old.stamp.run != self.run {
            return Ok(Begin::End(Outcome::NoWrite(Reason::PriorRun)));
        }
        let Some(observed) = self.observe(&t.scope) else {
            return Ok(Begin::End(Outcome::Pending(Reason::UnknownObservation)));
        };
        if !self.same_owned(old, &observed, t) {
            return Ok(Begin::End(self.supersede(old)));
        }
        if observed.value == old.desired {
            return Ok(Begin::End(
                if self.finish_phase(old, Phase::Resolved, old.last_owned) {
                    Outcome::AlreadyDesired
                } else {
                    Outcome::Pending(Reason::StorageUnconfirmed)
                },
            ));
        }
        let e = Entry {
            phase: Phase::Restoring,
            stamp: self.stamp(&observed, t.epoch)?,
            before: observed.value,
            intended: old.desired,
            ..old.clone()
        };
        self.commit_entry(&snap, e.clone())?;
        Ok(Begin::Prepared(Box::new(Prepared {
            entry: e,
            expected: observed,
            token: Some(t.clone()),
        })))
    }
    /// The caller may delay/drop Prepared, but no setter happens without this
    /// recheck. Duplicate or stale token fails. A failed native response never
    /// establishes a new owned value, even if readback happens to match target.
    /// Caller is the serial worker with atomic proof no native setter was
    /// claimed. Only a first Prepared operation with no prior owner qualifies.
    /// Durable terminalization is required before reporting no pending mutation.
    pub(crate) fn cancel_unissued_first(&mut self, prepared: &Prepared) -> bool {
        let expected = &prepared.entry;
        if expected.phase != Phase::Prepared
            || expected.last_owned.is_some()
            || expected.stamp.run != self.run
        {
            return false;
        }
        let Ok(current) = self.snapshot() else {
            return false;
        };
        let Some(entry) = current.get(&expected.scope) else {
            return false;
        };
        if entry.stamp != expected.stamp
            || entry.desired != expected.desired
            || entry.before != expected.before
            || entry.intended != expected.intended
            || entry.last_owned.is_some()
        {
            return false;
        }
        if entry.phase.terminal() {
            return true;
        }
        if !matches!(entry.phase, Phase::Prepared | Phase::Blocked) {
            return false;
        }
        self.finish_phase(entry, Phase::Resolved, None)
    }
    pub fn finish(&mut self, prepared: Prepared) -> Outcome {
        let Prepared {
            entry,
            expected,
            token,
        } = prepared;
        if token.as_ref().is_some_and(|t| !self.lease_valid(t)) {
            return Outcome::NoWrite(Reason::NoLease);
        }
        if !matches!(
            entry.phase,
            Phase::Prepared | Phase::Restoring | Phase::UserRestoreIntent
        ) || entry.stamp.run != self.run
        {
            return Outcome::NoWrite(Reason::StaleOperation);
        }
        // Consume once in memory even if a subsequent store transition fails.
        // Bound memory by one high-watermark per exact scope, not every fade tick.
        if self
            .finished_operations
            .get(&entry.scope)
            .is_some_and(|op| *op >= entry.stamp.operation)
        {
            return Outcome::NoWrite(Reason::StaleOperation);
        }
        self.finished_operations
            .insert(entry.scope.clone(), entry.stamp.operation);
        let Ok(snap) = self.snapshot() else {
            self.revoke(&entry.scope);
            return Outcome::Pending(Reason::StorageUnconfirmed);
        };
        if snap.get(&entry.scope) != Some(&entry) {
            return Outcome::NoWrite(Reason::StaleOperation);
        }
        let Some(now) = self.observe(&entry.scope) else {
            return self.blocked(&entry, Reason::UnknownObservation);
        };
        if now != expected {
            return self.supersede(&entry);
        }
        if entry.phase == Phase::UserRestoreIntent && now.value == entry.intended {
            return if self.finish_phase(&entry, Phase::Resolved, entry.last_owned) {
                Outcome::AlreadyDesired
            } else {
                Outcome::Pending(Reason::StorageUnconfirmed)
            };
        }
        let written = self
            .native
            .write_verified(&expected, entry.intended, &entry.stamp)
            .is_ok();
        let observed = self.observe(&entry.scope);
        if let Some(ref o) = observed {
            if o.external_generation != expected.external_generation
                || o.topology_generation != expected.topology_generation
            {
                return self.supersede(&entry);
            }
        }
        if !written {
            return self.blocked(&entry, Reason::NativeFailure);
        }
        if observed.as_ref().is_none_or(|o| o.value != entry.intended) {
            return self.blocked(&entry, Reason::ReadbackUnconfirmed);
        }
        if token.as_ref().is_some_and(|t| !self.lease_valid(t)) {
            return Outcome::Pending(Reason::StaleOperation);
        }
        let phase = if entry.phase == Phase::Prepared {
            Phase::Owned
        } else {
            Phase::Resolved
        };
        let last_owned = if phase == Phase::Owned {
            Some(entry.intended)
        } else {
            entry.last_owned
        };
        if !self.finish_phase(&entry, phase, last_owned) {
            self.revoke(&entry.scope);
            return Outcome::Pending(Reason::StorageUnconfirmed);
        }
        if phase == Phase::Owned {
            Outcome::Owned(entry.intended)
        } else {
            Outcome::Restored(entry.intended)
        }
    }
    pub fn reconcile_read_only(
        &mut self,
        scope: &Scope,
    ) -> Result<(Assessment, bool), PolicyError> {
        let snap = self.snapshot()?;
        let Some(e) = snap.get(scope) else {
            return Ok((Assessment::UnknownOrAbsent, false));
        };
        let observed = self.observe(scope);
        let decision = assess(e, observed.as_ref());
        let updated = match decision {
            Assessment::AlreadyDesired => self.finish_phase(e, Phase::Resolved, e.last_owned),
            Assessment::DifferentLive => matches!(self.supersede(e), Outcome::Superseded),
            _ => false,
        };
        Ok((decision, updated))
    }
    fn ticket(
        &mut self,
        revision: u64,
        observed: Observation,
        desired: NativeValue,
        source: TicketSource,
        now: u64,
        ttl: u64,
    ) -> Result<ReviewTicket, PolicyError> {
        if ttl == 0 || ttl > 120 {
            return Err(PolicyError::Invalid);
        }
        self.tickets
            .retain(|_, t| t.expires >= now && t.scope() != &observed.scope);
        if self.tickets.len() >= 128 {
            return Err(PolicyError::Invalid);
        }
        self.next_nonce = self
            .next_nonce
            .checked_add(1)
            .ok_or(PolicyError::CounterExhausted)?;
        let ticket = ReviewTicket {
            nonce: self.next_nonce,
            expires: now.checked_add(ttl).ok_or(PolicyError::CounterExhausted)?,
            revision,
            observed,
            desired,
            source,
        };
        self.tickets.insert(ticket.nonce, ticket.clone());
        Ok(ticket)
    }
    /// Internal worker only: the MTA has excluded a specific unresolved
    /// current-run scope from automation, preserving its durable evidence.
    pub(crate) fn suspend_for_review(&mut self, scope: &Scope) {
        self.revoke(scope);
    }
    pub fn offer_review(
        &mut self,
        scope: &Scope,
        now: u64,
        ttl: u64,
    ) -> Result<Option<ReviewTicket>, PolicyError> {
        let snap = self.snapshot()?;
        let Some(e) = snap.get(scope) else {
            return Ok(None);
        };
        if self.active_owned_lease(e) {
            return Ok(None);
        }
        let Some(o) = self.observe(scope) else {
            return Ok(None);
        };
        if assess(e, Some(&o)) != Assessment::UserConfirmationRequired {
            return Ok(None);
        }
        self.ticket(
            snap.revision,
            o,
            e.desired,
            TicketSource::V2(e.clone()),
            now,
            ttl,
        )
        .map(Some)
    }
    /// Explicit no-setter acknowledgement of an exact old/blocked record.
    /// No implicit terminalization during read-only refresh. The same
    /// one-time revision/native-generation ticket binds the user's choice.
    pub fn offer_acknowledge(
        &mut self,
        scope: &Scope,
        now: u64,
        ttl: u64,
    ) -> Result<Option<ReviewTicket>, PolicyError> {
        let snap = self.snapshot()?;
        let Some(entry) = snap.get(scope) else {
            return Ok(None);
        };
        if self.active_owned_lease(entry) {
            return Ok(None);
        }
        let Some(observed) = self.observe(scope) else {
            return Ok(None);
        };
        let decision = assess(entry, Some(&observed));
        if !matches!(
            decision,
            Assessment::AlreadyDesired | Assessment::DifferentLive
        ) {
            return Ok(None);
        }
        self.ticket(
            snap.revision,
            observed,
            entry.desired,
            TicketSource::Acknowledge(entry.clone(), decision),
            now,
            ttl,
        )
        .map(Some)
    }
    /// The UI must manually select the exact newly verified session even for a
    /// legacy hint. App key is just the candidate filter, never ownership.
    pub fn offer_legacy_review(
        &mut self,
        legacy: &LegacyCandidate,
        scope: &Scope,
        now: u64,
        ttl: u64,
    ) -> Result<Option<ReviewTicket>, PolicyError> {
        let snap = self.snapshot()?;
        let Some(d) = snap.migration_digest.clone() else {
            return Ok(None);
        };
        if !snap.legacy.contains(legacy)
            || snap.get(scope).is_some()
            || legacy.desired_ui.field() != scope.field
        {
            return Ok(None);
        }
        let Some(o) = self.observe(scope) else {
            return Ok(None);
        };
        if o.app_key != legacy.app_key {
            return Ok(None);
        }
        let desired = legacy
            .desired_ui
            .approved_native_value()
            .ok_or(PolicyError::Invalid)?;
        self.ticket(
            snap.revision,
            o,
            desired,
            TicketSource::Legacy(legacy.clone(), d),
            now,
            ttl,
        )
        .map(Some)
    }
    /// Consumes the one-time reviewed selection. This is a new explicit user
    /// restore, not automatic ownership, and still has durable intent/readback.
    pub fn confirm_review(
        &mut self,
        ticket: ReviewTicket,
        now: u64,
    ) -> Result<Outcome, PolicyError> {
        if self.tickets.remove(&ticket.nonce) != Some(ticket.clone()) || now >= ticket.expires {
            return Ok(Outcome::NoWrite(Reason::ExpiredTicket));
        }
        let snap = self.snapshot()?;
        let scope = ticket.scope().clone();
        if snap.revision != ticket.revision {
            return Ok(Outcome::NoWrite(Reason::StaleOperation));
        }
        let Some(o) = self.observe(&scope) else {
            return Ok(Outcome::NoWrite(Reason::UnknownObservation));
        };
        if o != ticket.observed {
            return Ok(Outcome::NoWrite(Reason::StaleOperation));
        }
        if let TicketSource::Acknowledge(old, decision) = &ticket.source {
            if snap.get(&scope) != Some(old) || assess(old, Some(&o)) != *decision {
                return Ok(Outcome::NoWrite(Reason::StaleOperation));
            }
            // Fresh exact second observation directly before terminal commit.
            // No setter is ever invoked in this branch.
            if self.observe(&scope) != Some(o) {
                return Ok(Outcome::NoWrite(Reason::StaleOperation));
            }
            self.revoke(&scope);
            let phase = match decision {
                Assessment::AlreadyDesired => Phase::Resolved,
                Assessment::DifferentLive => Phase::Superseded,
                _ => return Ok(Outcome::NoWrite(Reason::NoReview)),
            };
            if !self.finish_phase(old, phase, old.last_owned) {
                return Ok(Outcome::Pending(Reason::StorageUnconfirmed));
            }
            return Ok(if phase == Phase::Resolved {
                Outcome::AlreadyDesired
            } else {
                Outcome::Superseded
            });
        }
        let old = match &ticket.source {
            TicketSource::V2(old)
                if snap.get(&scope) == Some(old)
                    && assess(old, Some(&o)) == Assessment::UserConfirmationRequired =>
            {
                Some(old)
            }
            TicketSource::Legacy(l, d)
                if snap.migration_digest.as_ref() == Some(d)
                    && snap.legacy.contains(l)
                    && snap.get(&scope).is_none()
                    && o.app_key == l.app_key =>
            {
                None
            }
            _ => return Ok(Outcome::NoWrite(Reason::NoReview)),
        };
        self.revoke(&scope);
        let epoch = old.map_or(1, |e| e.stamp.policy_generation.max(1));
        let e = Entry {
            scope,
            phase: Phase::UserRestoreIntent,
            stamp: self.stamp(&o, epoch)?,
            desired: ticket.desired,
            before: o.value,
            intended: ticket.desired,
            last_owned: old.and_then(|e| e.last_owned),
        };
        self.commit_entry(&snap, e.clone())?;
        Ok(self.finish(Prepared {
            entry: e,
            expected: o,
            token: None,
        }))
    }
}
