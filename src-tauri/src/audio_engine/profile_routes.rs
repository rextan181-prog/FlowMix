//! Explicit profile-route policy and temporary ownership journal. No Windows calls.
//! The audio worker obtains fresh policy reads for all three render roles, then
//! executes validate -> one write -> acknowledge serially, never across manual IPC.
//! Unconfirmed data and conflicting roles/PIDs fail closed. Playback routing remains
//! the responsibility of the OS adapter; a verified policy read is not audible proof.

use std::collections::{BTreeMap, BTreeSet, HashSet};

/// A profile may explicitly request system default; absence of a map entry means
/// leave that app alone. Unknown policy is represented by None in Observation,
/// not by SystemDefault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    SystemDefault,
    Endpoint(String),
}

impl Route {
    fn valid(&self) -> bool {
        match self {
            Self::SystemDefault => true,
            Self::Endpoint(id) => !id.trim().is_empty() && id == id.trim() && !id.chars().any(char::is_control),
        }
    }

    /// Missing/disconnected requested output is always Windows default, never
    /// the first enumerated output or a guessed ID.
    pub(crate) fn available(&self, outputs: &HashSet<String>) -> Self {
        match self {
            Self::Endpoint(id) if !outputs.contains(id) => Self::SystemDefault,
            _ => self.clone(),
        }
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key == key.trim() && !key.chars().any(char::is_control)
        && !key.starts_with("__") && !key.starts_with("pid:") && key != "unknown"
        && !key.starts_with("input::") && !key.starts_with("output::")
}

/// Canonical app identity supplied by the existing grouping code, plus a verified
/// creation marker for the exact process. Never infer identity from a PID alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessIdentity {
    pub(crate) app_key: String,
    pub(crate) pid: u32,
    pub(crate) started_at: u64,
}

impl ProcessIdentity {
    pub(crate) fn new(app_key: &str, pid: u32, started_at: u64) -> Option<Self> {
        (valid_key(app_key) && pid != 0 && started_at != 0).then(|| Self {
            app_key: app_key.to_owned(), pid, started_at,
        })
    }

    fn valid(&self) -> bool {
        valid_key(&self.app_key) && self.pid != 0 && self.started_at != 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Observation {
    pub(crate) identity: ProcessIdentity,
    /// Some only after all render roles are confirmed equal.
    pub(crate) current: Option<Route>,
}

impl Observation {
    /// Each role uses None for query error and Some(SystemDefault) only for a
    /// confirmed unset route. Split user-assigned roles are never flattened.
    pub(crate) fn from_roles(identity: ProcessIdentity, roles: [Option<Route>; 3]) -> Self {
        let [a, b, c] = roles;
        let current = match (a, b, c) {
            (Some(a), Some(b), Some(c)) if a == b && a == c && a.valid() => Some(a),
            _ => None,
        };
        Self { identity, current }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProfilePlan {
    routes: BTreeMap<String, Route>,
}

impl ProfilePlan {
    /// Reject duplicate app keys and invalid values, rather than silently choosing
    /// which profile entry to apply.
    pub(crate) fn new(entries: impl IntoIterator<Item = (String, Route)>) -> Result<Self, &'static str> {
        let mut routes = BTreeMap::new();
        for (key, route) in entries {
            if !valid_key(&key) || !route.valid() { return Err("invalid app route"); }
            if routes.insert(key, route).is_some() { return Err("duplicate app route"); }
        }
        Ok(Self { routes })
    }

    pub(crate) fn get(&self, app_key: &str) -> Option<&Route> {
        self.routes.get(app_key)
    }
}

/// All known PIDs for one canonical app must agree. A conflicting process
/// identity in the same frame can indicate PID reuse; defer rather than guess.
pub(crate) fn consensus<'a>(app_key: &str, observations: &'a [Observation]) -> Option<(&'a ProcessIdentity, &'a Route)> {
    let mut group = observations.iter().filter(|o| o.identity.app_key == app_key);
    let first = group.next()?;
    let route = first.current.as_ref()?;
    if !route.valid() { return None; }
    let valid = |o: &Observation| {
        o.identity.valid() && o.current.as_ref() == Some(route)
            && !observations.iter().any(|other| other.identity.pid == o.identity.pid && other.identity != o.identity)
    };
    if !valid(first) { return None; }
    let mut identity = &first.identity;
    for o in group {
        if !valid(o) { return None; }
        if o.identity.pid < identity.pid { identity = &o.identity; }
    }
    Some((identity, route))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IntentKind { Apply, Restore }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Intent {
    pub(crate) generation: u64,
    pub(crate) sequence: u64,
    pub(crate) identity: ProcessIdentity,
    pub(crate) expected: Route,
    pub(crate) target: Route,
    pub(crate) kind: IntentKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Applied,
    Restored,
    /// The readback still equals expected; no confirmed modification occurred.
    NotChanged,
    /// Failed/partial/ambiguous readback: don't claim ownership or retry blindly.
    Indeterminate,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppStatus {
    PendingObservation,
    Observed,
    Owned,
    PendingRestore,
    Suppressed,
    ApplyFailed,
    RestoreFailed,
    Indeterminate,
}

#[derive(Clone, Debug)]
struct Entry {
    previous: Route,
    expected: Route,
    owned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfirmedRestore {
    app_key: String,
    previous: Route,
    actual: Route,
}

/// Owned state lasts for a temporary automation lease. Windows persists per-app
/// render policies; if an app exits, retain its confirmed previous/last-applied
/// pair but never address the old PID. A returning canonical app may be restored
/// only if its fresh route equals the last confirmed value. A different/unknown
/// value is not evidence that we still own it.
#[derive(Default)]
pub(crate) struct Journal {
    plan: ProfilePlan,
    entries: BTreeMap<String, Entry>,
    suppressed: HashSet<String>,
    apply_failed: HashSet<String>,
    restore_failed: HashSet<String>,
    /// Failed/partial write from which a safe rollback could not be confirmed.
    indeterminate: BTreeMap<String, Route>,
    /// Propagate out-of-band changes from temporary to paused permanent plan.
    relinquished: HashSet<String>,
    /// Verified temporary restorations (including a controlled default fallback)
    /// are our own changes, not out-of-band edits against the paused permanent plan.
    confirmed_restores: Vec<ConfirmedRestore>,
    generation: u64,
    sequence: u64,
    pending: Option<Intent>,
}

impl Journal {
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
    }

    /// Enter/change an automated profile. Keep the original route of any app
    /// already owned; removed targets restore safely, even if they return later.
    /// Call only between completed writes, never with an in-flight OS call.
    pub(crate) fn set_plan(&mut self, plan: ProfilePlan) {
        if self.plan == plan { return; }
        self.invalidate();
        self.entries.retain(|key, entry| entry.owned || plan.get(key).is_some());
        // Manual override lasts while that app remains in this lease.
        self.suppressed.retain(|key| plan.get(key).is_some() && self.plan.get(key).is_some());
        self.apply_failed.clear();
        self.restore_failed.clear();
        self.plan = plan;
    }

    /// The permanent plan is not a temporary lease. Removing its explicit route
    /// leaves Windows as-is, while existing observations/manual overrides stay.
    pub(crate) fn set_permanent_plan(&mut self, plan: ProfilePlan) {
        self.set_plan(plan);
        self.entries.retain(|key, _| self.plan.get(key).is_some());
        self.restore_failed.clear();
    }

    pub(crate) fn report_keys(&self) -> BTreeSet<String> {
        self.plan.routes.keys().chain(self.entries.keys()).chain(self.indeterminate.keys()).cloned().collect()
    }

    /// A blocked or failed entry is reported, but should not cause COM polling
    /// until a new explicit plan or safe restoration makes it actionable again.
    pub(crate) fn poll_keys(&self) -> impl Iterator<Item=String> + '_ {
        self.report_keys().into_iter().filter(|key| !matches!(self.status(key),
            Some(AppStatus::Suppressed|AppStatus::Indeterminate|AppStatus::ApplyFailed|AppStatus::RestoreFailed)))
    }

    /// The caller can omit protected/pending-restoration apps from another plan.
    pub(crate) fn blocks_app(&self, key: &str) -> bool {
        self.plan.get(key).is_some() || self.entries.get(key).is_some_and(|e| e.owned)
            || self.indeterminate.contains_key(key)
    }

    pub(crate) fn requested_route(&self, key: &str) -> Option<&Route> {
        self.plan.get(key).or_else(|| self.entries.get(key).filter(|e| e.owned).map(|e| &e.previous))
            .or_else(|| self.indeterminate.get(key))
    }

    pub(crate) fn take_relinquished(&mut self) -> HashSet<String> {
        std::mem::take(&mut self.relinquished)
    }

    pub(crate) fn take_confirmed_restores(&mut self) -> Vec<ConfirmedRestore> {
        std::mem::take(&mut self.confirmed_restores)
    }

    /// Transfer only a confirmed restore whose original baseline matches this
    /// journal's expectation. Never unsuppress a manual change or uncertain write.
    pub(crate) fn accept_temporary_restore(&mut self, restore: &ConfirmedRestore) {
        let key = &restore.app_key;
        if self.suppressed.contains(key) || self.indeterminate.contains_key(key) {
            return;
        }
        if let Some(entry) = self.entries.get_mut(key) {
            if entry.expected == restore.previous {
                entry.expected = restore.actual.clone();
            }
        }
    }

    fn record_confirmed_restore(&mut self, key: &str, actual: &Route) {
        if let Some(entry) = self.entries.remove(key) {
            if entry.owned {
                self.confirmed_restores.push(ConfirmedRestore {
                    app_key: key.to_owned(), previous: entry.previous, actual: actual.clone(),
                });
            }
        }
    }

    /// End game automation: restore owned entries when a verified live app is
    /// available. Gone apps stay pending, not addressed through stale PID values.
    pub(crate) fn end(&mut self) {
        self.set_plan(ProfilePlan::default());
    }

    /// Manual route action wins even if it happens to request the same endpoint.
    pub(crate) fn manual_override(&mut self, app_key: &str) {
        if self.entries.remove(app_key).is_some() || self.plan.get(app_key).is_some()
            || self.indeterminate.contains_key(app_key) {
            self.relinquished.insert(app_key.to_owned());
        }
        self.indeterminate.remove(app_key);
        self.apply_failed.remove(app_key);
        self.restore_failed.remove(app_key);
        if self.plan.get(app_key).is_some() {
            self.suppressed.insert(app_key.to_owned());
        }
        if self.pending.as_ref().is_some_and(|p| p.identity.app_key == app_key) {
            self.pending = None;
        }
    }

    /// A manual profile switch invalidates all temporary work. The chosen manual
    /// profile owns subsequent routing; do not restore over it.
    pub(crate) fn abandon_for_manual_profile(&mut self) {
        self.invalidate();
        self.plan = ProfilePlan::default();
        self.entries.clear();
        self.suppressed.clear();
        self.apply_failed.clear();
        self.restore_failed.clear();
        self.indeterminate.clear();
        self.relinquished.clear();
        self.confirmed_restores.clear();
    }

    pub(crate) fn status(&self, app_key: &str) -> Option<AppStatus> {
        if self.indeterminate.contains_key(app_key) { return Some(AppStatus::Indeterminate); }
        if self.suppressed.contains(app_key) { return Some(AppStatus::Suppressed); }
        if self.restore_failed.contains(app_key) { return Some(AppStatus::RestoreFailed); }
        if self.apply_failed.contains(app_key) { return Some(AppStatus::ApplyFailed); }
        if let Some(entry) = self.entries.get(app_key) {
            return Some(if entry.owned && self.plan.get(app_key).is_none() {
                AppStatus::PendingRestore
            } else if entry.owned { AppStatus::Owned } else { AppStatus::Observed });
        }
        self.plan.get(app_key).map(|_| AppStatus::PendingObservation)
    }

    /// Explicit retry after a transient policy failure; a manual/uncertain
    /// suppression is not cleared by retry. The next write still validates CAS.
    #[cfg(test)]
    pub(crate) fn retry_failed(&mut self, app_key: &str) {
        self.apply_failed.remove(app_key);
        self.restore_failed.remove(app_key);
    }

    /// One intent at a time, from a complete, fresh observation frame and
    /// complete active-render endpoint list. If either enumeration failed, caller
    /// must skip this tick rather than pass a fabricated empty list.
    pub(crate) fn next_intent(
        &mut self,
        observations: &[Observation],
        outputs: &HashSet<String>,
    ) -> Option<Intent> {
        if self.pending.is_some() { return None; }
        let keys: BTreeSet<_> = self.plan.routes.keys().chain(self.entries.keys()).cloned().collect();
        for app_key in keys {
            if self.suppressed.contains(&app_key) || self.indeterminate.contains_key(&app_key) { continue; }
            let Some((identity, current)) = consensus(&app_key, observations) else { continue; };
            if self.entries.get(&app_key).is_some_and(|entry| &entry.expected != current) {
                // Out-of-band/manual change (including after a process restarted).
                self.manual_override(&app_key);
                continue;
            }

            let (kind, target) = if let Some(route) = self.plan.get(&app_key) {
                self.entries.entry(app_key.clone()).or_insert_with(|| Entry {
                    previous: current.clone(), expected: current.clone(), owned: false,
                });
                if self.apply_failed.contains(&app_key) { continue; }
                (IntentKind::Apply, route.available(outputs))
            } else {
                let Some(entry) = self.entries.get(&app_key) else { continue; };
                if !entry.owned || self.restore_failed.contains(&app_key) { continue; }
                (IntentKind::Restore, entry.previous.available(outputs))
            };

            if target == *current {
                // Already at desired route (possibly an intentional choice by the
                // user): don't claim an untouched route or fabricate a write.
                if kind == IntentKind::Restore { self.record_confirmed_restore(&app_key, current); }
                continue;
            }
            self.sequence = self.sequence.wrapping_add(1);
            let intent = Intent {
                generation: self.generation, sequence: self.sequence, identity: identity.clone(),
                expected: current.clone(), target, kind,
            };
            self.pending = Some(intent.clone());
            return Some(intent);
        }
        None
    }

    fn current_intent(&self, intent: &Intent) -> bool {
        self.pending.as_ref() == Some(intent) && intent.generation == self.generation
    }

    /// Check immediately before the OS call, against fresh policy reads and
    /// PID/creation identity. Do not write if false; cancel that unexecuted intent.
    pub(crate) fn validate(&self, intent: &Intent, observations: &[Observation], outputs: &HashSet<String>) -> bool {
        if !self.current_intent(intent) { return false; }
        let key = &intent.identity.app_key;
        let Some((_, route)) = consensus(key, observations) else { return false; };
        if *route != intent.expected || !observations.iter().any(|o| o.identity == intent.identity) {
            return false;
        }
        let target = match intent.kind {
            IntentKind::Apply => self.plan.get(key).map(|r| r.available(outputs)),
            IntentKind::Restore => self.entries.get(key).filter(|e| e.owned && self.plan.get(key).is_none())
                .map(|e| e.previous.available(outputs)),
        };
        target.as_ref() == Some(&intent.target)
    }

    /// For an intent which was not executed (failed preflight), release the slot.
    pub(crate) fn cancel_unexecuted(&mut self, intent: &Intent) -> bool {
        if !self.current_intent(intent) { return false; }
        self.pending = None;
        true
    }

    /// Immediately after execution, acknowledge with actual fresh route reads,
    /// not the requested value. Mixed roles/unknown/PID reuse are indeterminate;
    /// never claim ownership based only on an HRESULT or selected route.
    pub(crate) fn acknowledge(&mut self, intent: &Intent, observations: &[Observation]) -> Outcome {
        if !self.current_intent(intent) { return Outcome::Stale; }
        self.pending = None;
        let key = &intent.identity.app_key;
        let observed = consensus(key, observations).map(|(_, current)| current)
            .filter(|_| observations.iter().any(|o| o.identity == intent.identity));
        if observed == Some(&intent.target) {
            return match intent.kind {
                IntentKind::Apply => {
                    let Some(entry) = self.entries.get_mut(key) else { return Outcome::Stale; };
                    entry.expected = intent.target.clone();
                    entry.owned = true;
                    self.apply_failed.remove(key);
                    Outcome::Applied
                }
                IntentKind::Restore => {
                    self.record_confirmed_restore(key, &intent.target);
                    self.restore_failed.remove(key);
                    Outcome::Restored
                }
            };
        }
        if observed == Some(&intent.expected) {
            // A confirmed unchanged write may be retried explicitly. If a
            // previously owned route exists, retain it for safe restoration.
            match intent.kind {
                IntentKind::Apply => { self.apply_failed.insert(key.clone()); }
                IntentKind::Restore => { self.restore_failed.insert(key.clone()); }
            }
            return Outcome::NotChanged;
        }
        // Partial role write, changed identity or external edit: user wins, not us.
        self.manual_override(key);
        self.indeterminate.insert(key.clone(), intent.target.clone());
        Outcome::Indeterminate
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const CHAT: &str = "discord.exe";
    const GAME: &str = "game.exe";
    fn ep(s: &str) -> Route { Route::Endpoint(s.into()) }
    fn outputs(ids: &[&str]) -> HashSet<String> { ids.iter().map(|s| (*s).into()).collect() }
    fn plan(entries: &[(&str, Route)]) -> ProfilePlan {
        ProfilePlan::new(entries.iter().map(|(k,r)| ((*k).into(),r.clone()))).unwrap()
    }
    fn obs(key: &str, pid: u32, started_at: u64, route: Route) -> Observation {
        Observation::from_roles(ProcessIdentity::new(key,pid,started_at).unwrap(),
            [Some(route.clone()),Some(route.clone()),Some(route)])
    }
    fn committed(j: &mut Journal, frame: &[Observation], next: Route, outputs: &HashSet<String>) -> Intent {
        let intent = j.next_intent(frame, outputs).unwrap();
        assert_eq!(intent.target, next);
        assert!(j.validate(&intent, frame, outputs));
        let updated: Vec<_> = frame.iter().map(|o| {
            if o.identity.app_key == intent.identity.app_key {
                obs(&o.identity.app_key,o.identity.pid,o.identity.started_at,next.clone())
            } else { o.clone() }
        }).collect();
        assert_eq!(j.acknowledge(&intent,&updated),if intent.kind==IntentKind::Apply {Outcome::Applied} else {Outcome::Restored});
        intent
    }

    #[test]
    fn only_explicit_routes_and_known_readbacks_are_eligible() {
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,Route::SystemDefault)]));
        let devices=outputs(&["A","B"]);
        assert_eq!(j.status(CHAT),Some(AppStatus::PendingObservation));
        assert!(j.next_intent(&[obs(GAME,1,1,ep("A"))],&devices).is_none());
        let id=ProcessIdentity::new(CHAT,2,2).unwrap();
        let unknown=Observation::from_roles(id.clone(),[None,Some(Route::SystemDefault),Some(Route::SystemDefault)]);
        let split=Observation::from_roles(id,[Some(ep("A")),Some(ep("B")),Some(ep("A"))]);
        assert!(j.next_intent(&[unknown],&devices).is_none());
        assert!(j.next_intent(&[split],&devices).is_none());
        committed(&mut j,&[obs(CHAT,2,2,ep("A")),obs(GAME,1,1,ep("B"))],Route::SystemDefault,&devices);
        assert_eq!(j.status(CHAT),Some(AppStatus::Owned));
        assert_eq!(j.status(GAME),None);
    }

    #[test]
    fn missing_target_falls_to_default_and_reconnect_respects_owned_value() {
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("headphones"))]));
        let only_speakers=outputs(&["speakers","unrelated"]);
        let both=outputs(&["speakers","headphones","unrelated"]);
        committed(&mut j,&[obs(CHAT,1,2,ep("speakers"))],Route::SystemDefault,&only_speakers);
        committed(&mut j,&[obs(CHAT,1,2,Route::SystemDefault)],ep("headphones"),&both);
        committed(&mut j,&[obs(CHAT,1,2,ep("headphones"))],Route::SystemDefault,&only_speakers);
        j.end();
        committed(&mut j,&[obs(CHAT,1,2,Route::SystemDefault)],ep("speakers"),&only_speakers);
        assert_eq!(j.status(CHAT),None);
    }

    #[test]
    fn manual_changed_route_is_never_reapplied_or_restored() {
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        let devices=outputs(&["A","B","C"]);
        committed(&mut j,&[obs(CHAT,1,2,ep("A"))],ep("B"),&devices);
        let manual=[obs(CHAT,1,2,ep("C"))];
        assert!(j.next_intent(&manual,&devices).is_none());
        assert_eq!(j.status(CHAT),Some(AppStatus::Suppressed));
        j.end();
        assert!(j.next_intent(&manual,&devices).is_none());
    }

    #[test]
    fn same_route_manual_action_and_manual_profile_both_win() {
        let devices=outputs(&["A","B"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut j,&[obs(CHAT,1,2,ep("A"))],ep("B"),&devices);
        j.manual_override(CHAT);
        j.end();
        assert!(j.next_intent(&[obs(CHAT,1,2,ep("B"))],&devices).is_none());
        j.set_plan(plan(&[(CHAT,ep("A"))]));
        let waiting=j.next_intent(&[obs(CHAT,1,2,ep("B"))],&devices).unwrap();
        j.abandon_for_manual_profile();
        assert!(!j.validate(&waiting,&[obs(CHAT,1,2,ep("B"))],&devices));
        assert_eq!(j.acknowledge(&waiting,&[obs(CHAT,1,2,ep("A"))]),Outcome::Stale);
    }

    #[test]
    fn unchanged_initial_route_is_observed_but_never_owned() {
        let devices=outputs(&["A","B"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        assert!(j.next_intent(&[obs(CHAT,1,2,ep("B"))],&devices).is_none());
        assert_eq!(j.status(CHAT),Some(AppStatus::Observed));
        // Unexpected new value after observing desired route is not overridden.
        assert!(j.next_intent(&[obs(CHAT,1,2,ep("A"))],&devices).is_none());
        j.end();
        assert!(j.next_intent(&[obs(CHAT,1,2,ep("A"))],&devices).is_none());
    }

    #[test]
    fn exited_app_restores_only_on_fresh_rearrival_with_matching_persisted_policy() {
        let devices=outputs(&["A","B"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut j,&[obs(CHAT,9,10,ep("A"))],ep("B"),&devices);
        j.end();
        assert_eq!(j.status(CHAT),Some(AppStatus::PendingRestore));
        assert!(j.next_intent(&[],&devices).is_none());
        assert!(j.next_intent(&[obs(GAME,9,20,ep("B"))],&devices).is_none());
        let i=committed(&mut j,&[obs(CHAT,9,30,ep("B"))],ep("A"),&devices);
        assert_eq!(i.identity.started_at,30);
        assert_eq!(i.kind,IntentKind::Restore);
    }

    #[test]
    fn returning_app_with_different_policy_is_not_overwritten() {
        let devices=outputs(&["A","B","C"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut j,&[obs(CHAT,9,10,ep("A"))],ep("B"),&devices);
        j.end();
        assert!(j.next_intent(&[obs(CHAT,9,30,ep("C"))],&devices).is_none());
        assert_eq!(j.status(CHAT),None);
    }

    #[test]
    fn stale_process_token_and_changed_output_topology_block_execution() {
        let devices=outputs(&["A","B"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        let f=[obs(CHAT,9,10,ep("A"))];
        let stale=j.next_intent(&f,&devices).unwrap();
        assert!(!j.validate(&stale,&[obs(CHAT,9,11,ep("A"))],&devices));
        assert!(!j.validate(&stale,&f,&outputs(&["A"])));
        assert!(j.cancel_unexecuted(&stale));
        let fresh=j.next_intent(&[obs(CHAT,9,11,ep("A"))],&devices).unwrap();
        assert_ne!(fresh.sequence,stale.sequence);
        assert_eq!(j.acknowledge(&stale,&[obs(CHAT,9,11,ep("B"))]),Outcome::Stale);
        j.end();
        assert!(!j.validate(&fresh,&[obs(CHAT,9,11,ep("A"))],&devices));
    }

    #[test]
    fn conflicting_duplicate_pid_or_app_roles_defers() {
        let devices=outputs(&["A","B","C"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        assert!(j.next_intent(&[obs(CHAT,9,10,ep("A")),obs(CHAT,10,20,ep("C"))],&devices).is_none());
        assert!(j.next_intent(&[obs(CHAT,9,10,ep("A")),obs(GAME,9,20,ep("A"))],&devices).is_none());
        let f=[obs(CHAT,9,10,ep("A")),obs(CHAT,10,20,ep("A"))];
        let intent=j.next_intent(&f,&devices).unwrap();
        assert!(j.validate(&intent,&f,&devices));
        // One PID/role still on old value; a partial group write is not success.
        assert_eq!(j.acknowledge(&intent,&[obs(CHAT,9,10,ep("B")),obs(CHAT,10,20,ep("A"))]),Outcome::Indeterminate);
        assert_eq!(j.status(CHAT),Some(AppStatus::Indeterminate));
        assert!(j.blocks_app(CHAT));
        assert!(j.take_relinquished().contains(CHAT));
    }

    #[test]
    fn failed_new_write_does_not_claim_ownership_or_retry_unprompted() {
        let devices=outputs(&["A","B"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        let frame=[obs(CHAT,9,10,ep("A"))];
        let i=j.next_intent(&frame,&devices).unwrap();
        assert_eq!(j.acknowledge(&i,&frame),Outcome::NotChanged);
        assert_eq!(j.status(CHAT),Some(AppStatus::ApplyFailed));
        assert!(j.next_intent(&frame,&devices).is_none());
        j.retry_failed(CHAT);
        committed(&mut j,&frame,ep("B"),&devices);
        j.end();
        committed(&mut j,&[obs(CHAT,9,10,ep("B"))],ep("A"),&devices);
    }

    #[test]
    fn failed_restore_waits_and_never_uses_unavailable_previous_output() {
        let devices=outputs(&["A","B"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut j,&[obs(CHAT,9,10,ep("A"))],ep("B"),&devices);
        j.end();
        let f=[obs(CHAT,9,10,ep("B"))];
        let only_b=outputs(&["B"]);
        let i=j.next_intent(&f,&only_b).unwrap();
        assert_eq!(i.target,Route::SystemDefault);
        assert_eq!(j.acknowledge(&i,&f),Outcome::NotChanged);
        assert_eq!(j.status(CHAT),Some(AppStatus::RestoreFailed));
        assert!(j.next_intent(&f,&only_b).is_none());
        j.retry_failed(CHAT);
        committed(&mut j,&f,Route::SystemDefault,&only_b);
    }

    #[test]
    fn plan_change_preserves_original_baseline_and_restores_removed_app() {
        let devices=outputs(&["A","B","C"]);
        let mut j=Journal::default();
        j.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut j,&[obs(CHAT,9,10,ep("A"))],ep("B"),&devices);
        j.set_plan(plan(&[(CHAT,ep("C"))]));
        committed(&mut j,&[obs(CHAT,9,10,ep("B"))],ep("C"),&devices);
        j.set_plan(plan(&[(GAME,ep("B"))]));
        let c=committed(&mut j,&[obs(CHAT,9,10,ep("C"))],ep("A"),&devices);
        assert_eq!(c.kind,IntentKind::Restore);
        assert_eq!(j.status(GAME),Some(AppStatus::PendingObservation));
    }

    #[test]
    fn permanent_plan_removal_does_not_restore_and_temp_manual_change_propagates() {
        let devices=outputs(&["A","B","C"]);
        let mut perm=Journal::default();
        perm.set_permanent_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut perm,&[obs(CHAT,9,10,ep("A"))],ep("B"),&devices);
        assert!(perm.report_keys().contains(CHAT));
        assert_eq!(perm.requested_route(CHAT),Some(&ep("B")));
        perm.set_permanent_plan(plan(&[(GAME,ep("C"))]));
        assert!(perm.next_intent(&[obs(CHAT,9,10,ep("B"))],&devices).is_none());
        assert_eq!(perm.status(CHAT),None);
        let mut temp=Journal::default();
        temp.set_plan(plan(&[(CHAT,ep("C"))]));
        committed(&mut temp,&[obs(CHAT,9,10,ep("B"))],ep("C"),&devices);
        temp.end();
        assert!(temp.blocks_app(CHAT));
        assert!(temp.next_intent(&[obs(CHAT,9,10,ep("A"))],&devices).is_none());
        assert!(temp.take_relinquished().contains(CHAT));
        assert!(!temp.blocks_app(CHAT));
    }

    #[test]
    fn confirmed_fallback_restore_rebases_only_matching_paused_permanent_plan() {
        let both=outputs(&["A","B"]); let only_b=outputs(&["B"]);
        let mut perm=Journal::default(); let mut temp=Journal::default();
        perm.set_permanent_plan(plan(&[(CHAT,ep("A"))]));
        assert!(perm.next_intent(&[obs(CHAT,9,10,ep("A"))],&both).is_none());
        temp.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut temp,&[obs(CHAT,9,10,ep("A"))],ep("B"),&both);
        temp.end();
        committed(&mut temp,&[obs(CHAT,9,10,ep("B"))],Route::SystemDefault,&only_b);
        let restores=temp.take_confirmed_restores(); assert_eq!(restores.len(),1);
        assert!(!temp.blocks_app(CHAT));
        for r in &restores {perm.accept_temporary_restore(r);}
        let current=[obs(CHAT,9,10,Route::SystemDefault)];
        assert!(perm.next_intent(&current,&only_b).is_none());
        assert_eq!(perm.status(CHAT),Some(AppStatus::Observed));
        committed(&mut perm,&current,ep("A"),&both);
        let mut different=Journal::default();
        different.set_permanent_plan(plan(&[(CHAT,ep("X"))]));
        assert!(different.next_intent(&[obs(CHAT,9,10,ep("X"))],&outputs(&["X"])).is_none());
        for r in &restores {different.accept_temporary_restore(r);}
        assert!(different.next_intent(&current,&both).is_none());
        assert_eq!(different.status(CHAT),Some(AppStatus::Suppressed));
    }

    #[test]
    fn confirmed_no_write_restore_can_handoff_own_fallback_but_not_failed_write() {
        let a=outputs(&["A"]); let b=outputs(&["B"]); let mut perm=Journal::default();
        let mut temp=Journal::default();
        perm.set_permanent_plan(plan(&[(CHAT,ep("A"))]));
        assert!(perm.next_intent(&[obs(CHAT,9,10,ep("A"))],&a).is_none());
        temp.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut temp,&[obs(CHAT,9,10,ep("A"))],Route::SystemDefault,&a);
        temp.end();
        let current=[obs(CHAT,9,10,Route::SystemDefault)];
        assert!(temp.next_intent(&current,&b).is_none()); // own fallback already in place
        let restores=temp.take_confirmed_restores(); assert_eq!(restores.len(),1);
        for r in &restores {perm.accept_temporary_restore(r);}
        committed(&mut perm,&current,ep("A"),&a);
        let both=outputs(&["A","B"]);
        temp.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut temp,&[obs(CHAT,9,10,ep("A"))],ep("B"),&both);
        temp.end();
        let unchanged=[obs(CHAT,9,10,ep("B"))];
        let intent=temp.next_intent(&unchanged,&both).unwrap();
        assert_eq!(temp.acknowledge(&intent,&unchanged),Outcome::NotChanged);
        assert!(temp.take_confirmed_restores().is_empty());
    }

    #[test]
    fn confirmed_restore_handoff_never_unsuppresses_manual_permanent_choice() {
        let both=outputs(&["A","B"]); let mut perm=Journal::default(); let mut temp=Journal::default();
        perm.set_permanent_plan(plan(&[(CHAT,ep("A"))]));
        assert!(perm.next_intent(&[obs(CHAT,9,10,ep("A"))],&both).is_none());
        perm.manual_override(CHAT);
        temp.set_plan(plan(&[(CHAT,ep("B"))]));
        committed(&mut temp,&[obs(CHAT,9,10,ep("A"))],ep("B"),&both);
        temp.end();
        committed(&mut temp,&[obs(CHAT,9,10,ep("B"))],ep("A"),&both);
        for r in &temp.take_confirmed_restores() {perm.accept_temporary_restore(r);}
        assert_eq!(perm.status(CHAT),Some(AppStatus::Suppressed));
    }

    #[test]
    fn malformed_or_duplicated_profile_entries_are_rejected() {
        assert!(ProfilePlan::new([(CHAT.into(),ep("A")),(CHAT.into(),ep("B"))]).is_err());
        assert!(ProfilePlan::new([("__system_sounds__".into(),ep("A"))]).is_err());
        assert!(ProfilePlan::new([(CHAT.into(),ep(""))]).is_err());
        assert!(ProcessIdentity::new(CHAT,0,1).is_none());
        assert!(ProcessIdentity::new(CHAT,9,0).is_none());
    }
}
