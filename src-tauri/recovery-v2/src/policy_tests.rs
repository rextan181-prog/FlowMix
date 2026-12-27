use crate::migration::*;
use crate::policy::*;
use crate::schema::*;
use crate::store::fake::{FakeIo, WriteFailure};
use crate::store::*;
use crate::tests::{scope, value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug)]
enum Fault {
    Before,
    After,
    Quantized,
    UnknownAfter,
    ExternalAfter,
    TopologyAfter,
}
#[derive(Default)]
struct FakeNative {
    observed: BTreeMap<Scope, Observation>,
    unknown: BTreeSet<Scope>,
    wrong_scope: Option<Scope>,
    writes: Vec<(Scope, NativeValue)>,
    fault: Option<Fault>,
}
impl FakeNative {
    fn add(&mut self, scope: &Scope, v: NativeValue, app: &str) {
        self.observed.insert(
            scope.clone(),
            Observation {
                scope: scope.clone(),
                value: v,
                run: "run-a".into(),
                external_generation: 0,
                topology_generation: 1,
                app_key: app.into(),
            },
        );
    }
    fn new_run(&mut self, run: &str) {
        for o in self.observed.values_mut() {
            o.run = run.into();
        }
    }
    fn external(&mut self, scope: &Scope, v: NativeValue) {
        let o = self.observed.get_mut(scope).unwrap();
        o.external_generation += 1;
        o.value = v;
    }
    fn actual(&self, scope: &Scope) -> NativeValue {
        self.observed[scope].value
    }
}
impl NativeIo for FakeNative {
    fn observe(&mut self, scope: &Scope) -> Result<Option<Observation>, NativeFault> {
        if self.unknown.contains(scope) {
            return Ok(None);
        }
        if let Some(wrong) = &self.wrong_scope {
            return Ok(self.observed.get(wrong).cloned());
        }
        Ok(self.observed.get(scope).cloned())
    }
    fn write_verified(
        &mut self,
        expected: &Observation,
        intended: NativeValue,
        _stamp: &Stamp,
    ) -> Result<(), NativeFault> {
        if self.observe(&expected.scope)? != Some(expected.clone()) {
            return Err(NativeFault("preflight changed"));
        }
        self.writes.push((expected.scope.clone(), intended));
        let fault = self.fault.take();
        if matches!(fault, Some(Fault::Before)) {
            return Err(NativeFault("write failed before change"));
        }
        let o = self.observed.get_mut(&expected.scope).unwrap();
        o.value = intended;
        match fault {
            Some(Fault::After) => return Err(NativeFault("write failed after change")),
            Some(Fault::Quantized) => {
                if let NativeValue::VolumeBits(bits) = intended {
                    o.value = NativeValue::VolumeBits(bits + 1);
                }
            }
            Some(Fault::UnknownAfter) => {
                self.unknown.insert(expected.scope.clone());
            }
            Some(Fault::ExternalAfter) => {
                o.external_generation += 1;
                o.value = value(0.5);
            }
            Some(Fault::TopologyAfter) => {
                o.topology_generation += 1;
            }
            _ => {}
        }
        Ok(())
    }
}
type C = Coordinator<FakeIo, FakeNative>;
fn fixture() -> (C, Scope) {
    let key = scope(Field::Volume, "session-a");
    let mut native = FakeNative::default();
    native.add(&key, value(0.8), "test.exe");
    (
        Coordinator::new(JournalStore::new(FakeIo::default()), native, "run-a".into()).unwrap(),
        key,
    )
}
fn authorize(c: &mut C, key: &Scope, epoch: u64) -> PolicyToken {
    c.authorize_scope(key, epoch, false).unwrap().unwrap()
}
fn prepared(b: Begin) -> Prepared {
    let Begin::Prepared(p) = b else {
        panic!("expected prepared, got {b:?}")
    };
    *p
}
fn owned(c: &mut C, k: &Scope) -> PolicyToken {
    let t = authorize(c, k, 1);
    let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
    assert_eq!(c.finish(p), Outcome::Owned(value(0.3)));
    t
}
fn phase(c: &mut C, k: &Scope) -> Phase {
    c.snapshot().unwrap().get(k).unwrap().phase
}
fn restart(c: C) -> C {
    let (store, mut n) = c.into_parts();
    n.new_run("run-b");
    Coordinator::new(store, n, "run-b".into()).unwrap()
}

#[test]
fn actual_policy_durable_prepare_then_native_readback_and_restore() {
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
    assert!(c.native_mut().writes.is_empty());
    assert_eq!(phase(&mut c, &k), Phase::Prepared);
    assert_eq!(c.snapshot().unwrap().get(&k).unwrap().desired, value(0.8));
    assert_eq!(c.finish(p), Outcome::Owned(value(0.3)));
    let r = prepared(c.begin_restore(&t).unwrap());
    assert_eq!(phase(&mut c, &k), Phase::Restoring);
    assert_eq!(c.finish(r), Outcome::Restored(value(0.8)));
    assert_eq!(phase(&mut c, &k), Phase::Resolved);
    assert_eq!(c.native_mut().actual(&k), value(0.8));
}
#[test]
fn advancing_owned_effect_preserves_baseline_and_duplicate_ack_no_write() {
    let (mut c, k) = fixture();
    let t = owned(&mut c, &k);
    let p = prepared(c.begin_effect(&t, value(0.2)).unwrap());
    let duplicate = p.clone();
    assert_eq!(c.finish(p), Outcome::Owned(value(0.2)));
    let snap = c.snapshot().unwrap();
    let e = snap.get(&k).unwrap();
    assert_eq!(e.desired, value(0.8));
    assert_eq!(e.before, value(0.3));
    assert_eq!(e.last_owned, Some(value(0.2)));
    let n = c.native_mut().writes.len();
    assert_eq!(
        c.finish(duplicate),
        Outcome::NoWrite(Reason::StaleOperation)
    );
    assert_eq!(c.native_mut().writes.len(), n);
}
#[test]
fn fresh_epoch_after_resolved_rearms_but_old_token_cannot_restart() {
    let (mut c, k) = fixture();
    let old = owned(&mut c, &k);
    let p = prepared(c.begin_restore(&old).unwrap());
    assert_eq!(c.finish(p), Outcome::Restored(value(0.8)));
    assert!(c.authorize_scope(&k, 1, false).unwrap().is_none());
    let new = authorize(&mut c, &k, 2);
    assert_eq!(
        c.begin_effect(&old, value(0.2)).unwrap(),
        Begin::End(Outcome::NoWrite(Reason::NoLease))
    );
    let p = prepared(c.begin_effect(&new, value(0.2)).unwrap());
    assert_eq!(c.finish(p), Outcome::Owned(value(0.2)));
}
#[test]
fn unresolved_epoch_cannot_be_replaced_silently() {
    let (mut c, k) = fixture();
    let _old = owned(&mut c, &k);
    assert!(c.authorize_scope(&k, 2, true).unwrap().is_none());
}
#[test]
fn identity_unknown_wrong_scope_wrong_run_prevents_prepared() {
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    c.native_mut().unknown.insert(k.clone());
    assert_eq!(
        c.begin_effect(&t, value(0.3)).unwrap(),
        Begin::End(Outcome::Pending(Reason::UnknownObservation))
    );
    c.native_mut().unknown.clear();
    let other = scope(Field::Volume, "other");
    c.native_mut().add(&other, value(0.8), "test.exe");
    c.native_mut().wrong_scope = Some(other);
    assert_eq!(
        c.begin_effect(&t, value(0.3)).unwrap(),
        Begin::End(Outcome::Pending(Reason::UnknownObservation))
    );
    c.native_mut().wrong_scope = None;
    c.native_mut().new_run("stale");
    assert_eq!(
        c.begin_effect(&t, value(0.3)).unwrap(),
        Begin::End(Outcome::Pending(Reason::UnknownObservation))
    );
    assert!(c.native_mut().writes.is_empty());
    assert!(c.snapshot().unwrap().entries.is_empty());
}
#[test]
fn changed_or_unknown_second_preflight_never_writes() {
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
    c.native_mut().external(&k, value(0.5));
    assert_eq!(c.finish(p), Outcome::Superseded);
    assert_eq!(phase(&mut c, &k), Phase::Superseded);
    assert!(c.native_mut().writes.is_empty());
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
    c.native_mut().unknown.insert(k.clone());
    assert_eq!(c.finish(p), Outcome::Pending(Reason::UnknownObservation));
    assert_eq!(phase(&mut c, &k), Phase::Blocked);
    assert!(c.native_mut().writes.is_empty());
}
#[test]
fn native_failed_before_after_and_quantized_or_unknown_readback_never_own() {
    for (fault, reason) in [
        (Fault::Before, Reason::NativeFailure),
        (Fault::After, Reason::NativeFailure),
        (Fault::Quantized, Reason::ReadbackUnconfirmed),
        (Fault::UnknownAfter, Reason::ReadbackUnconfirmed),
    ] {
        let (mut c, k) = fixture();
        let t = authorize(&mut c, &k, 1);
        let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
        c.native_mut().fault = Some(fault);
        assert_eq!(c.finish(p), Outcome::Pending(reason));
        let snap = c.snapshot().unwrap();
        let e = snap.get(&k).unwrap();
        assert_eq!(e.phase, Phase::Blocked);
        assert_eq!(e.last_owned, None);
        assert_eq!(e.desired, value(0.8));
    }
}
#[test]
fn external_or_topology_change_after_set_prevents_owned_confirmation() {
    for fault in [Fault::ExternalAfter, Fault::TopologyAfter] {
        let (mut c, k) = fixture();
        let t = authorize(&mut c, &k, 1);
        let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
        c.native_mut().fault = Some(fault);
        assert_eq!(c.finish(p), Outcome::Superseded);
        assert_eq!(phase(&mut c, &k), Phase::Superseded);
    }
}
#[test]
fn failed_live_restore_preserves_original_baseline_and_last_owned() {
    let (mut c, k) = fixture();
    let t = owned(&mut c, &k);
    let p = prepared(c.begin_restore(&t).unwrap());
    c.native_mut().fault = Some(Fault::Before);
    assert_eq!(c.finish(p), Outcome::Pending(Reason::NativeFailure));
    let s = c.snapshot().unwrap();
    let e = s.get(&k).unwrap();
    assert_eq!(e.phase, Phase::Blocked);
    assert_eq!(e.desired, value(0.8));
    assert_eq!(e.last_owned, Some(value(0.3)));
    assert_eq!(c.native_mut().actual(&k), value(0.3));
}
#[test]
fn disk_prepare_failure_or_uncertain_replace_no_native_mutation() {
    for f in [
        WriteFailure::BeforeTemp,
        WriteFailure::AfterTemp,
        WriteFailure::AfterReplace,
    ] {
        let (mut c, k) = fixture();
        let t = authorize(&mut c, &k, 1);
        c.store_mut().io_mut().fail = Some(f);
        assert_eq!(
            c.begin_effect(&t, value(0.3)),
            Err(PolicyError::Store(StoreError::Unconfirmed))
        );
        assert!(c.native_mut().writes.is_empty());
    }
}
#[test]
fn disk_ack_after_native_write_failure_retains_prepared_and_reports_pending() {
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
    c.store_mut().io_mut().fail = Some(WriteFailure::BeforeTemp);
    assert_eq!(c.finish(p), Outcome::Pending(Reason::StorageUnconfirmed));
    assert_eq!(phase(&mut c, &k), Phase::Prepared);
    assert_eq!(c.native_mut().actual(&k), value(0.3));
}
#[test]
fn manual_override_cancels_pending_even_if_same_value_and_requires_explicit_rearm() {
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
    assert!(c.manual_override(&k));
    c.native_mut().external(&k, value(0.8));
    assert_eq!(c.finish(p), Outcome::NoWrite(Reason::NoLease));
    assert_eq!(phase(&mut c, &k), Phase::Superseded);
    assert!(c.native_mut().writes.is_empty());
    assert!(c.authorize_scope(&k, 2, false).unwrap().is_none());
    let new = c.authorize_scope(&k, 2, true).unwrap().unwrap();
    let p = prepared(c.begin_effect(&new, value(0.2)).unwrap());
    assert_eq!(c.finish(p), Outcome::Owned(value(0.2)));
}
#[test]
fn manual_disk_failure_revokes_runtime_without_overwriting_user() {
    let (mut c, k) = fixture();
    let t = owned(&mut c, &k);
    c.store_mut().io_mut().fail = Some(WriteFailure::BeforeTemp);
    assert!(!c.manual_override(&k));
    c.native_mut().external(&k, value(0.5));
    assert_eq!(
        c.begin_restore(&t).unwrap(),
        Begin::End(Outcome::NoWrite(Reason::NoLease))
    );
    assert_eq!(phase(&mut c, &k), Phase::Owned);
    assert_eq!(c.native_mut().actual(&k), value(0.5));
    let mut r = restart(c);
    assert_eq!(
        r.reconcile_read_only(&k).unwrap(),
        (Assessment::DifferentLive, true)
    );
    assert_eq!(phase(&mut r, &k), Phase::Superseded);
}
#[test]
fn external_same_value_generation_and_one_bit_change_preserve_current_native_value() {
    let (mut c, k) = fixture();
    let t = owned(&mut c, &k);
    c.native_mut().external(&k, value(0.3));
    assert_eq!(
        c.begin_restore(&t).unwrap(),
        Begin::End(Outcome::Superseded)
    );
    assert_eq!(c.native_mut().actual(&k), value(0.3));
    let (mut c, k) = fixture();
    let t = owned(&mut c, &k);
    let NativeValue::VolumeBits(b) = value(0.3) else {
        unreachable!()
    };
    c.native_mut().observed.get_mut(&k).unwrap().value = NativeValue::VolumeBits(b + 1);
    assert_eq!(
        c.begin_restore(&t).unwrap(),
        Begin::End(Outcome::Superseded)
    );
    assert_eq!(c.native_mut().actual(&k), NativeValue::VolumeBits(b + 1));
}
#[test]
fn field_partial_failure_does_not_retire_other_session_or_field() {
    let (mut c, k) = fixture();
    let t = owned(&mut c, &k);
    let mut m = k.clone();
    m.field = Field::Mute;
    c.native_mut().add(&m, NativeValue::Mute(false), "test.exe");
    let mt = authorize(&mut c, &m, 1);
    let p = prepared(c.begin_effect(&mt, NativeValue::Mute(true)).unwrap());
    assert_eq!(c.finish(p), Outcome::Owned(NativeValue::Mute(true)));
    let p = prepared(c.begin_restore(&t).unwrap());
    assert_eq!(c.finish(p), Outcome::Restored(value(0.8)));
    let p = prepared(c.begin_restore(&mt).unwrap());
    c.native_mut().fault = Some(Fault::Before);
    assert_eq!(c.finish(p), Outcome::Pending(Reason::NativeFailure));
    assert_eq!(phase(&mut c, &k), Phase::Resolved);
    assert_eq!(phase(&mut c, &m), Phase::Blocked);
}
#[test]
fn fake_solo_call_sites_preserve_mixed_original_mutes_per_exact_session() {
    let (mut c, _) = fixture();
    let a = scope(Field::Mute, "session-a");
    let b = scope(Field::Mute, "session-b");
    c.native_mut().add(&a, NativeValue::Mute(false), "test.exe");
    c.native_mut().add(&b, NativeValue::Mute(true), "test.exe");
    let ta = authorize(&mut c, &a, 1);
    let tb = authorize(&mut c, &b, 1);
    let p = prepared(c.begin_effect(&ta, NativeValue::Mute(true)).unwrap());
    assert_eq!(c.finish(p), Outcome::Owned(NativeValue::Mute(true)));
    let p = prepared(c.begin_effect(&tb, NativeValue::Mute(false)).unwrap());
    assert_eq!(c.finish(p), Outcome::Owned(NativeValue::Mute(false)));
    let p = prepared(c.begin_restore(&ta).unwrap());
    assert_eq!(c.finish(p), Outcome::Restored(NativeValue::Mute(false)));
    let p = prepared(c.begin_restore(&tb).unwrap());
    assert_eq!(c.finish(p), Outcome::Restored(NativeValue::Mute(true)));
    assert_eq!(c.native_mut().actual(&a), NativeValue::Mute(false));
    assert_eq!(c.native_mut().actual(&b), NativeValue::Mute(true));
}
#[test]
fn exact_identity_changed_pid_creation_endpoint_instance_logon_never_inherits() {
    let (mut c, k) = fixture();
    let _t = owned(&mut c, &k);
    let mut r = restart(c);
    r.native_mut().observed.remove(&k);
    for changed in [
        Scope {
            session: SessionKey {
                process_created: k.session.process_created + 1,
                ..k.session.clone()
            },
            field: k.field,
        },
        Scope {
            session: SessionKey {
                endpoint_id: "ep2".into(),
                ..k.session.clone()
            },
            field: k.field,
        },
        Scope {
            session: SessionKey {
                session_instance_id: "new".into(),
                ..k.session.clone()
            },
            field: k.field,
        },
        Scope {
            session: SessionKey {
                logon_scope: "other".into(),
                ..k.session.clone()
            },
            field: k.field,
        },
    ] {
        r.native_mut().add(&changed, value(0.3), "test.exe");
        r.native_mut().new_run("run-b");
        assert!(r.offer_review(&changed, 0, 10).unwrap().is_none());
    }
    assert_eq!(
        r.reconcile_read_only(&k).unwrap(),
        (Assessment::UnknownOrAbsent, false)
    );
    assert!(r.offer_review(&k, 0, 10).unwrap().is_none());
    assert_eq!(r.native_mut().writes.len(), 1);
}
#[test]
fn restart_matching_value_is_review_only_one_shot_exact_ticket() {
    let (mut c, k) = fixture();
    let _t = owned(&mut c, &k);
    let mut r = restart(c);
    assert!(r.authorize_scope(&k, 1, true).unwrap().is_none());
    assert_eq!(
        r.reconcile_read_only(&k).unwrap(),
        (Assessment::UserConfirmationRequired, false)
    );
    assert_eq!(r.native_mut().writes.len(), 1);
    let ticket = r.offer_review(&k, 10, 30).unwrap().unwrap();
    assert_eq!(ticket.current_value(), value(0.3));
    assert_eq!(ticket.desired_value(), value(0.8));
    let duplicate = ticket.clone();
    assert_eq!(
        r.confirm_review(ticket, 11).unwrap(),
        Outcome::Restored(value(0.8))
    );
    assert_eq!(phase(&mut r, &k), Phase::Resolved);
    assert_eq!(
        r.confirm_review(duplicate, 12).unwrap(),
        Outcome::NoWrite(Reason::ExpiredTicket)
    );
    assert_eq!(r.native_mut().writes.len(), 2);
}
#[test]
fn restart_already_desired_resolves_read_only_and_different_live_supersedes() {
    for (v, result, p) in [
        (0.8, Assessment::AlreadyDesired, Phase::Resolved),
        (0.5, Assessment::DifferentLive, Phase::Superseded),
    ] {
        let (mut c, k) = fixture();
        let _t = owned(&mut c, &k);
        c.native_mut().external(&k, value(v));
        let mut r = restart(c);
        assert_eq!(r.reconcile_read_only(&k).unwrap(), (result, true));
        assert_eq!(phase(&mut r, &k), p);
        assert_eq!(r.native_mut().writes.len(), 1);
    }
}
#[test]
fn stale_review_revision_same_value_event_and_expired_ticket_rejected() {
    for kind in 0..3 {
        let (mut c, k) = fixture();
        let _t = owned(&mut c, &k);
        let mut r = restart(c);
        let ticket = r.offer_review(&k, 100, 10).unwrap().unwrap();
        let expected = match kind {
            0 => {
                r.native_mut().external(&k, value(0.3));
                Reason::StaleOperation
            }
            1 => {
                let s = r.snapshot().unwrap();
                r.store_mut().commit(s.revision, &s).unwrap();
                Reason::StaleOperation
            }
            _ => Reason::ExpiredTicket,
        };
        assert_eq!(
            r.confirm_review(ticket, if kind == 2 { 111 } else { 101 })
                .unwrap(),
            Outcome::NoWrite(expected)
        );
        assert_eq!(r.native_mut().writes.len(), 1);
    }
}
#[test]
fn review_intent_disk_failure_prevents_write_and_native_failure_keeps_evidence() {
    let (mut c, k) = fixture();
    let _t = owned(&mut c, &k);
    let mut r = restart(c);
    let ticket = r.offer_review(&k, 0, 30).unwrap().unwrap();
    r.store_mut().io_mut().fail = Some(WriteFailure::BeforeTemp);
    assert_eq!(
        r.confirm_review(ticket, 1),
        Err(PolicyError::Store(StoreError::Unconfirmed))
    );
    assert_eq!(r.native_mut().writes.len(), 1);
    let ticket = r.offer_review(&k, 2, 30).unwrap().unwrap();
    r.native_mut().fault = Some(Fault::Before);
    assert_eq!(
        r.confirm_review(ticket, 3).unwrap(),
        Outcome::Pending(Reason::NativeFailure)
    );
    assert_eq!(phase(&mut r, &k), Phase::Blocked);
}
#[test]
fn crash_after_prepare_or_simulated_native_set_before_owned_ack_no_startup_write() {
    for wrote in [false, true] {
        let (mut c, k) = fixture();
        let t = authorize(&mut c, &k, 1);
        let _p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
        if wrote {
            c.native_mut().observed.get_mut(&k).unwrap().value = value(0.3);
        }
        let mut r = restart(c);
        assert_eq!(phase(&mut r, &k), Phase::Prepared);
        assert_eq!(
            r.reconcile_read_only(&k).unwrap(),
            if wrote {
                (Assessment::UserConfirmationRequired, false)
            } else {
                (Assessment::AlreadyDesired, true)
            }
        );
        assert!(r.native_mut().writes.is_empty());
    }
}
#[test]
fn crash_after_restore_set_before_ack_no_repeat_native_write() {
    let (mut c, k) = fixture();
    let t = owned(&mut c, &k);
    let _p = prepared(c.begin_restore(&t).unwrap());
    c.native_mut().observed.get_mut(&k).unwrap().value = value(0.8);
    let mut r = restart(c);
    assert_eq!(phase(&mut r, &k), Phase::Restoring);
    assert_eq!(
        r.reconcile_read_only(&k).unwrap(),
        (Assessment::AlreadyDesired, true)
    );
    assert_eq!(r.native_mut().writes.len(), 1);
}
#[test]
fn legacy_selected_exact_session_only_after_migration_and_native_readback() {
    let mut store = JournalStore::new(FakeIo {
        source: Some(
            br#"{"app_volumes":{"test.exe":0.8},"app_mutes":{"test.exe":false}}"#.to_vec(),
        ),
        ..Default::default()
    });
    let MigrationOutcome::Migrated(s) = store.migrate_legacy().unwrap() else {
        panic!("migration")
    };
    let row = s
        .legacy
        .iter()
        .find(|r| r.desired_ui.field() == Field::Volume)
        .unwrap()
        .clone();
    let a = scope(Field::Volume, "a");
    let b = scope(Field::Volume, "b");
    let mut n = FakeNative::default();
    n.add(&a, value(0.3), "test.exe");
    n.add(&b, value(0.2), "test.exe");
    let mut c = Coordinator::new(store, n, "run-a".into()).unwrap();
    assert!(c.native_mut().writes.is_empty());
    let ticket = c.offer_legacy_review(&row, &a, 0, 10).unwrap().unwrap();
    let desired = row.desired_ui.approved_native_value().unwrap();
    assert_eq!(ticket.desired_value(), desired);
    assert_eq!(ticket.legacy_hint(), Some(&row));
    assert_eq!(
        c.confirm_review(ticket, 1).unwrap(),
        Outcome::Restored(desired)
    );
    assert_eq!(c.native_mut().actual(&a), desired);
    assert_eq!(c.native_mut().actual(&b), value(0.2));
    assert_eq!(phase(&mut c, &a), Phase::Resolved);
    assert!(c.offer_legacy_review(&row, &a, 2, 10).unwrap().is_none());
    assert_eq!(c.snapshot().unwrap().legacy.len(), 2);
}
#[test]
fn legacy_group_filter_and_changed_live_value_prevent_review_write() {
    let mut store = JournalStore::new(FakeIo {
        source: Some(br#"{"app_mutes":{"test.exe":false}}"#.to_vec()),
        ..Default::default()
    });
    let MigrationOutcome::Migrated(s) = store.migrate_legacy().unwrap() else {
        panic!("migration")
    };
    let row = s.legacy[0].clone();
    let k = scope(Field::Mute, "a");
    let mut n = FakeNative::default();
    n.add(&k, NativeValue::Mute(true), "other.exe");
    let mut c = Coordinator::new(store, n, "run-a".into()).unwrap();
    assert!(c.offer_legacy_review(&row, &k, 0, 10).unwrap().is_none());
    c.native_mut().observed.get_mut(&k).unwrap().app_key = "test.exe".into();
    let ticket = c.offer_legacy_review(&row, &k, 0, 10).unwrap().unwrap();
    c.native_mut().external(&k, NativeValue::Mute(true));
    assert_eq!(
        c.confirm_review(ticket, 1).unwrap(),
        Outcome::NoWrite(Reason::StaleOperation)
    );
    assert!(c.native_mut().writes.is_empty());
}

#[test]
fn failed_native_and_failed_status_cannot_retry_duplicate_prepared_token() {
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    let p = prepared(c.begin_effect(&t, value(0.3)).unwrap());
    let duplicate = p.clone();
    c.native_mut().fault = Some(Fault::Before);
    c.store_mut().io_mut().fail = Some(WriteFailure::BeforeTemp);
    assert_eq!(c.finish(p), Outcome::Pending(Reason::StorageUnconfirmed));
    assert_eq!(phase(&mut c, &k), Phase::Prepared);
    let n = c.native_mut().writes.len();
    assert_eq!(c.finish(duplicate), Outcome::NoWrite(Reason::NoLease));
    assert_eq!(c.native_mut().writes.len(), n);
}
#[test]
fn already_desired_legacy_review_is_read_only_terminal_without_false_ownership() {
    let mut store = JournalStore::new(FakeIo {
        source: Some(br#"{"app_mutes":{"test.exe":false}}"#.to_vec()),
        ..Default::default()
    });
    let MigrationOutcome::Migrated(s) = store.migrate_legacy().unwrap() else {
        panic!("migration")
    };
    let row = s.legacy[0].clone();
    let k = scope(Field::Mute, "a");
    let mut n = FakeNative::default();
    n.add(&k, NativeValue::Mute(false), "test.exe");
    let mut c = Coordinator::new(store, n, "run-a".into()).unwrap();
    let ticket = c.offer_legacy_review(&row, &k, 0, 10).unwrap().unwrap();
    assert_eq!(
        c.confirm_review(ticket, 1).unwrap(),
        Outcome::AlreadyDesired
    );
    assert!(c.native_mut().writes.is_empty());
    let s = c.snapshot().unwrap();
    let e = s.get(&k).unwrap();
    assert_eq!(e.phase, Phase::Resolved);
    assert_eq!(e.last_owned, None);
}
#[test]
fn resolved_user_legacy_restore_does_not_invent_last_owned() {
    let mut store = JournalStore::new(FakeIo {
        source: Some(br#"{"app_mutes":{"test.exe":false}}"#.to_vec()),
        ..Default::default()
    });
    let MigrationOutcome::Migrated(s) = store.migrate_legacy().unwrap() else {
        panic!("migration")
    };
    let row = s.legacy[0].clone();
    let k = scope(Field::Mute, "a");
    let mut n = FakeNative::default();
    n.add(&k, NativeValue::Mute(true), "test.exe");
    let mut c = Coordinator::new(store, n, "run-a".into()).unwrap();
    let ticket = c.offer_legacy_review(&row, &k, 0, 10).unwrap().unwrap();
    assert_eq!(
        c.confirm_review(ticket, 1).unwrap(),
        Outcome::Restored(NativeValue::Mute(false))
    );
    assert_eq!(c.snapshot().unwrap().get(&k).unwrap().last_owned, None);
}

#[test]
fn overflowing_cancellation_scope_budget_blocks_automatic_actions_not_manual() {
    let (mut c, k) = fixture();
    let t = authorize(&mut c, &k, 1);
    for i in 0..=MAX_ENTRIES {
        let s = scope(Field::Mute, &format!("other-{i}"));
        assert!(c.manual_override(&s));
    }
    assert_eq!(
        c.begin_effect(&t, value(0.3)).unwrap(),
        Begin::End(Outcome::NoWrite(Reason::NoLease))
    );
    assert_eq!(
        c.authorize_scope(&scope(Field::Volume, "fresh"), 1, true),
        Err(PolicyError::ResourceLimit)
    );
    assert!(c.manual_override(&k));
    assert!(c.native_mut().writes.is_empty());
}
