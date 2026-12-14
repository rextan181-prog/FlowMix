//! Native "Save as" dialog (Windows `IFileSaveDialog`).
//!
//! The WebView2 window cannot save files through `<a download>` (Tauri blocks webview downloads),
//! so every "save to file" button goes through here: the user picks the path, Rust writes the text.

use std::path::PathBuf;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    SIGDN_FILESYSPATH,
};

/// What is being saved: decides the file type filter and the default extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveKind {
    FlowmixScene,
    ConfigJson,
}

impl SaveKind {
    pub fn parse(kind: &str) -> Option<Self> {
        match kind {
            "flowmix" => Some(Self::FlowmixScene),
            "json" => Some(Self::ConfigJson),
            _ => None,
        }
    }

    fn filter(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::FlowmixScene => ("FlowMix scene (*.flowmix)", "*.flowmix", "flowmix"),
            Self::ConfigJson => ("JSON (*.json)", "*.json", "json"),
        }
    }
}

/// Strips characters Windows does not allow in file names; never returns an empty name.
pub fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        "flowmix".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

struct ComStaGuard;

impl ComStaGuard {
    fn init() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .map_err(|e| format!("CoInitializeEx failed: {e}"))?;
        Ok(Self)
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Shows the dialog on the calling thread, which must not have COM initialized as MTA.
/// Returns `Ok(None)` when the user cancels.
fn pick_save_path(owner: Option<HWND>, suggested_name: &str, kind: SaveKind) -> Result<Option<PathBuf>, String> {
    let _com = ComStaGuard::init()?;
    let dialog: IFileSaveDialog = unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("Could not open the save dialog: {e}"))?;

    let (filter_name, filter_spec, ext) = kind.filter();
    let filter_name = HSTRING::from(filter_name);
    let filter_spec = HSTRING::from(filter_spec);
    let ext = HSTRING::from(ext);
    let file_name = HSTRING::from(sanitize_file_name(suggested_name));
    let specs = [COMDLG_FILTERSPEC {
        pszName: PCWSTR(filter_name.as_ptr()),
        pszSpec: PCWSTR(filter_spec.as_ptr()),
    }];

    unsafe {
        dialog.SetFileTypes(&specs).map_err(|e| e.to_string())?;
        dialog.SetFileTypeIndex(1).map_err(|e| e.to_string())?;
        dialog.SetDefaultExtension(&ext).map_err(|e| e.to_string())?;
        dialog.SetFileName(&file_name).map_err(|e| e.to_string())?;
        let opts = dialog.GetOptions().map_err(|e| e.to_string())?;
        dialog
            .SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .map_err(|e| e.to_string())?;

        if let Err(err) = dialog.Show(owner) {
            if err.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(format!("Save dialog failed: {err}"));
        }

        let item = dialog.GetResult().map_err(|e| e.to_string())?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e| e.to_string())?;
        let path = raw.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(Some(PathBuf::from(path?)))
    }
}

/// Asks where to save, then writes `contents` there. Runs the dialog on its own STA thread so it
/// never touches the audio engine's MTA thread or Tokio's worker threads.
/// `owner_hwnd` is the main window handle (as `isize`, so it can cross threads).
pub async fn save_text_with_dialog(
    owner_hwnd: Option<isize>,
    suggested_name: String,
    contents: String,
    kind: SaveKind,
) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("flowmix-save-dialog".into())
        .spawn(move || {
            let owner = owner_hwnd.map(|h| HWND(h as *mut _));
            let result = pick_save_path(owner, &suggested_name, kind).and_then(|picked| match picked {
                None => Ok(None),
                Some(path) => {
                    let tmp = path.with_extension("flowmix-tmp");
                    std::fs::write(&tmp, contents.as_bytes())
                        .and_then(|_| std::fs::rename(&tmp, &path))
                        .map_err(|e| {
                            let _ = std::fs::remove_file(&tmp);
                            format!("Could not write {}: {e}", path.display())
                        })?;
                    tracing::info!("saved {:?} to {}", kind, path.display());
                    Ok(Some(path.to_string_lossy().into_owned()))
                }
            });
            let _ = tx.send(result);
        })
        .map_err(|e| format!("Could not start the save dialog thread: {e}"))?;
    rx.await.map_err(|_| "Save dialog thread ended unexpectedly".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_forbidden_chars_and_keeps_unicode() {
        assert_eq!(sanitize_file_name("Игра: CS2 / ночь?"), "Игра  CS2   ночь");
        assert_eq!(sanitize_file_name("  ..  "), "flowmix");
        assert_eq!(sanitize_file_name("scene."), "scene");
        assert_eq!(sanitize_file_name("a\u{0007}b"), "a b");
    }

    #[test]
    fn kind_parse_only_accepts_known_kinds() {
        assert_eq!(SaveKind::parse("flowmix"), Some(SaveKind::FlowmixScene));
        assert_eq!(SaveKind::parse("json"), Some(SaveKind::ConfigJson));
        assert_eq!(SaveKind::parse("exe"), None);
    }
}
