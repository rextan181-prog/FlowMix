//! Opening `.flowmix` scene files from Explorer.
//!
//! Windows starts `flowmix.exe "<file>.flowmix"`. Whether that process becomes the app or only
//! hands over to an instance that is already running, it stages the file's text in app data;
//! the main window then asks for it (`take_incoming_scene`) and lets the user confirm the import.

use std::fs;
use std::path::{Path, PathBuf};

/// Scene files are a few KB; anything far bigger is not a FlowMix scene.
const MAX_SCENE_BYTES: u64 = 256 * 1024;

fn incoming_path() -> PathBuf {
    crate::logging::app_data_dir().join("incoming.flowmix")
}

fn scene_file_arg(args: impl IntoIterator<Item = String>) -> Option<PathBuf> {
    args.into_iter()
        .skip(1)
        .map(PathBuf::from)
        .find(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("flowmix"))
        })
}

fn read_scene_file(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_SCENE_BYTES {
        return Err(format!("{} is too large for a FlowMix scene", path.display()));
    }
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// If the command line names a `.flowmix` file, stages its text for the UI. Returns whether a
/// scene is waiting.
pub fn stage_from_args(args: impl IntoIterator<Item = String>) -> bool {
    let Some(path) = scene_file_arg(args) else {
        return false;
    };
    let text = match read_scene_file(&path) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!("cannot open scene file: {err}");
            return false;
        }
    };
    let target = incoming_path();
    if let Some(dir) = target.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let tmp = target.with_extension("flowmix.tmp");
    let staged = fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, &target));
    match staged {
        Ok(()) => {
            tracing::info!("scene file staged for import: {}", path.display());
            true
        }
        Err(err) => {
            tracing::warn!("cannot stage scene file {}: {err}", path.display());
            false
        }
    }
}

/// The staged scene text, removed so it is offered only once.
pub fn take_incoming() -> Option<String> {
    let path = incoming_path();
    let text = fs::read_to_string(&path).ok();
    let _ = fs::remove_file(&path);
    text.filter(|t| !t.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::scene_file_arg;
    use std::path::PathBuf;

    #[test]
    fn finds_scene_file_among_arguments() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            scene_file_arg(args(&["flowmix.exe", r"C:\Users\a\Downloads\Night.FLOWMIX"])),
            Some(PathBuf::from(r"C:\Users\a\Downloads\Night.FLOWMIX"))
        );
        assert_eq!(scene_file_arg(args(&["flowmix.exe", "--probe-audio"])), None);
        // The executable itself is never taken as a scene.
        assert_eq!(scene_file_arg(args(&["x.flowmix"])), None);
    }
}
