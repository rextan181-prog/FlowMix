use crate::migration::*;
use crate::schema::*;
use crate::store::fake::{FakeIo, WriteFailure};
use crate::store::*;

pub(crate) fn scope(field: Field, instance: &str) -> Scope {
    Scope {
        session: SessionKey {
            logon_scope: "logon".into(),
            endpoint_id: "ep".into(),
            session_instance_id: instance.into(),
            pid: 42,
            process_created: 100,
            image_identity: "C:/test.exe".into(),
        },
        field,
    }
}
pub(crate) fn value(v: f32) -> NativeValue {
    NativeValue::volume(v).unwrap()
}
pub(crate) fn entry(field: Field, instance: &str) -> Entry {
    let (a, b) = match field {
        Field::Volume => (value(0.8), value(0.3)),
        Field::Mute => (NativeValue::Mute(false), NativeValue::Mute(true)),
    };
    Entry {
        scope: scope(field, instance),
        phase: Phase::Owned,
        stamp: Stamp {
            run: "run".into(),
            operation: 1,
            external_generation: 0,
            topology_generation: 1,
            policy_generation: 1,
        },
        desired: a,
        before: a,
        intended: b,
        last_owned: Some(b),
    }
}
const LEGACY: &[u8] = br#"{"app_volumes":{"test.exe":0.8},"app_mutes":{"test.exe":false}}"#;
#[test]
fn exact_values_reject_nan_invalid_and_wrong_field() {
    assert_eq!(NativeValue::volume(-0.0), Some(NativeValue::VolumeBits(0)));
    for bad in [f32::NAN, f32::INFINITY, -0.01, 1.1] {
        assert!(NativeValue::volume(bad).is_none());
    }
    assert!(!NativeValue::VolumeBits((-0.0f32).to_bits()).valid());
    let mut e = entry(Field::Volume, "a");
    e.desired = NativeValue::Mute(false);
    assert!(!e.valid());
}
#[test]
fn exact_identity_and_separate_field_roundtrip_canonical() {
    let a = entry(Field::Volume, "a");
    let b = entry(Field::Mute, "a");
    let c = entry(Field::Volume, "b");
    let mut first = Snapshot {
        revision: 5,
        entries: vec![c.clone(), b.clone(), a.clone()],
        ..Default::default()
    };
    let bytes = encode(&first).unwrap();
    first.normalize();
    assert_eq!(decode(&bytes).unwrap(), first);
    assert_eq!(first.get(&a.scope), Some(&a));
    assert_eq!(first.get(&b.scope), Some(&b));
    assert_eq!(first.get(&c.scope), Some(&c));
    let reversed = Snapshot {
        entries: vec![a, b, c],
        ..first.clone()
    };
    assert_eq!(encode(&reversed).unwrap(), bytes);
}
#[test]
fn duplicate_scope_and_unowned_owned_phase_rejected() {
    let e = entry(Field::Volume, "a");
    let mut s = Snapshot {
        revision: 1,
        entries: vec![e.clone(), e.clone()],
        ..Default::default()
    };
    assert!(matches!(encode(&s), Err(SchemaError::Invalid(_))));
    s.entries.pop();
    s.entries[0].last_owned = None;
    assert!(encode(&s).is_err());
}
#[test]
fn canonical_envelope_rejects_duplicate_checksum_mismatch_unknown_version() {
    let s = Snapshot {
        revision: 1,
        ..Default::default()
    };
    let bytes = encode(&s).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    let future = text.replace("\"version\":2", "\"version\":3");
    assert_eq!(
        decode(future.as_bytes()),
        Err(SchemaError::UnsupportedVersion(3))
    );
    let corrupt = text.replace("\"revision\":\"1\"", "\"revision\":\"2\"");
    assert_eq!(decode(corrupt.as_bytes()), Err(SchemaError::Digest));
    let duplicate = text.replace("\"version\":2", "\"version\":2,\"version\":2");
    assert_eq!(decode(duplicate.as_bytes()), Err(SchemaError::Json));
    let mut whitespace = bytes;
    whitespace.push(b' ');
    assert_eq!(decode(&whitespace), Err(SchemaError::NonCanonical));
}
#[test]
fn legacy_unique_fields_strict_ranges_and_duplicate_keys() {
    assert_eq!(parse_legacy(LEGACY).unwrap().len(), 2);
    for bad in [
        br#"{"app_volumes":{"x":1.00000000001}}"#.as_slice(),
        br#"{"app_volumes":{"x":0.2,"x":0.3}}"#,
        br#"{"app_mutes":{"x":0}}"#,
        br#"{"future":1}"#,
        br#"{"app_volumes":{},"app_volumes":{}}"#,
        br#"{"app_volumes":{"x":NaN}}"#,
    ] {
        assert!(parse_legacy(bad).is_err(), "bad legacy accepted");
    }
    let leg = parse_legacy(LEGACY).unwrap();
    let vol = leg
        .iter()
        .find(|i| i.desired_ui.field() == Field::Volume)
        .unwrap();
    assert_eq!(
        vol.desired_ui.approved_native_value(),
        NativeValue::volume(0.8f32 * 0.8)
    );
}
#[test]
fn store_commit_alternates_and_rejects_stale_revision() {
    let mut store = JournalStore::new(FakeIo::default());
    let empty = store.load().unwrap().ready().unwrap();
    let a = store
        .commit(0, &empty.with_entry(entry(Field::Volume, "a")))
        .unwrap();
    assert_eq!(a.revision, 1);
    let b = store
        .commit(1, &a.snapshot.with_entry(entry(Field::Mute, "b")))
        .unwrap();
    assert_eq!(b.revision, 2);
    assert_eq!(store.commit(0, &empty), Err(StoreError::StaleRevision));
    let io = store.into_io();
    assert_eq!(decode(&io.slots[&Slot::A]).unwrap().revision, 1);
    assert_eq!(decode(&io.slots[&Slot::B]).unwrap().revision, 2);
}
#[test]
fn failed_replacement_no_ack_previous_slot_or_new_revision_recoverable() {
    for fault in [
        WriteFailure::BeforeTemp,
        WriteFailure::AfterTemp,
        WriteFailure::AfterReplace,
    ] {
        let mut st = JournalStore::new(FakeIo::default());
        let initial = Snapshot::default();
        let a = st.commit(0, &initial).unwrap();
        st.io_mut().fail = Some(fault);
        assert_eq!(
            st.commit(1, &a.snapshot.with_entry(entry(Field::Volume, "a"))),
            Err(StoreError::Unconfirmed)
        );
        let restarted = st.load().unwrap().ready().unwrap();
        assert_eq!(
            restarted.revision,
            if fault == WriteFailure::AfterReplace {
                2
            } else {
                1
            }
        );
        assert_eq!(
            st.into_io()
                .slots
                .get(&Slot::A)
                .map(|r| decode(r).unwrap().revision),
            Some(1)
        );
    }
}
#[test]
fn torn_latest_and_read_failure_make_old_copy_degraded_read_only() {
    let mut st = JournalStore::new(FakeIo::default());
    let a = st.commit(0, &Snapshot::default()).unwrap();
    st.io_mut().fail = Some(WriteFailure::CorruptReplace);
    assert_eq!(st.commit(1, &a.snapshot), Err(StoreError::Unconfirmed));
    let degraded = st.load().unwrap();
    assert!(matches!(degraded, Loaded::Degraded { .. }));
    assert_eq!(degraded.snapshot().revision, 1);
    assert_eq!(st.commit(1, &a.snapshot), Err(StoreError::Degraded));
    st.io_mut().read_error.insert(Slot::A);
    assert_eq!(st.load(), Err(StoreError::NoValidCopy));
}
#[test]
fn future_version_and_equal_revision_conflict_never_overwritten() {
    let mut st = JournalStore::new(FakeIo::default());
    let a = st.commit(0, &Snapshot::default()).unwrap();
    let conflicting = a.snapshot.with_entry(entry(Field::Mute, "a"));
    st.io_mut()
        .slots
        .insert(Slot::B, encode(&conflicting).unwrap());
    assert_eq!(st.load(), Err(StoreError::Conflict));
    let bytes = String::from_utf8(st.io_mut().slots[&Slot::B].clone())
        .unwrap()
        .replace("\"version\":2", "\"version\":3");
    st.io_mut().slots.insert(Slot::B, bytes.into_bytes());
    assert!(matches!(
        st.load(),
        Err(StoreError::Schema(SchemaError::UnsupportedVersion(3)))
    ));
}
#[test]
fn archive_before_commit_preserves_bytes_and_never_owns_legacy() {
    let mut st = JournalStore::new(FakeIo {
        source: Some(LEGACY.to_vec()),
        ..Default::default()
    });
    let MigrationOutcome::Migrated(s) = st.migrate_legacy().unwrap() else {
        panic!("expected migration")
    };
    assert!(s.entries.is_empty());
    assert_eq!(s.legacy.len(), 2);
    let d = s.migration_digest.as_ref().unwrap();
    assert!(st.io_mut().source.is_none());
    assert_eq!(st.io_mut().archives[d], LEGACY);
    assert_eq!(
        st.migrate_legacy().unwrap(),
        MigrationOutcome::AlreadyMigrated(s)
    );
}
#[test]
fn migration_crash_after_archive_before_commit_reuses_exact_archive() {
    let mut st = JournalStore::new(FakeIo {
        source: Some(LEGACY.to_vec()),
        fail_archive_after_move: true,
        ..Default::default()
    });
    assert_eq!(st.migrate_legacy(), Err(MigrationError::ArchiveUnconfirmed));
    assert!(st.io_mut().source.is_none());
    assert_eq!(st.io_mut().archives.len(), 1);
    assert!(matches!(
        st.migrate_legacy().unwrap(),
        MigrationOutcome::Migrated(_)
    ));
}
#[test]
fn migration_crashes_during_slot_commit_are_idempotent() {
    for f in [
        WriteFailure::BeforeTemp,
        WriteFailure::AfterTemp,
        WriteFailure::AfterReplace,
    ] {
        let mut st = JournalStore::new(FakeIo {
            source: Some(LEGACY.to_vec()),
            fail: Some(f),
            ..Default::default()
        });
        assert_eq!(
            st.migrate_legacy(),
            Err(MigrationError::Store(StoreError::Unconfirmed))
        );
        assert!(st.io_mut().source.is_none());
        assert_eq!(st.io_mut().archives.len(), 1);
        let result = st.migrate_legacy().unwrap();
        assert!(matches!(
            result,
            MigrationOutcome::Migrated(_) | MigrationOutcome::AlreadyMigrated(_)
        ));
        let snap = st.load().unwrap().ready().unwrap();
        assert_eq!(snap.legacy.len(), 2);
        assert!(snap.entries.is_empty());
    }
}
#[test]
fn invalid_legacy_archive_and_downgrade_source_conflict_preserved() {
    let raw = br#"{"app_volumes":{"x":3}}"#.to_vec();
    let mut st = JournalStore::new(FakeIo {
        source: Some(raw.clone()),
        ..Default::default()
    });
    assert!(matches!(
        st.migrate_legacy(),
        Err(MigrationError::Schema(_))
    ));
    assert_eq!(st.io_mut().source, Some(raw));
    assert!(st.io_mut().archives.is_empty());
    st.io_mut().source = Some(LEGACY.to_vec());
    st.migrate_legacy().unwrap();
    st.io_mut().source = Some(LEGACY.to_vec());
    assert_eq!(st.migrate_legacy(), Err(MigrationError::Conflict));
    assert!(st.io_mut().source.is_some());
    st.io_mut().source = None;
    let digest = st.io_mut().archives.keys().next().unwrap().clone();
    st.io_mut().archives.insert(digest, b"edited".to_vec());
    assert_eq!(st.migrate_legacy(), Err(MigrationError::ArchiveDigest));
}

#[cfg(windows)]
mod disk_fixtures {
    use super::*;
    use crate::{disk::DiskIo, schema};
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    static SEQ: AtomicU64 = AtomicU64::new(0);
    fn fixture() -> PathBuf {
        let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("disk-test-fixtures");
        fs::create_dir_all(&parent).unwrap();
        let name = format!(
            "test-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let root = parent.join(name);
        fs::create_dir(&root).unwrap();
        root
    }
    #[test]
    fn actual_same_directory_replacement_roundtrip_on_isolated_windows_fixtures() {
        let root = fixture();
        let mut st = JournalStore::new(DiskIo::open(&root).unwrap());
        let a = st
            .commit(
                0,
                &Snapshot::default().with_entry(entry(Field::Volume, "a")),
            )
            .unwrap();
        let b = st
            .commit(1, &a.snapshot.with_entry(entry(Field::Mute, "b")))
            .unwrap();
        assert_eq!(st.load().unwrap().ready().unwrap(), b.snapshot);
        assert_eq!(
            decode(&fs::read(root.join("volatile_state.v2.a.json")).unwrap())
                .unwrap()
                .revision,
            1
        );
        assert_eq!(
            decode(&fs::read(root.join("volatile_state.v2.b.json")).unwrap())
                .unwrap()
                .revision,
            2
        );
        let c = st.commit(2, &b.snapshot).unwrap();
        assert_eq!(
            decode(&fs::read(root.join("volatile_state.v2.a.json")).unwrap()).unwrap(),
            c.snapshot
        );
        // Fixtures deliberately retained under the standalone workspace.
    }
    #[test]
    fn actual_legacy_archive_before_v2_and_no_overwrite() {
        let root = fixture();
        fs::write(root.join("volatile_state.json"), LEGACY).unwrap();
        let mut st = JournalStore::new(DiskIo::open(&root).unwrap());
        let MigrationOutcome::Migrated(s) = st.migrate_legacy().unwrap() else {
            panic!("migration")
        };
        assert!(!root.join("volatile_state.json").exists());
        assert_eq!(
            fs::read(root.join(format!(
                "volatile_state.v1.{}.archive.json",
                s.migration_digest.as_ref().unwrap()
            )))
            .unwrap(),
            LEGACY
        );
        assert_eq!(
            st.migrate_legacy().unwrap(),
            MigrationOutcome::AlreadyMigrated(s)
        );
        fs::write(root.join("volatile_state.json"), LEGACY).unwrap();
        assert_eq!(st.migrate_legacy(), Err(MigrationError::Conflict));
        assert_eq!(fs::read(root.join("volatile_state.json")).unwrap(), LEGACY);
    }
    #[test]
    fn legacy_unconfirmed_temp_preserved_separately_and_never_promoted() {
        let root = fixture();
        let data = b"{unconfirmed corrupt temp";
        fs::write(root.join("volatile_state.json.tmp"), data).unwrap();
        let name = format!(
            "volatile_state.legacy-unconfirmed.{}.0.archive.json",
            schema::digest(data)
        );
        fs::write(root.join(&name), data).unwrap();
        let mut io = DiskIo::open(&root).unwrap();
        assert_eq!(io.archive_uncommitted_legacy(), Ok(true));
        assert_eq!(fs::read(root.join(name)).unwrap(), data);
        assert_eq!(
            fs::read(root.join(format!(
                "volatile_state.legacy-unconfirmed.{}.1.archive.json",
                schema::digest(data)
            )))
            .unwrap(),
            data
        );
        assert!(!root.join("volatile_state.json.tmp").exists());
        assert_eq!(io.archive_uncommitted_legacy(), Ok(false));
        let mut st = JournalStore::new(io);
        assert_eq!(st.migrate_legacy(), Ok(MigrationOutcome::NoLegacy));
        assert_eq!(st.load().unwrap().snapshot().revision, 0);
    }
    #[test]
    fn legacy_unconfirmed_temp_lock_failure_preserves_source() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = fixture();
        let data = b"valuable pending";
        let src = root.join("volatile_state.json.tmp");
        fs::write(&src, data).unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&src)
            .unwrap();
        let mut io = DiskIo::open(&root).unwrap();
        assert!(io.archive_uncommitted_legacy().is_err());
        drop(lock);
        assert_eq!(fs::read(&src).unwrap(), data);
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
    #[test]
    fn disk_worker_archives_primary_and_temp_before_ready_snapshot() {
        use crate::worker::{Job, Reply, Worker};
        use std::time::{Duration, Instant};
        let root = fixture();
        let primary = br#"{"app_volumes":{"music.exe":0.8},"app_mutes":{}}"#;
        let temp = b"unconfirmed";
        fs::write(root.join("volatile_state.json"), primary).unwrap();
        fs::write(root.join("volatile_state.json.tmp"), temp).unwrap();
        let (worker, _mta) =
            Worker::spawn_disk(root.clone(), "run-a".into(), Duration::from_secs(1)).unwrap();
        let pending = worker
            .submit(Job::Evidence, Duration::from_secs(15))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(18);
        let result = loop {
            if let Some(r) = pending.poll() {
                break r;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        };
        let Reply::Evidence(e) = result.unwrap() else {
            panic!("missing evidence");
        };
        assert_eq!(e.snapshot().legacy.len(), 1);
        assert!(e.snapshot().entries.is_empty());
        assert!(!root.join("volatile_state.json").exists());
        assert!(!root.join("volatile_state.json.tmp").exists());
        let archive = root.join(format!(
            "volatile_state.v1.{}.archive.json",
            schema::digest(primary)
        ));
        assert_eq!(fs::read(archive).unwrap(), primary);
        assert_eq!(
            fs::read(root.join(format!(
                "volatile_state.legacy-unconfirmed.{}.0.archive.json",
                schema::digest(temp)
            )))
            .unwrap(),
            temp
        );
    }
    #[test]
    fn slot_directory_or_nonexistent_root_fail_closed_without_removal() {
        let root = fixture();
        fs::create_dir(root.join("volatile_state.v2.a.json")).unwrap();
        let mut st = JournalStore::new(DiskIo::open(&root).unwrap());
        assert_eq!(st.load(), Err(StoreError::NoValidCopy));
        assert!(root.join("volatile_state.v2.a.json").is_dir());
        assert!(DiskIo::open(&root.join("missing")).is_err());
    }
}

#[test]
fn lost_valid_newest_slot_is_degraded_by_runtime_high_watermark() {
    let mut st = JournalStore::new(FakeIo::default());
    let a = st.commit(0, &Snapshot::default()).unwrap();
    let b = st.commit(1, &a.snapshot).unwrap();
    assert_eq!(b.revision, 2);
    st.io_mut().slots.remove(&Slot::B);
    let loaded = st.load().unwrap();
    assert!(matches!(loaded, Loaded::Degraded { .. }));
    assert_eq!(loaded.snapshot().revision, 1);
    assert_eq!(st.commit(1, &a.snapshot), Err(StoreError::Degraded));
    st.io_mut().slots.clear();
    assert_eq!(st.load(), Err(StoreError::NoValidCopy));
}
#[test]
fn missing_peer_or_revision_gap_on_reopen_is_read_only() {
    let s = Snapshot {
        revision: 3,
        ..Default::default()
    };
    let mut io = FakeIo::default();
    io.slots.insert(Slot::A, encode(&s).unwrap());
    let mut st = JournalStore::new(io);
    assert!(matches!(st.load().unwrap(), Loaded::Degraded { .. }));
    st.io_mut().slots.insert(
        Slot::B,
        encode(&Snapshot {
            revision: 1,
            ..Default::default()
        })
        .unwrap(),
    );
    assert!(matches!(st.load().unwrap(), Loaded::Degraded { .. }));
}
#[test]
fn same_revision_payload_replaced_after_observation_is_conflict_even_if_peer_missing() {
    let mut st = JournalStore::new(FakeIo::default());
    let a = st.commit(0, &Snapshot::default()).unwrap();
    st.io_mut().slots.insert(
        Slot::A,
        encode(&a.snapshot.with_entry(entry(Field::Mute, "a"))).unwrap(),
    );
    assert_eq!(st.load(), Err(StoreError::Conflict));
}
