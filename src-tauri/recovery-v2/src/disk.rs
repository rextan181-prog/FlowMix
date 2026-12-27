//! Windows-local disk adapter for the standalone v2 store. No audio entry points.
//! File flush + write-through same-directory rename + verified re-open are the
//! implemented acknowledgment boundary; power-loss semantics still need native QA.
use crate::migration::LegacyIo;
use crate::schema::{self, MAX_BYTES};
use crate::store::{IoFault, JournalIo, Slot};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicU64, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MOVE_FILE_FLAGS,
};

const LEGACY: &str = "volatile_state.json";
const ARCHIVE_PREFIX: &str = "volatile_state.v1.";
const ARCHIVE_SUFFIX: &str = ".archive.json";
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
fn err(operation: &str, e: impl std::fmt::Display) -> IoFault {
    // Do not embed absolute paths or journal values; native error text/code only.
    IoFault(format!("{operation}: {e}"))
}
fn reparse(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || meta.file_type().is_symlink()
}
fn local_disk(path: &Path) -> bool {
    matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
}
fn wide(path: &Path) -> Result<Vec<u16>, IoFault> {
    let mut result: Vec<u16> = path.as_os_str().encode_wide().collect();
    if result.contains(&0) {
        return Err(IoFault("invalid native path".into()));
    }
    result.push(0);
    Ok(result)
}
fn move_native(from: &Path, to: &Path, replace: bool) -> Result<(), IoFault> {
    let src = wide(from)?;
    let dst = wide(to)?;
    let flags: MOVE_FILE_FLAGS = if replace {
        MOVEFILE_WRITE_THROUGH | MOVEFILE_REPLACE_EXISTING
    } else {
        MOVEFILE_WRITE_THROUGH
    };
    // Both names are constructed inside the same verified root, no copy-across-volume flag.
    unsafe { MoveFileExW(PCWSTR(src.as_ptr()), PCWSTR(dst.as_ptr()), flags) }
        .map_err(|e| err("journal replacement", e))
}

/// Must be owned by a single writer under the app's single-instance guard.
/// No `create_dir_all`, no user directories guessed, no deletion or recursive traversal.
pub struct DiskIo {
    root: PathBuf,
}
impl DiskIo {
    pub fn open(root: &Path) -> Result<Self, IoFault> {
        if !root.is_absolute() {
            return Err(IoFault("journal root must be absolute".into()));
        }
        let meta = fs::symlink_metadata(root).map_err(|e| err("root metadata", e.kind()))?;
        if !meta.is_dir() || reparse(&meta) {
            return Err(IoFault("journal root is not a plain directory".into()));
        }
        let canonical = fs::canonicalize(root).map_err(|e| err("root resolution", e.kind()))?;
        if !local_disk(&canonical) {
            return Err(IoFault("journal root is not a local disk".into()));
        }
        Ok(Self { root: canonical })
    }
    fn root_current(&self) -> Result<(), IoFault> {
        let meta = fs::symlink_metadata(&self.root).map_err(|e| err("root metadata", e.kind()))?;
        if !meta.is_dir()
            || reparse(&meta)
            || fs::canonicalize(&self.root).map_err(|e| err("root resolution", e.kind()))?
                != self.root
        {
            return Err(IoFault("journal root identity changed".into()));
        }
        Ok(())
    }
    fn path(&self, name: &str) -> Result<PathBuf, IoFault> {
        self.root_current()?;
        if !matches!(
            (
                Path::new(name).components().next(),
                Path::new(name).components().count()
            ),
            (Some(Component::Normal(_)), 1)
        ) || name.contains([':', '/', '\\', '\0'])
        {
            return Err(IoFault("invalid journal filename".into()));
        }
        Ok(self.root.join(name))
    }
    fn ensure_plain(&self, path: &Path) -> Result<bool, IoFault> {
        self.root_current()?;
        if path.parent() != Some(self.root.as_path()) {
            return Err(IoFault("journal path escaped root".into()));
        }
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(err("journal metadata", e.kind())),
            Ok(m) if m.is_file() && !reparse(&m) => Ok(true),
            Ok(_) => Err(IoFault("not a plain journal file".into())),
        }
    }
    fn read_path(&self, path: &Path) -> Result<Option<Vec<u8>>, IoFault> {
        if !self.ensure_plain(path)? {
            return Ok(None);
        }
        // OPEN_REPARSE_POINT refuses to follow a raced final component. Parent
        // directory is revalidated; this is not a hostile-local-user sandbox.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .map_err(|e| err("journal open", e.kind()))?;
        let meta = file
            .metadata()
            .map_err(|e| err("journal file metadata", e.kind()))?;
        if !meta.is_file() || reparse(&meta) || meta.len() > MAX_BYTES as u64 {
            return Err(IoFault("journal file type/size".into()));
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| err("journal read", e.kind()))?;
        if bytes.len() > MAX_BYTES {
            return Err(IoFault("journal too large".into()));
        }
        self.root_current()?;
        Ok(Some(bytes))
    }
    fn new_temp(&self) -> Result<(PathBuf, File), IoFault> {
        for _ in 0..16 {
            let seq = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = self.path(&format!(
                "volatile_state.v2.{}.{}.tmp",
                std::process::id(),
                seq
            ))?;
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(&path)
            {
                Ok(f) => return Ok((path, f)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(err("journal temp create", e.kind())),
            }
        }
        Err(IoFault("journal temp allocation exhausted".into()))
    }
    fn slot_path(&self, slot: Slot) -> Result<PathBuf, IoFault> {
        self.path(match slot {
            Slot::A => "volatile_state.v2.a.json",
            Slot::B => "volatile_state.v2.b.json",
        })
    }
    /// Legacy writer's uncommitted temp might contain a later, incomplete or
    /// corrupt state. Preserve it byte-for-byte, never promote it into v2.
    /// Must occur under the single-instance guard before legacy writer starts.
    pub fn archive_uncommitted_legacy(&mut self) -> Result<bool, IoFault> {
        let source = self.path("volatile_state.json.tmp")?;
        let Some(bytes) = self.read_path(&source)? else {
            return Ok(false);
        };
        let digest = schema::digest(&bytes);
        for attempt in 0..32u8 {
            let target = self.path(&format!(
                "volatile_state.legacy-unconfirmed.{digest}.{attempt}.archive.json"
            ))?;
            if self.ensure_plain(&target)? {
                continue;
            }
            if self.read_path(&source)?.as_deref() != Some(bytes.as_slice()) {
                return Err(IoFault(
                    "legacy temporary source changed; left preserved".into(),
                ));
            }
            self.root_current()?;
            move_native(&source, &target, false)?;
            if self.read_path(&target)?.as_deref() != Some(bytes.as_slice())
                || self.ensure_plain(&source)?
            {
                return Err(IoFault("legacy temporary archive not confirmed".into()));
            }
            return Ok(true);
        }
        Err(IoFault(
            "legacy temporary archive names occupied; source preserved".into(),
        ))
    }
    pub fn unconfirmed_archive_count(&self) -> Result<usize, IoFault> {
        self.root_current()?;
        let mut count = 0usize;
        for (index, item) in fs::read_dir(&self.root)
            .map_err(|e| err("unconfirmed archive enumeration", e.kind()))?
            .enumerate()
        {
            if index >= 100_000 {
                return Err(IoFault("archive enumeration limit".into()));
            }
            let item = item.map_err(|e| err("archive entry", e.kind()))?;
            let name = item.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(tail) = name.strip_prefix("volatile_state.legacy-unconfirmed.") else {
                continue;
            };
            let Some(core) = tail.strip_suffix(".archive.json") else {
                return Err(IoFault("unknown unconfirmed archive layout".into()));
            };
            let Some((digest, attempt)) = core.rsplit_once('.') else {
                return Err(IoFault("unknown unconfirmed archive layout".into()));
            };
            if !schema::valid_digest(digest) || attempt.parse::<u8>().ok().is_none_or(|a| a >= 32) {
                return Err(IoFault("invalid unconfirmed archive name".into()));
            }
            let raw = self
                .read_path(&self.path(name)?)?
                .ok_or(IoFault("missing unconfirmed archive".into()))?;
            if schema::digest(&raw) != digest {
                return Err(IoFault("unconfirmed archive checksum mismatch".into()));
            }
            count += 1;
        }
        Ok(count)
    }
    fn archive_name(digest: &str) -> Result<String, IoFault> {
        if !schema::valid_digest(digest) {
            return Err(IoFault("invalid archive digest".into()));
        }
        Ok(format!("{ARCHIVE_PREFIX}{digest}{ARCHIVE_SUFFIX}"))
    }
}
impl JournalIo for DiskIo {
    fn read_slot(&mut self, slot: Slot) -> Result<Option<Vec<u8>>, IoFault> {
        self.read_path(&self.slot_path(slot)?)
    }
    fn write_slot(&mut self, slot: Slot, bytes: &[u8]) -> Result<(), IoFault> {
        if bytes.len() > MAX_BYTES {
            return Err(IoFault("journal size limit".into()));
        }
        let dest = self.slot_path(slot)?;
        self.ensure_plain(&dest)?;
        let (temp, mut file) = self.new_temp()?;
        file.write_all(bytes)
            .map_err(|e| err("journal temp write", e.kind()))?;
        file.sync_all()
            .map_err(|e| err("journal temp flush", e.kind()))?;
        drop(file);
        if self.read_path(&temp)?.as_deref() != Some(bytes) {
            return Err(IoFault("journal temp readback mismatch".into()));
        }
        self.ensure_plain(&dest)?;
        self.root_current()?;
        move_native(&temp, &dest, true)?;
        if self.read_path(&dest)?.as_deref() != Some(bytes) {
            return Err(IoFault("journal slot readback mismatch".into()));
        }
        Ok(())
    }
}
impl LegacyIo for DiskIo {
    fn legacy_source(&mut self) -> Result<Option<Vec<u8>>, IoFault> {
        self.read_path(&self.path(LEGACY)?)
    }
    fn legacy_archives(&mut self) -> Result<Vec<String>, IoFault> {
        self.root_current()?;
        let mut result = Vec::new();
        for (index, item) in fs::read_dir(&self.root)
            .map_err(|e| err("archive enumeration", e.kind()))?
            .enumerate()
        {
            if index >= 100_000 {
                return Err(IoFault("archive enumeration limit".into()));
            }
            let item = item.map_err(|e| err("archive enumeration entry", e.kind()))?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(tail) = name.strip_prefix(ARCHIVE_PREFIX) {
                let Some(digest) = tail.strip_suffix(ARCHIVE_SUFFIX) else {
                    return Err(IoFault("unknown journal archive layout".into()));
                };
                if !schema::valid_digest(digest) || !self.ensure_plain(&self.path(name)?)? {
                    return Err(IoFault("invalid journal archive entry".into()));
                }
                result.push(digest.to_owned());
            }
        }
        result.sort();
        Ok(result)
    }
    fn read_archive(&mut self, digest: &str) -> Result<Option<Vec<u8>>, IoFault> {
        self.read_path(&self.path(&Self::archive_name(digest)?)?)
    }
    fn archive_source(&mut self, digest: &str, expected: &[u8]) -> Result<(), IoFault> {
        if schema::digest(expected) != digest {
            return Err(IoFault("legacy archive source digest mismatch".into()));
        }
        let source = self.path(LEGACY)?;
        let target = self.path(&Self::archive_name(digest)?)?;
        if self.read_path(&source)?.as_deref() != Some(expected) || self.ensure_plain(&target)? {
            return Err(IoFault(
                "legacy archive source changed or target exists".into(),
            ));
        }
        self.root_current()?;
        move_native(&source, &target, false)?;
        if self.read_path(&target)?.as_deref() != Some(expected) || self.ensure_plain(&source)? {
            return Err(IoFault("legacy archive readback mismatch".into()));
        }
        Ok(())
    }
}
