//! Dual-slot storage protocol. The IO adapter must retain the previous slot
//! and acknowledge only durable replacement; a failed write may be ambiguous.
use crate::schema::{self, SchemaError, Snapshot};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    A,
    B,
}
impl Slot {
    pub fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
}

/// Redacted, contextual failure; callers must not log raw journal contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IoFault(pub String);
impl fmt::Display for IoFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for IoFault {}

pub trait JournalIo {
    /// None only for a confirmed absent slot. Implementations must bound read size.
    fn read_slot(&mut self, slot: Slot) -> Result<Option<Vec<u8>>, IoFault>;
    /// Atomic same-directory replacement of the designated alternate slot.
    /// If this returns error, no confirmed commit exists for the caller even
    /// if the replacement was physically installed. Never mutate the other slot.
    fn write_slot(&mut self, slot: Slot, bytes: &[u8]) -> Result<(), IoFault>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    Schema(SchemaError),
    Io(IoFault),
    NoValidCopy,
    Conflict,
    Degraded,
    StaleRevision,
    RevisionExhausted,
    Unconfirmed,
}
impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "recovery store: {self:?}")
    }
}
impl std::error::Error for StoreError {}
impl From<SchemaError> for StoreError {
    fn from(e: SchemaError) -> Self {
        Self::Schema(e)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loaded {
    Ready {
        snapshot: Snapshot,
        slot: Option<Slot>,
    },
    /// Valid old evidence, but at least one slot is not verifiable. Read-only.
    Degraded { snapshot: Snapshot, slot: Slot },
}
impl Loaded {
    pub fn snapshot(&self) -> &Snapshot {
        match self {
            Self::Ready { snapshot, .. } | Self::Degraded { snapshot, .. } => snapshot,
        }
    }
    pub fn ready(self) -> Result<Snapshot, StoreError> {
        match self {
            Self::Ready { snapshot, .. } => Ok(snapshot),
            Self::Degraded { .. } => Err(StoreError::Degraded),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitAck {
    pub revision: u64,
    pub digest: String,
    pub snapshot: Snapshot,
}

pub struct JournalStore<I> {
    io: I,
    // Runtime high-watermark: deletion/rollback of a previously observed slot
    // must not recreate older automatic ownership in the same process.
    observed_head: Option<(u64, String)>,
}
impl<I: JournalIo> JournalStore<I> {
    pub fn new(io: I) -> Self {
        Self {
            io,
            observed_head: None,
        }
    }
    pub fn into_io(self) -> I {
        self.io
    }
    pub(crate) fn io_mut(&mut self) -> &mut I {
        &mut self.io
    }
    pub fn load(&mut self) -> Result<Loaded, StoreError> {
        let mut valid = Vec::new();
        let mut degraded = false;
        for slot in [Slot::A, Slot::B] {
            match self.io.read_slot(slot) {
                Ok(None) => {}
                Err(_) => degraded = true,
                Ok(Some(bytes)) => match schema::decode(&bytes) {
                    Ok(s) if s.revision != 0 => valid.push((slot, s, schema::digest(&bytes))),
                    Err(e @ SchemaError::UnsupportedVersion(_)) => {
                        return Err(StoreError::Schema(e))
                    }
                    _ => degraded = true,
                },
            }
        }
        if valid.is_empty() {
            return if degraded || self.observed_head.is_some() {
                Err(StoreError::NoValidCopy)
            } else {
                Ok(Loaded::Ready {
                    snapshot: Snapshot::default(),
                    slot: None,
                })
            };
        }
        valid.sort_by_key(|a| std::cmp::Reverse(a.1.revision));
        if valid.len() == 2 {
            let newest = valid[0].1.revision;
            let older = valid[1].1.revision;
            if newest == older && valid[0].2 != valid[1].2 {
                return Err(StoreError::Conflict);
            }
            // Normal alternating commits have adjacent revisions. A missing
            // predecessor or duplicate/gap may hide a newer tombstone.
            if newest.checked_sub(older) != Some(1) {
                degraded = true;
            }
        } else if valid[0].1.revision != 1 {
            degraded = true;
        }
        let (slot, snapshot, digest) = valid.remove(0);
        if let Some((revision, known_digest)) = &self.observed_head {
            if snapshot.revision < *revision {
                degraded = true;
            }
            if snapshot.revision == *revision && digest != *known_digest {
                return Err(StoreError::Conflict);
            }
        }
        if self
            .observed_head
            .as_ref()
            .is_none_or(|(rev, _)| snapshot.revision > *rev)
        {
            self.observed_head = Some((snapshot.revision, digest));
        }
        if degraded {
            Ok(Loaded::Degraded { snapshot, slot })
        } else {
            Ok(Loaded::Ready {
                snapshot,
                slot: Some(slot),
            })
        }
    }
    /// Serialized CAS at the durable revision boundary. Do not call native
    /// mutation on any Err; re-open/inspect after ambiguous replacement.
    pub fn commit(&mut self, expected: u64, next: &Snapshot) -> Result<CommitAck, StoreError> {
        let Loaded::Ready {
            snapshot: current,
            slot,
        } = self.load()?
        else {
            return Err(StoreError::Degraded);
        };
        if current.revision != expected || next.revision != expected {
            return Err(StoreError::StaleRevision);
        }
        let mut successor = next.clone();
        successor.revision = expected
            .checked_add(1)
            .ok_or(StoreError::RevisionExhausted)?;
        successor.normalize();
        let bytes = schema::encode(&successor)?;
        let target = slot.map(Slot::other).unwrap_or(Slot::A);
        self.io
            .write_slot(target, &bytes)
            .map_err(|_| StoreError::Unconfirmed)?;
        let read = self
            .io
            .read_slot(target)
            .map_err(|_| StoreError::Unconfirmed)?
            .ok_or(StoreError::Unconfirmed)?;
        if read != bytes || schema::decode(&read).map_err(|_| StoreError::Unconfirmed)? != successor
        {
            return Err(StoreError::Unconfirmed);
        };
        match self.load() {
            Ok(Loaded::Ready {
                snapshot,
                slot: Some(actual),
            }) if snapshot == successor && actual == target => {}
            _ => return Err(StoreError::Unconfirmed),
        }
        Ok(CommitAck {
            revision: successor.revision,
            digest: schema::digest(&bytes),
            snapshot: successor,
        })
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum WriteFailure {
        BeforeTemp,
        AfterTemp,
        AfterReplace,
        CorruptReplace,
    }
    #[derive(Default)]
    pub struct FakeIo {
        pub slots: BTreeMap<Slot, Vec<u8>>,
        pub temp: Option<Vec<u8>>,
        pub fail: Option<WriteFailure>,
        pub read_error: BTreeSet<Slot>,
        pub source: Option<Vec<u8>>,
        pub archives: BTreeMap<String, Vec<u8>>,
        pub fail_archive_after_move: bool,
    }
    impl JournalIo for FakeIo {
        fn read_slot(&mut self, slot: Slot) -> Result<Option<Vec<u8>>, IoFault> {
            if self.read_error.contains(&slot) {
                return Err(IoFault("read blocked".into()));
            }
            Ok(self.slots.get(&slot).cloned())
        }
        fn write_slot(&mut self, slot: Slot, bytes: &[u8]) -> Result<(), IoFault> {
            let fail = self.fail.take();
            if fail == Some(WriteFailure::BeforeTemp) {
                return Err(IoFault("before temp".into()));
            }
            self.temp = Some(bytes.to_vec());
            if fail == Some(WriteFailure::AfterTemp) {
                return Err(IoFault("before replacement".into()));
            }
            self.slots.insert(slot, self.temp.take().unwrap());
            if fail == Some(WriteFailure::AfterReplace) {
                return Err(IoFault("after replacement before ack".into()));
            }
            if fail == Some(WriteFailure::CorruptReplace) {
                self.slots.insert(slot, b"torn".to_vec());
            }
            Ok(())
        }
    }
}
