//! Legacy migration archives byte-exact source before creating v2. Never writes
//! a v1 projection, never creates automatic ownership from legacy rows.
use crate::schema::{self, SchemaError, Snapshot};
use crate::store::{IoFault, JournalIo, JournalStore, StoreError};
use std::fmt;

pub trait LegacyIo: JournalIo {
    fn legacy_source(&mut self) -> Result<Option<Vec<u8>>, IoFault>;
    /// Exact digest names under the journal root; unknown archive layout is an error.
    fn legacy_archives(&mut self) -> Result<Vec<String>, IoFault>;
    fn read_archive(&mut self, digest: &str) -> Result<Option<Vec<u8>>, IoFault>;
    /// Atomic archive rename without overwrite, verify source absent and retained
    /// bytes exactly equal `expected`. Errors may mean archive happened; re-open.
    fn archive_source(&mut self, digest: &str, expected: &[u8]) -> Result<(), IoFault>;
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationError {
    Store(StoreError),
    Io(IoFault),
    Schema(SchemaError),
    Conflict,
    ArchiveDigest,
    ArchiveUnconfirmed,
}
impl fmt::Display for MigrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "recovery migration: {self:?}")
    }
}
impl std::error::Error for MigrationError {}
impl From<StoreError> for MigrationError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<IoFault> for MigrationError {
    fn from(e: IoFault) -> Self {
        Self::Io(e)
    }
}
impl From<SchemaError> for MigrationError {
    fn from(e: SchemaError) -> Self {
        Self::Schema(e)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationOutcome {
    NoLegacy,
    Migrated(Snapshot),
    AlreadyMigrated(Snapshot),
}

impl<I: LegacyIo> JournalStore<I> {
    pub fn migrate_legacy(&mut self) -> Result<MigrationOutcome, MigrationError> {
        let current = self.load()?.ready()?;
        let source = self.io_mut().legacy_source()?;
        let archives = self.io_mut().legacy_archives()?;
        if archives.iter().any(|d| !schema::valid_digest(d)) {
            return Err(MigrationError::Conflict);
        }
        if current.revision != 0 {
            if source.is_some() {
                return Err(MigrationError::Conflict);
            }
            match &current.migration_digest {
                None if archives.is_empty() => return Ok(MigrationOutcome::NoLegacy),
                Some(d) if archives.len() == 1 && &archives[0] == d => {
                    let raw = self
                        .io_mut()
                        .read_archive(d)?
                        .ok_or(MigrationError::ArchiveDigest)?;
                    if &schema::digest(&raw) != d || schema::parse_legacy(&raw)? != current.legacy {
                        return Err(MigrationError::ArchiveDigest);
                    }
                    return Ok(MigrationOutcome::AlreadyMigrated(current));
                }
                _ => return Err(MigrationError::Conflict),
            }
        }
        let (raw, digest) = match source {
            Some(raw) => {
                if !archives.is_empty() {
                    return Err(MigrationError::Conflict);
                }
                schema::parse_legacy(&raw)?; // validate before archive
                let digest = schema::digest(&raw);
                self.io_mut()
                    .archive_source(&digest, &raw)
                    .map_err(|_| MigrationError::ArchiveUnconfirmed)?;
                if self.io_mut().legacy_source()?.is_some() {
                    return Err(MigrationError::ArchiveUnconfirmed);
                }
                let archived = self
                    .io_mut()
                    .read_archive(&digest)?
                    .ok_or(MigrationError::ArchiveUnconfirmed)?;
                if archived != raw || schema::digest(&archived) != digest {
                    return Err(MigrationError::ArchiveDigest);
                }
                (raw, digest)
            }
            None if archives.is_empty() => return Ok(MigrationOutcome::NoLegacy),
            None if archives.len() == 1 => {
                let digest = archives[0].clone();
                let raw = self
                    .io_mut()
                    .read_archive(&digest)?
                    .ok_or(MigrationError::ArchiveDigest)?;
                if schema::digest(&raw) != digest {
                    return Err(MigrationError::ArchiveDigest);
                }
                (raw, digest)
            }
            _ => return Err(MigrationError::Conflict),
        };
        let legacy = schema::parse_legacy(&raw)?;
        let next = Snapshot {
            revision: current.revision,
            entries: Vec::new(),
            legacy,
            migration_digest: Some(digest),
        };
        let ack = self.commit(current.revision, &next)?;
        Ok(MigrationOutcome::Migrated(ack.snapshot))
    }
}

#[cfg(test)]
impl LegacyIo for crate::store::fake::FakeIo {
    fn legacy_source(&mut self) -> Result<Option<Vec<u8>>, IoFault> {
        Ok(self.source.clone())
    }
    fn legacy_archives(&mut self) -> Result<Vec<String>, IoFault> {
        Ok(self.archives.keys().cloned().collect())
    }
    fn read_archive(&mut self, digest: &str) -> Result<Option<Vec<u8>>, IoFault> {
        Ok(self.archives.get(digest).cloned())
    }
    fn archive_source(&mut self, digest: &str, expected: &[u8]) -> Result<(), IoFault> {
        if self.source.as_deref() != Some(expected) || self.archives.contains_key(digest) {
            return Err(IoFault("legacy archive conflict".into()));
        }
        let raw = self.source.take().unwrap();
        self.archives.insert(digest.to_owned(), raw);
        if self.fail_archive_after_move {
            self.fail_archive_after_move = false;
            return Err(IoFault("crash after archive".into()));
        }
        Ok(())
    }
}
