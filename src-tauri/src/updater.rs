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
    *app.state::<UpdateState>().pending.lock() = found;
    Ok(info)
}

/// Downloads and installs the update found by the last [`check`]. On success the process exits
/// inside `install`; an `Err` means FlowMix keeps running (or restarts, if it had already shut down).
pub async fn install(app: AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    let Some(update) = state.pending.lock().clone() else {
        return Err("no update to install, check again".to_string());
    };
    if state.installing.swap(true, Ordering::AcqRel) {
        return Err("the update is already being installed".to_string());
    }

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
    use super::is_allowed_download;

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
