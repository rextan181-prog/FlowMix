//! Evidence gate consumed by a future Windows COM adapter. Not a native sensor:
//! the adapter must furnish real held-session/process reads. This module prevents
//! a display-only synthetic instance or partial scan from becoming ownership.
use crate::schema::{Field, NativeValue, Scope, SessionKey};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceEvidence {
    NativeExact(String),
    SyntheticDisplay(String),
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerEvidence {
    Single,
    Shared,
    Unknown,
    System,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Active,
    Inactive,
    Expired,
    Unknown,
}

/// Adapter-captured sample on one held live process & native session object.
/// Nonces bind before/after observations to those exact held handles; they are
/// in-memory only, not persisted identifiers or proof by themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceSample {
    pub logon_scope: String,
    pub endpoint_id: String,
    pub instance: InstanceEvidence,
    pub owner: OwnerEvidence,
    pub session_pid: u32,
    pub process_pid: u32,
    pub process_created: u64,
    pub image_identity: String,
    pub process_alive: bool,
    pub process_handle_nonce: u64,
    pub session_handle_nonce: u64,
    pub state: SessionState,
    pub complete_raw_scope: bool,
    pub exact_matches: u32,
    pub observer_run: String,
    pub observer_active: bool,
    pub observer_generation: u64,
    pub topology_generation: u64,
    pub app_key: String,
}
impl EvidenceSample {
    fn key(&self) -> Option<SessionKey> {
        let InstanceEvidence::NativeExact(instance) = &self.instance else {
            return None;
        };
        if self.owner != OwnerEvidence::Single
            || self.session_pid != self.process_pid
            || !self.process_alive
            || self.process_handle_nonce == 0
            || self.session_handle_nonce == 0
            || !matches!(self.state, SessionState::Active | SessionState::Inactive)
            || !self.complete_raw_scope
            || self.exact_matches != 1
            || !self.observer_active
            || self.observer_run.is_empty()
            || self.observer_run.len() > 256
            || self.observer_run.contains('\0')
            || self.topology_generation == 0
        {
            return None;
        }
        let key = SessionKey {
            logon_scope: self.logon_scope.clone(),
            endpoint_id: self.endpoint_id.clone(),
            session_instance_id: instance.clone(),
            pid: self.process_pid,
            process_created: self.process_created,
            image_identity: self.image_identity.clone(),
        };
        key.valid().then_some(key)
    }
}

/// Exactly scoped, verified current read. Outside the foundation this value
/// is created via `from_evidence`; never from a UI display identifier alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub(crate) scope: Scope,
    pub(crate) value: NativeValue,
    pub(crate) run: String,
    pub(crate) external_generation: u64,
    pub(crate) topology_generation: u64,
    pub(crate) app_key: String,
}
impl Observation {
    pub fn from_evidence(
        before: &EvidenceSample,
        after: &EvidenceSample,
        field: Field,
        value: NativeValue,
    ) -> Option<Self> {
        let key = before.key()?;
        if after.key()? != key
            || before.process_handle_nonce != after.process_handle_nonce
            || before.session_handle_nonce != after.session_handle_nonce
            || before.observer_run != after.observer_run
            || before.observer_generation != after.observer_generation
            || before.topology_generation != after.topology_generation
            || before.app_key != after.app_key
            || !value.valid()
            || value.field() != field
        {
            return None;
        }
        // State may move Active<->Inactive without changing native identity;
        // expired or unknown state was rejected by key() above.
        Some(Self {
            scope: Scope {
                session: key,
                field,
            },
            value,
            run: after.observer_run.clone(),
            external_generation: after.observer_generation,
            topology_generation: after.topology_generation,
            app_key: after.app_key.clone(),
        })
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn value(&self) -> NativeValue {
        self.value
    }
    pub fn run(&self) -> &str {
        &self.run
    }
    pub fn external_generation(&self) -> u64 {
        self.external_generation
    }
    pub fn topology_generation(&self) -> u64 {
        self.topology_generation
    }
    pub fn app_key(&self) -> &str {
        &self.app_key
    }
    pub(crate) fn current_for(&self, scope: &Scope, run: &str) -> bool {
        &self.scope == scope
            && scope.valid()
            && self.run == run
            && self.value.valid()
            && self.value.field() == scope.field
            && self.topology_generation != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> EvidenceSample {
        EvidenceSample {
            logon_scope: "user-logon".into(),
            endpoint_id: "ep".into(),
            instance: InstanceEvidence::NativeExact("native-instance".into()),
            owner: OwnerEvidence::Single,
            session_pid: 7,
            process_pid: 7,
            process_created: 123,
            image_identity: "C:/test.exe".into(),
            process_alive: true,
            process_handle_nonce: 11,
            session_handle_nonce: 22,
            state: SessionState::Active,
            complete_raw_scope: true,
            exact_matches: 1,
            observer_run: "run".into(),
            observer_active: true,
            observer_generation: 1,
            topology_generation: 2,
            app_key: "test.exe".into(),
        }
    }
    #[test]
    fn exact_verified_evidence_survives_active_inactive_transition() {
        let a = sample();
        let mut b = a.clone();
        b.state = SessionState::Inactive;
        let o = Observation::from_evidence(&a, &b, Field::Mute, NativeValue::Mute(true)).unwrap();
        assert_eq!(o.scope().session.session_instance_id, "native-instance");
        assert_eq!(o.external_generation(), 1);
    }
    #[test]
    fn display_synthetic_or_missing_instance_never_produces_observation() {
        for bad in [
            InstanceEvidence::SyntheticDisplay("ep:pid:7:idx:2".into()),
            InstanceEvidence::Unavailable,
        ] {
            let mut a = sample();
            a.instance = bad;
            assert!(
                Observation::from_evidence(&a, &a, Field::Mute, NativeValue::Mute(true)).is_none()
            );
        }
    }
    #[test]
    fn wrong_owner_dead_process_unknown_or_expired_session_refused() {
        let mut a = sample();
        for owner in [
            OwnerEvidence::Shared,
            OwnerEvidence::System,
            OwnerEvidence::Unknown,
        ] {
            a.owner = owner;
            assert!(
                Observation::from_evidence(&a, &a, Field::Mute, NativeValue::Mute(false)).is_none()
            );
        }
        a = sample();
        a.process_alive = false;
        assert!(
            Observation::from_evidence(&a, &a, Field::Mute, NativeValue::Mute(false)).is_none()
        );
        a = sample();
        a.session_pid += 1;
        assert!(
            Observation::from_evidence(&a, &a, Field::Mute, NativeValue::Mute(false)).is_none()
        );
        for state in [SessionState::Expired, SessionState::Unknown] {
            a = sample();
            a.state = state;
            assert!(
                Observation::from_evidence(&a, &a, Field::Mute, NativeValue::Mute(false)).is_none()
            );
        }
    }
    #[test]
    fn incomplete_or_duplicate_raw_scope_never_promoted_by_display_dedupe() {
        let mut a = sample();
        a.complete_raw_scope = false;
        assert!(
            Observation::from_evidence(&a, &a, Field::Mute, NativeValue::Mute(false)).is_none()
        );
        a = sample();
        a.exact_matches = 2;
        assert!(
            Observation::from_evidence(&a, &a, Field::Mute, NativeValue::Mute(false)).is_none()
        );
    }
    #[test]
    fn process_session_endpoint_identity_and_handle_nonce_must_match_before_after() {
        let a = sample();
        for mut b in [
            EvidenceSample {
                process_created: 124,
                ..a.clone()
            },
            EvidenceSample {
                endpoint_id: "ep2".into(),
                ..a.clone()
            },
            EvidenceSample {
                instance: InstanceEvidence::NativeExact("other".into()),
                ..a.clone()
            },
            EvidenceSample {
                process_handle_nonce: 99,
                ..a.clone()
            },
            EvidenceSample {
                session_handle_nonce: 99,
                ..a.clone()
            },
        ] {
            assert!(
                Observation::from_evidence(&a, &b, Field::Mute, NativeValue::Mute(false)).is_none()
            );
            b.logon_scope = "other".into();
            assert!(
                Observation::from_evidence(&a, &b, Field::Mute, NativeValue::Mute(false)).is_none()
            );
        }
    }
    #[test]
    fn observer_generation_topology_and_unknown_raw_value_gate() {
        let a = sample();
        for b in [
            EvidenceSample {
                observer_active: false,
                ..a.clone()
            },
            EvidenceSample {
                observer_run: "other".into(),
                ..a.clone()
            },
            EvidenceSample {
                observer_generation: 2,
                ..a.clone()
            },
            EvidenceSample {
                topology_generation: 3,
                ..a.clone()
            },
        ] {
            assert!(
                Observation::from_evidence(&a, &b, Field::Mute, NativeValue::Mute(false)).is_none()
            );
        }
        assert!(
            Observation::from_evidence(&a, &a, Field::Mute, NativeValue::VolumeBits(1)).is_none()
        );
        assert!(Observation::from_evidence(
            &a,
            &a,
            Field::Volume,
            NativeValue::VolumeBits(f32::NAN.to_bits())
        )
        .is_none());
    }
}
