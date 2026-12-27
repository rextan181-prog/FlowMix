//! Default output hotplug debounce and bounded session-manager retry policy.
//! No Windows calls: callers supply freshly observed IDs and perform a returned switch.
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

const RECONNECT_DEBOUNCE: Duration = Duration::from_millis(1500);
const MAX_OVERDUE: Duration = Duration::from_secs(3);
const MANAGER_RETRY_INTERVAL: Duration = Duration::from_millis(400);

#[derive(Default)]
pub(super) struct OutputRestore {
    preferred: Option<String>,
    previous: HashSet<String>,
    pending: Option<Pending>,
    fallback_while_absent: Option<String>,
    roles: [RoleEvidence; 3],
}

/// Proof is scoped to one continuous preferred-output absence. No evidence is
/// gained from a role that happened to have the fallback value after unplug.
#[derive(Default)]
enum RoleEvidence {
    #[default]
    Unowned,
    FollowingPreferred,
    FollowingFallback(String),
}

struct Pending {
    due: Instant,
    fallback: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RestoreAction {
    None,
    WaitUntil(Instant),
    SwitchTo(String),
}

impl OutputRestore {
    /// An explicit FlowMix choice is accepted only after the setter succeeds.
    /// It supersedes any queued automatic replug action, even for the same ID.
    pub(super) fn selected(&mut self, id: &str) {
        self.preferred = Some(id.to_owned());
        self.pending = None;
        self.fallback_while_absent = None;
        self.roles = Default::default();
    }

    /// Observe the three Windows role defaults, using the existing Console
    /// topology/debounce policy. Each other role must independently have
    /// followed the preferred device before it disappeared, and then retain
    /// its own observed fallback. Unknown or changed values revoke that proof.
    pub(super) fn observe_roles(
        &mut self,
        now: Instant,
        roles: &[Option<String>; 3],
        ids: HashSet<String>,
        enabled: bool,
    ) -> RestoreAction {
        let active = roles[0].as_deref().filter(|id| ids.contains(*id));
        let action = self.observe(now, active, ids.clone(), enabled);
        let Some(pref) = self.preferred.as_deref() else {
            self.roles = Default::default();
            return action;
        };
        if !enabled || active.is_none() {
            self.roles = Default::default();
            return action;
        }
        if active == Some(pref) {
            // A connected preferred device provides a fresh baseline, including
            // independent communications/multimedia assignments that differ.
            self.roles = std::array::from_fn(|i| {
                if roles[i].as_deref() == Some(pref) {
                    RoleEvidence::FollowingPreferred
                } else {
                    RoleEvidence::Unowned
                }
            });
        } else {
            let absent = !ids.contains(pref);
            for (evidence, current) in self.roles.iter_mut().zip(roles) {
                let known = current.as_deref().filter(|id| ids.contains(*id));
                *evidence = match (&*evidence, known) {
                    (RoleEvidence::FollowingPreferred, Some(id)) if absent => {
                        RoleEvidence::FollowingFallback(id.to_owned())
                    }
                    (RoleEvidence::FollowingFallback(fallback), Some(id)) if fallback == id => {
                        RoleEvidence::FollowingFallback(fallback.clone())
                    }
                    // A distinct setting, unknown query, or already-restored
                    // role must never be automatically written on this lease.
                    _ => RoleEvidence::Unowned,
                };
            }
        }
        action
    }

    /// Expected current values for roles eligible for the automatic operation.
    /// A lost Console proof cancels the entire switch, even when other roles
    /// still happen to match a fallback. The adapter verifies these again.
    pub(super) fn restore_expected_roles(&self) -> [Option<String>; 3] {
        if !matches!(&self.roles[0], RoleEvidence::FollowingFallback(_)) {
            return Default::default();
        }
        std::array::from_fn(|i| match &self.roles[i] {
            RoleEvidence::FollowingFallback(id) => Some(id.clone()),
            _ => None,
        })
    }

    /// Confirm topology changes against a complete endpoint enumeration before
    /// treating a partial display scan as a disconnect/reconnect. Stable lists
    /// need no second enumeration while faders are used.
    pub(super) fn needs_complete_topology(&self, ids: &HashSet<String>) -> bool {
        self.pending.is_some() || self.previous != *ids
    }

    pub(super) fn observe(
        &mut self,
        now: Instant,
        active: Option<&str>,
        ids: HashSet<String>,
        enabled: bool,
    ) -> RestoreAction {
        // Missing/contradictory observation is not permission to move the default.
        // Stop an outstanding write rather than guess through a sleep/COM gap.
        let Some(active) = active.filter(|id| ids.contains(*id)) else {
            self.pending = None;
            return RestoreAction::None;
        };
        let mut action = RestoreAction::None;
        if let Some(pref) = self.preferred.clone() {
            let present = ids.contains(&pref);
            let was_present = self.previous.contains(&pref);
            if !present {
                self.pending = None;
                if self
                    .fallback_while_absent
                    .as_ref()
                    .is_some_and(|fallback| fallback != active && ids.contains(fallback))
                {
                    // A previously established fallback is still available, but
                    // Windows selected another endpoint while preferred was absent.
                    self.selected(active);
                } else {
                    self.fallback_while_absent = Some(active.to_owned());
                }
            } else if active == pref {
                self.pending = None;
                self.fallback_while_absent = None;
            } else if let Some(pending) = self.pending.take() {
                if !enabled
                    || pending.fallback != active
                    || now.saturating_duration_since(pending.due) > MAX_OVERDUE
                {
                    // A different default appeared after replug, or the worker
                    // lost observation continuity. User/OS now owns the choice.
                    self.selected(active);
                } else if now >= pending.due {
                    action = RestoreAction::SwitchTo(pref);
                } else {
                    action = RestoreAction::WaitUntil(pending.due);
                    self.pending = Some(pending);
                }
            } else if enabled && !was_present && !self.previous.is_empty() {
                let changed = self
                    .fallback_while_absent
                    .take()
                    .is_some_and(|fallback| fallback != active && ids.contains(&fallback));
                if changed {
                    self.selected(active);
                } else {
                    let due = now + RECONNECT_DEBOUNCE;
                    self.pending = Some(Pending {
                        due,
                        fallback: active.to_owned(),
                    });
                    action = RestoreAction::WaitUntil(due);
                }
            } else {
                // The preferred device stayed connected but Windows default moved.
                self.selected(active);
            }
        } else {
            self.selected(active);
        }
        self.previous = ids;
        action
    }
}

#[derive(Default)]
pub(super) struct ManagerRetry {
    last_attempt: Option<Instant>,
}
impl ManagerRetry {
    pub(super) fn attempted(&mut self, now: Instant) {
        self.last_attempt = Some(now);
    }
    /// Even a non-default endpoint can fail its first manager activation. Retry
    /// incomplete coverage on the ordinary topology pass without an event storm.
    pub(super) fn should_retry<'a>(
        &self,
        now: Instant,
        active: impl IntoIterator<Item = &'a str>,
        managers: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        let active: HashSet<_> = active.into_iter().collect();
        let managers: HashSet<_> = managers.into_iter().collect();
        active != managers
            && self
                .last_attempt
                .is_none_or(|last| now.saturating_duration_since(last) >= MANAGER_RETRY_INTERVAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ids(s: &[&str]) -> HashSet<String> {
        s.iter().map(|s| s.to_string()).collect()
    }
    fn prime(t: Instant) -> OutputRestore {
        let mut state = OutputRestore::default();
        assert_eq!(
            state.observe(t, Some("A"), ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        assert_eq!(
            state.observe(
                t + Duration::from_secs(1),
                Some("B"),
                ids(&["B", "C"]),
                true
            ),
            RestoreAction::None
        );
        state
    }
    #[test]
    fn unchanged_fallback_reconnects_after_debounce_but_windows_manual_choice_wins() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime(t);
        assert_eq!(
            state.observe(reconnect, Some("B"), ids(&["A", "B", "C"]), true),
            RestoreAction::WaitUntil(due)
        );
        assert_eq!(
            state.observe(due, Some("B"), ids(&["A", "B", "C"]), true),
            RestoreAction::SwitchTo("A".into())
        );
        let mut state = prime(t);
        assert_eq!(
            state.observe(reconnect, Some("B"), ids(&["A", "B", "C"]), true),
            RestoreAction::WaitUntil(due)
        );
        assert_eq!(
            state.observe(
                reconnect + Duration::from_millis(400),
                Some("C"),
                ids(&["A", "B", "C"]),
                true
            ),
            RestoreAction::None
        );
        assert_eq!(
            state.observe(due, Some("C"), ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        assert_eq!(state.preferred.as_deref(), Some("C"));
    }
    #[test]
    fn established_fallback_can_be_manually_changed_before_reconnect() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime(t);
        assert_eq!(
            state.observe(
                t + Duration::from_millis(1300),
                Some("C"),
                ids(&["B", "C"]),
                true
            ),
            RestoreAction::None
        );
        assert_eq!(state.preferred.as_deref(), Some("C"));
        assert_eq!(
            state.observe(reconnect, Some("C"), ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        let mut state = prime(t);
        assert_eq!(
            state.observe(reconnect, Some("C"), ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        assert_eq!(
            state.observe(due, Some("C"), ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        // If B vanished too, C can be the OS-forced new fallback, not an explicit new preference.
        let mut state = prime(t);
        assert_eq!(
            state.observe(
                t + Duration::from_millis(1300),
                Some("C"),
                ids(&["C"]),
                true
            ),
            RestoreAction::None
        );
        assert_eq!(
            state.observe(reconnect, Some("C"), ids(&["A", "C"]), true),
            RestoreAction::WaitUntil(due)
        );
    }

    #[test]
    fn explicit_selection_already_restored_and_disable_cancel_pending() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime(t);
        state.observe(reconnect, Some("B"), ids(&["A", "B", "C"]), true);
        state.selected("C");
        assert_eq!(
            state.observe(due, Some("C"), ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        let mut state = prime(t);
        state.observe(reconnect, Some("B"), ids(&["A", "B", "C"]), true);
        assert_eq!(
            state.observe(due, Some("A"), ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        let mut state = prime(t);
        state.observe(reconnect, Some("B"), ids(&["A", "B", "C"]), true);
        assert_eq!(
            state.observe(due, Some("B"), ids(&["A", "B", "C"]), false),
            RestoreAction::None
        );
        assert_eq!(state.preferred.as_deref(), Some("B"));
    }
    #[test]
    fn unknown_observation_or_sleep_gap_cannot_force_a_switch() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime(t);
        state.observe(reconnect, Some("B"), ids(&["A", "B", "C"]), true);
        assert_eq!(
            state.observe(due, None, ids(&["A", "B", "C"]), true),
            RestoreAction::None
        );
        assert_eq!(
            state.observe(
                due + Duration::from_millis(100),
                Some("B"),
                ids(&["A", "B", "C"]),
                true
            ),
            RestoreAction::None
        );
        let mut state = prime(t);
        state.observe(reconnect, Some("B"), ids(&["A", "B", "C"]), true);
        assert_eq!(
            state.observe(
                due + Duration::from_secs(20),
                Some("B"),
                ids(&["A", "B", "C"]),
                true
            ),
            RestoreAction::None
        );
        assert_eq!(state.preferred.as_deref(), Some("B"));
    }
    fn roles(values: [Option<&str>; 3]) -> [Option<String>; 3] {
        values.map(|id| id.map(str::to_owned))
    }

    fn prime_roles(t: Instant, previous: [Option<&str>; 3]) -> OutputRestore {
        let mut state = OutputRestore::default();
        assert_eq!(
            state.observe_roles(t, &roles(previous), ids(&["A", "B", "C"]), true),
            RestoreAction::None,
        );
        state
    }

    #[test]
    fn auto_restore_never_takes_an_independent_communications_role() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime_roles(t, [Some("A"), Some("A"), Some("C")]);
        let fallback = roles([Some("B"), Some("B"), Some("C")]);
        state.observe_roles(t + Duration::from_secs(1), &fallback, ids(&["B", "C"]), true);
        assert_eq!(
            state.observe_roles(reconnect, &fallback, ids(&["A", "B", "C"]), true),
            RestoreAction::WaitUntil(due)
        );
        assert_eq!(
            state.observe_roles(due, &fallback, ids(&["A", "B", "C"]), true),
            RestoreAction::SwitchTo("A".into())
        );
        assert_eq!(state.restore_expected_roles(), roles([Some("B"), Some("B"), None]));
    }

    #[test]
    fn changed_or_unknown_role_during_absence_and_debounce_is_not_reacquired() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime_roles(t, [Some("A"), Some("A"), Some("A")]);
        let fallback = roles([Some("B"), Some("B"), Some("B")]);
        state.observe_roles(t + Duration::from_secs(1), &fallback, ids(&["B", "C"]), true);
        let unknown_multimedia = roles([Some("B"), None, Some("B")]);
        state.observe_roles(reconnect, &unknown_multimedia, ids(&["A", "B", "C"]), true);
        let manual_call = roles([Some("B"), Some("B"), Some("C")]);
        assert_eq!(
            state.observe_roles(due, &manual_call, ids(&["A", "B", "C"]), true),
            RestoreAction::SwitchTo("A".into())
        );
        assert_eq!(state.restore_expected_roles(), roles([Some("B"), None, None]));
    }

    #[test]
    fn unchanged_independent_role_fallbacks_all_restore_if_all_followed_preferred() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime_roles(t, [Some("A"), Some("A"), Some("A")]);
        let fallback = roles([Some("B"), Some("B"), Some("C")]);
        state.observe_roles(t + Duration::from_secs(1), &fallback, ids(&["B", "C"]), true);
        state.observe_roles(reconnect, &fallback, ids(&["A", "B", "C"]), true);
        assert_eq!(
            state.observe_roles(due, &fallback, ids(&["A", "B", "C"]), true),
            RestoreAction::SwitchTo("A".into())
        );
        assert_eq!(state.restore_expected_roles(), fallback);
    }

    #[test]
    fn unknown_console_during_absence_revokes_all_role_proof() {
        let t = Instant::now();
        let reconnect = t + Duration::from_secs(2);
        let due = reconnect + RECONNECT_DEBOUNCE;
        let mut state = prime_roles(t, [Some("A"), Some("A"), Some("A")]);
        let fallback = roles([Some("B"), Some("B"), Some("B")]);
        state.observe_roles(t + Duration::from_secs(1), &fallback, ids(&["B", "C"]), true);
        state.observe_roles(t + Duration::from_millis(1200), &roles([None, Some("B"), Some("B")]), ids(&["B", "C"]), true);
        state.observe_roles(reconnect, &fallback, ids(&["A", "B", "C"]), true);
        state.observe_roles(due, &fallback, ids(&["A", "B", "C"]), true);
        assert_eq!(state.restore_expected_roles(), roles([None, None, None]));
    }

    #[test]
    fn non_default_endpoint_manager_retry_is_bounded_and_stops_after_convergence() {
        let t = Instant::now();
        let mut retry = ManagerRetry::default();
        retry.attempted(t);
        assert!(!retry.should_retry(t + Duration::from_millis(50), ["A", "B"], ["A"]));
        assert!(retry.should_retry(t + MANAGER_RETRY_INTERVAL, ["A", "B"], ["A"]));
        retry.attempted(t + MANAGER_RETRY_INTERVAL);
        assert!(!retry.should_retry(t + MANAGER_RETRY_INTERVAL * 3, ["A", "B"], ["A", "B"]));
        assert!(!retry.should_retry(t + MANAGER_RETRY_INTERVAL * 3, [], []));
    }
}
