//! Updates from GitHub Releases through `tauri-plugin-updater`.
//!
//! Each release carries `latest.json` (version + download URL + minisign signature). FlowMix reads
//! it from the repository's "latest release" link, downloads the NSIS installer, checks its
//! signature against the public key in `tauri.conf.json`, puts app volumes back
//! (`graceful_shutdown`), runs the installer in passive mode and exits; the installer restarts
//! FlowMix. Nothing is installed without the user pressing "Update".

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const RELEASES_URL: &str = "https://github.com/rextan181-prog/FlowMix/releases";

/// Installers are only taken from this repository's release assets, even with a valid signature.
const DOWNLOAD_PREFIX: &str = "https://github.com/rextan181-prog/FlowMix/releases/download/";

#[derive(Default)]
pub struct UpdateState {
    pending: Mutex<Option<Update>>,
    check_serial: tokio::sync::Mutex<()>,
    installing: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    /// Release date, `YYYY-MM-DD`.
    pub date: Option<String>,
    /// Release page with the full notes.
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateProgress {
    downloaded: u64,
    total: Option<u64>,
}

fn update_info(update: &Update) -> UpdateInfo {
    UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        date: update.date.map(|d| d.date().to_string()),
        url: format!("{RELEASES_URL}/tag/v{}", update.version),
    }
}

fn is_allowed_download(url: &str) -> bool {
    url.starts_with(DOWNLOAD_PREFIX) && !url.contains("..")
}

/// Asks GitHub whether a newer release exists and remembers it for [`install`].
pub async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    let state = app.state::<UpdateState>();
    let _guard = state.check_serial.lock().await;
    if state.installing.load(Ordering::Acquire) {
        return Err("Update installation in progress; check again afterward.".into());
    }
    // A failed fresh check never leaves an older pending installer eligible.
    *state.pending.lock() = None;
    let result = async {
        let exit_app = app.clone();
        let updater = app
            .updater_builder()
            .timeout(Duration::from_secs(30))
            // Runs after the download is verified and unpacked, right before the installer starts.
            .on_before_exit(move || crate::graceful_shutdown(&exit_app, "installing update"))
            .build()
            .map_err(|e| e.to_string())?;
        let found = updater.check().await.map_err(|e| e.to_string())?;
        if let Some(update) = &found {
            if !is_allowed_download(update.download_url.as_str()) {
                return Err(format!("unexpected download address: {}", update.download_url));
            }
        }
        let info = found.as_ref().map(update_info);
        *state.pending.lock() = found;
        Ok(info)
    }.await;

    // Publish in check order, while holding check_serial. Manual and automatic
    // checks use the same event; a delayed frontend IPC reply cannot overwrite
    // a newer check. A successful repeat can restore a previously cleared banner.
    let _ = app.emit("update://available", result.as_ref().ok().and_then(|info| info.as_ref()));
    result
}

fn verify_expected_version(expected: &str, pending: Option<&str>) -> Result<(), String> {
    match pending {
        Some(actual) if expected == actual => Ok(()),
        Some(actual) => Err(format!("Update changed from {expected} to {actual}; check again in Settings.")),
        None => Err("No update to install; check again in Settings.".into()),
    }
}

/// Downloads and installs the update found by the last [`check`]. On success the process exits
/// inside `install`; an `Err` means FlowMix keeps running (or restarts, if it had already shut down).
pub async fn install(app: AppHandle, expected_version: String) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let update = {
        let _guard = state.check_serial.lock().await;
        if state.installing.load(Ordering::Acquire) {
            return Err("the update is already being installed".to_string());
        }
        let pending = state.pending.lock();
        verify_expected_version(&expected_version, pending.as_ref().map(|u| u.version.as_str()))?;
        let update = pending.as_ref().cloned().ok_or_else(|| "No update to install; check again in Settings.".to_string())?;
        // Reserve this exact user-approved release under the same lock as check.
        if state.installing.swap(true, Ordering::AcqRel) {
            return Err("the update is already being installed".to_string());
        }
        update
    };

    let mut downloaded: u64 = 0;
    let mut last_emit: u64 = 0;
    let progress_app = app.clone();
    let result = update
        .download(
            move |chunk, total| {
                downloaded += chunk as u64;
                // ~100 events for the whole download is plenty for a progress bar.
                let step = total.map(|t| (t / 100).max(64 * 1024)).unwrap_or(256 * 1024);
                if downloaded - last_emit >= step || total == Some(downloaded) {
                    last_emit = downloaded;
                    let _ = progress_app.emit("update://progress", UpdateProgress { downloaded, total });
                }
            },
            || {},
        )
        .await;
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(err) => {
            state.installing.store(false, Ordering::Release);
            return Err(err.to_string());
        }
    };

    let install_app = app.clone();
    let outcome = tokio::task::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()));
    // Only reached when the installer did not start.
    if let Err(err) = &outcome {
        tracing::error!("update install failed: {err}");
        if crate::shutdown_started() {
            // The audio engine is already stopped: come back up on the old version.
            install_app.restart();
        }
    }
    state.installing.store(false, Ordering::Release);
    outcome
}

#[cfg(test)]
mod tests {
    use super::{is_allowed_download, verify_expected_version};

    #[test]
    fn install_consent_requires_exact_current_pending_version() {
        assert!(verify_expected_version("2.4.0", Some("2.4.0")).is_ok());
        let stale = verify_expected_version("2.4.0", Some("2.5.0")).unwrap_err();
        assert!(stale.contains("2.4.0") && stale.contains("2.5.0") && stale.contains("check again"));
        assert!(verify_expected_version("2.4.0", None).unwrap_err().contains("check again"));
        assert!(verify_expected_version("", Some("2.4.0")).is_err());
    }

    #[test]
    fn approval_does_not_match_a_different_prerelease() {
        assert!(verify_expected_version("2.4.0-beta.1", Some("2.4.0-beta.2")).is_err());
        assert!(verify_expected_version("2.4.0-beta.1", Some("2.4.0")).is_err());
        assert!(verify_expected_version("2.4.0-beta.1", Some("2.4.0-beta.1")).is_ok());
    }


    #[test]
    fn installers_only_from_flowmix_releases() {
        assert!(is_allowed_download(
            "https://github.com/rextan181-prog/FlowMix/releases/download/v2.2.0/FlowMix_2.2.0_x64-setup.exe"
        ));
        assert!(!is_allowed_download("https://github.com/someone/FlowMix/releases/download/v9/x.exe"));
        assert!(!is_allowed_download("https://example.com/FlowMix_2.2.0_x64-setup.exe"));
        assert!(!is_allowed_download(
            "https://github.com/rextan181-prog/FlowMix/releases/download/../../other/x.exe"
        ));
    }
}
