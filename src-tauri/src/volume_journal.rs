//! Crash-safe journal of app volumes/mutes FlowMix has *temporarily* changed (Auto-Ducking,
//! Peak Guard, Solo).
//!
//! Windows persists per-app session volume and mute across restarts, so if FlowMix dies while an
//! app is ducked (crash, "End task", logoff, power loss) that app would stay at e.g. 20% forever.
//! The journal records the user's own levels while an attenuation is active; on the next start
//! (or when the app's audio session reappears) the runtime restores them and clears the entry.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumeJournal {
    /// `app_key` → the user's own perceptual volume (`0.0..=1.0`) to restore.
    pub app_volumes: BTreeMap<String, f32>,
    /// `app_key` → mute state to restore (apps muted by Solo).
    pub app_mutes: BTreeMap<String, bool>,
}

impl VolumeJournal {
    pub fn is_empty(&self) -> bool {
        self.app_volumes.is_empty() && self.app_mutes.is_empty()
    }
}

/// Reads the journal; a missing or unreadable file means "nothing to restore".
pub fn load(path: &Path) -> VolumeJournal {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return VolumeJournal::default();
    };
    match serde_json::from_str::<VolumeJournal>(&raw) {
        Ok(mut j) => {
            j.app_volumes.retain(|_, v| v.is_finite());
            for v in j.app_volumes.values_mut() {
                *v = v.clamp(0.0, 1.0);
            }
            j
        }
        Err(err) => {
            tracing::warn!("volume journal unreadable ({err}); ignoring");
            VolumeJournal::default()
        }
    }
}

/// Atomically writes the journal (tmp + rename); an empty journal removes the file.
pub fn write_now(path: &Path, journal: &VolumeJournal) {
    if journal.is_empty() {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => tracing::warn!("volume journal: remove failed: {err}"),
        }
        return;
    }
    let Ok(json) = serde_json::to_string_pretty(journal) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    let res = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if let Err(err) = res {
        tracing::warn!("volume journal: write failed: {err}");
    }
}

enum Msg {
    Write(VolumeJournal),
    Flush(mpsc::Sender<()>),
}

/// Background writer so the 60 Hz audio thread never blocks on disk I/O.
/// Consecutive writes are coalesced; `flush_blocking` waits until the latest state is on disk.
pub struct JournalWriter {
    tx: mpsc::Sender<Msg>,
}

impl JournalWriter {
    pub fn spawn(path: PathBuf) -> Option<Self> {
        let (tx, rx) = mpsc::channel::<Msg>();
        std::thread::Builder::new()
            .name("flowmix-journal".to_string())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut latest: Option<VolumeJournal> = None;
                    let mut acks: Vec<mpsc::Sender<()>> = Vec::new();
                    let mut handle = |m: Msg| match m {
                        Msg::Write(j) => latest = Some(j),
                        Msg::Flush(ack) => acks.push(ack),
                    };
                    handle(first);
                    while let Ok(m) = rx.try_recv() {
                        handle(m);
                    }
                    if let Some(j) = latest {
                        write_now(&path, &j);
                    }
                    for ack in acks {
                        let _ = ack.send(());
                    }
                }
            })
            .ok()?;
        Some(Self { tx })
    }

    pub fn submit(&self, journal: VolumeJournal) {
        let _ = self.tx.send(Msg::Write(journal));
    }

    /// Blocks (max 2 s) until every submitted journal state has been written.
    pub fn flush_blocking(&self) {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(Msg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_roundtrip_and_empty_removes_file() {
        let dir = std::env::temp_dir().join(format!(
            "flowmix-journal-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("volatile_state.json");

        let mut j = VolumeJournal::default();
        j.app_volumes.insert("spotify.exe".to_string(), 0.8);
        j.app_mutes.insert("chrome.exe".to_string(), false);

        let writer = JournalWriter::spawn(path.clone()).unwrap();
        writer.submit(VolumeJournal::default());
        writer.submit(j.clone());
        writer.flush_blocking();
        assert_eq!(load(&path), j, "latest submitted state must win");

        writer.submit(VolumeJournal::default());
        writer.flush_blocking();
        assert!(!path.exists(), "empty journal deletes the file");

        std::fs::write(&path, "{ not json").unwrap();
        assert!(load(&path).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
