use crate::models::{EqApoStatus, EqBandConfig};
use serde::Serialize;
use std::f64::consts::PI;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const BEGIN_MARKER: &str = "# --- BEGIN FLOWMIX MANAGED EQ ---";
const END_MARKER: &str = "# --- END FLOWMIX MANAGED EQ ---";
pub const EQUALIZER_APO_DOWNLOAD_URL: &str =
    "https://sourceforge.net/projects/equalizerapo/files/latest/download";

#[derive(Debug, Clone, Serialize)]
pub struct EqApoActionResult {
    pub action: String,
    pub target: String,
}

/// Validates that a downloaded file starts with the Windows PE `"MZ"` header and is large enough
/// to be a real installer binary rather than an HTML redirect or error stub.
pub fn is_valid_pe_installer(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() < 500_000 {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 2];
    file.read_exact(&mut header).is_ok() && &header == b"MZ"
}

fn to_wide_null(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub(crate) fn shell_execute(
    verb: &str,
    target: &str,
    params: Option<&str>,
    dir: Option<&str>,
) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb_w = to_wide_null(verb);
    let target_w = to_wide_null(target);
    let params_w = params.map(to_wide_null);
    let dir_w = dir.map(to_wide_null);

    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(target_w.as_ptr()),
            params_w
                .as_ref()
                .map(|v| PCWSTR(v.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            dir_w
                .as_ref()
                .map(|v| PCWSTR(v.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            SW_SHOWNORMAL,
        )
    };
    let code = res.0 as isize;
    if code <= 32 {
        return Err(format!("ShellExecuteW failed with code {code} for '{target}'"));
    }
    Ok(())
}

/// Downloads the official Equalizer APO installer silently via Windows `curl.exe` (`Wget` UA skips
/// SourceForge HTML countdown) and launches it with Windows UAC, falling back to the browser URL
/// if offline or blocked.
pub fn install_equalizer_apo() -> Result<EqApoActionResult, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let installer_path = std::env::temp_dir().join("EqualizerAPO-Setup.exe");
    let _ = fs::remove_file(&installer_path);

    let sys_curl = PathBuf::from(
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()),
    )
    .join("System32")
    .join("curl.exe");
    let curl_bin = if sys_curl.exists() {
        sys_curl.to_string_lossy().to_string()
    } else {
        "curl.exe".to_string()
    };

    let output = std::process::Command::new(curl_bin)
        .args([
            "-fL",
            "-s",
            "-S",
            "--connect-timeout",
            "12",
            "--max-time",
            "75",
            "-A",
            "Wget/1.21",
            "-o",
            &installer_path.to_string_lossy(),
            EQUALIZER_APO_DOWNLOAD_URL,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    if output.as_ref().is_ok_and(|o| o.status.success()) && is_valid_pe_installer(&installer_path) {
        let target_str = installer_path.to_string_lossy().to_string();
        if shell_execute("open", &target_str, None, None).is_ok() {
            return Ok(EqApoActionResult {
                action: "installer_launched".to_string(),
                target: target_str,
            });
        }
    }

    let _ = fs::remove_file(&installer_path);
    shell_execute("open", EQUALIZER_APO_DOWNLOAD_URL, None, None)?;
    Ok(EqApoActionResult {
        action: "browser_opened".to_string(),
        target: EQUALIZER_APO_DOWNLOAD_URL.to_string(),
    })
}

/// Launches Equalizer APO's device attachment tool (`DeviceSelector.exe` or legacy `Configurator.exe`),
/// falling back to opening the installation folder.
pub fn open_equalizer_apo_configurator() -> Result<EqApoActionResult, String> {
    let root_dir = eq_apo_install_dir();

    for exe_name in ["DeviceSelector.exe", "Configurator.exe", "Editor.exe"] {
        let candidate = root_dir.join(exe_name);
        if candidate.exists() {
            let target_str = candidate.to_string_lossy().to_string();
            let dir_str = root_dir.to_string_lossy().to_string();
            shell_execute("open", &target_str, None, Some(&dir_str))?;
            return Ok(EqApoActionResult {
                action: "configurator_launched".to_string(),
                target: target_str,
            });
        }
    }

    if root_dir.exists() {
        let folder_str = root_dir.to_string_lossy().to_string();
        shell_execute("open", &folder_str, None, None)?;
        return Ok(EqApoActionResult {
            action: "folder_opened".to_string(),
            target: folder_str,
        });
    }

    Err("Equalizer APO directory was not found".to_string())
}

fn read_hklm_string(subkey: &str, value: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    };
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value);
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let res = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if res.is_err() {
        return None;
    }
    let len = (size as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    let s = s.trim_end_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn program_files_eq_apo_root() -> PathBuf {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    PathBuf::from(pf).join("EqualizerAPO")
}

/// Equalizer APO installation folder (`HKLM\SOFTWARE\EqualizerAPO\InstallPath`), falling back to
/// `%ProgramFiles%\EqualizerAPO` for installs that did not register it.
pub fn eq_apo_install_dir() -> PathBuf {
    read_hklm_string(r"SOFTWARE\EqualizerAPO", "InstallPath")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(program_files_eq_apo_root)
}

/// Folder holding `config.txt`: the installer-registered `ConfigPath`, then `<InstallPath>\config`,
/// then the default `%ProgramFiles%\EqualizerAPO\config`.
pub fn default_eq_apo_dir() -> PathBuf {
    if let Some(p) = read_hklm_string(r"SOFTWARE\EqualizerAPO", "ConfigPath").map(PathBuf::from) {
        if p.is_dir() {
            return p;
        }
    }
    let from_install = eq_apo_install_dir().join("config");
    if from_install.is_dir() {
        return from_install;
    }
    program_files_eq_apo_root().join("config")
}

/// Inspects `HKLM\SOFTWARE\EqualizerAPO\Child APOs` to see whether Equalizer APO
/// is configured on the currently selected Windows output endpoint GUID.
pub fn check_equalizer_apo_device_enabled(active_output_id: Option<&str>) -> Option<bool> {
    let dev_id = active_output_id?.trim();
    if dev_id.is_empty() {
        return None;
    }
    let guid_suffix = dev_id
        .rsplit('.')
        .next()
        .unwrap_or(dev_id)
        .trim()
        .to_ascii_lowercase();
    if !guid_suffix.contains('{') {
        return None;
    }

    use windows::core::{w, PWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    let mut key = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\EqualizerAPO\Child APOs"),
            Some(0),
            KEY_READ,
            &mut key,
        )
    }
    .is_err()
    {
        return None;
    }
    let _guard = RegKeyGuard(key);

    let mut idx = 0u32;
    let mut name_buf = [0u16; 256];
    loop {
        let mut name_len = name_buf.len() as u32;
        let res = unsafe {
            RegEnumKeyExW(
                key,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if res.is_err() {
            break;
        }
        let subkey = String::from_utf16_lossy(&name_buf[..name_len as usize]).to_ascii_lowercase();
        if subkey.contains(&guid_suffix) {
            return Some(true);
        }
        idx += 1;
    }

    Some(false)
}

#[cfg(test)]
pub fn probe_eq_apo_dir(config_dir: &Path) -> EqApoStatus {
    probe_eq_apo_dir_for_device(config_dir, None)
}

pub fn probe_eq_apo_dir_for_device(
    config_dir: &Path,
    active_output_id: Option<&str>,
) -> EqApoStatus {
    let config_file = config_dir.join("config.txt");
    if !config_file.exists() {
        return EqApoStatus {
            installed: false,
            writable: false,
            config_path: config_file.to_string_lossy().to_string(),
            presets: Vec::new(),
            active_preset: None,
            active_device_apo_enabled: None,
            error: None,
        };
    }

    let writable = fs::OpenOptions::new().append(true).open(&config_file).is_ok();
    let presets = collect_preset_files(config_dir);
    let raw = fs::read_to_string(&config_file).unwrap_or_default();
    let active_preset = extract_active_preset(&raw);
    let active_device_apo_enabled = check_equalizer_apo_device_enabled(active_output_id);

    EqApoStatus {
        installed: true,
        writable,
        config_path: config_file.to_string_lossy().to_string(),
        presets,
        active_preset,
        active_device_apo_enabled,
        error: if writable {
            None
        } else {
            Some(
                "config.txt is read-only; grant Users write permission or run FlowMix as Admin"
                    .to_string(),
            )
        },
    }
}

/// The band exactly as it is written to `config.txt` (clamped and rounded), or `None` when it
/// is not written at all. Used by both the file renderer and the auto-preamp so they never diverge.
pub fn written_band(band: &EqBandConfig) -> Option<EqBandConfig> {
    if !band.enabled || !band.gain_db.is_finite() || band.gain_db.abs() < 0.05 {
        return None;
    }
    let kind = match band.kind.as_str() {
        "LSC" => "LSC",
        "HSC" => "HSC",
        _ => "PK",
    };
    let freq = if band.freq_hz.is_finite() { band.freq_hz } else { 1000.0 };
    let q = if band.q.is_finite() { band.q } else { 1.0 };
    Some(EqBandConfig {
        kind: kind.to_string(),
        freq_hz: freq.clamp(20.0, 20000.0).round(),
        gain_db: (band.gain_db.clamp(-15.0, 15.0) * 100.0).round() / 100.0,
        q: (q.clamp(0.3, 12.0) * 100.0).round() / 100.0,
        enabled: true,
    })
}

/// Evaluates exact RBJ Audio EQ Cookbook magnitude gain (dB) of a single band at frequency `f_hz`
/// (`fs = 48000 Hz`), matching Equalizer APO `PK` / `LSC` / `HSC` biquads. Callers pass bands
/// normalized by [`written_band`].
pub fn eval_band_db_at(band: &EqBandConfig, f_hz: f64, fs: f64) -> f64 {
    if !band.enabled || band.gain_db.abs() < 0.01 {
        return 0.0;
    }
    let fc = (band.freq_hz as f64).clamp(15.0, fs * 0.48);
    let gain = band.gain_db as f64;
    let q = (band.q as f64).max(0.05);

    let w0 = 2.0 * PI * fc / fs;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);
    let a = 10.0_f64.powf(gain / 40.0);

    let (b0, b1, b2, a0, a1, a2) = match band.kind.as_str() {
        "LSC" => {
            let tsa = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + tsa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - tsa),
                (a + 1.0) + (a - 1.0) * cos_w0 + tsa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - tsa,
            )
        }
        "HSC" => {
            let tsa = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + tsa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - tsa),
                (a + 1.0) - (a - 1.0) * cos_w0 + tsa,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - tsa,
            )
        }
        _ => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
    };

    let w = 2.0 * PI * f_hz / fs;
    let cw = w.cos();
    let sw = w.sin();
    let c2w = (2.0 * w).cos();
    let s2w = (2.0 * w).sin();

    let num_re = b0 + b1 * cw + b2 * c2w;
    let num_im = -(b1 * sw + b2 * s2w);
    let den_re = a0 + a1 * cw + a2 * c2w;
    let den_im = -(a1 * sw + a2 * s2w);

    let num_sq = num_re * num_re + num_im * num_im;
    let den_sq = (den_re * den_re + den_im * den_im).max(1e-18);
    let mag_sq = (num_sq / den_sq).max(1e-12);
    10.0 * mag_sq.log10()
}

/// Computes compensating Preamp (dB, <= 0.0) from the actual peak of the summed EQ magnitude curve
/// across `20 Hz .. 20 kHz`, accurately accounting for adjacent band overlap.
pub fn compute_summed_auto_preamp_db(bands: &[EqBandConfig]) -> f32 {
    const BINS: usize = 160;
    const FS: f64 = 48000.0;
    /// Safety margin so rounding in Equalizer APO never leaves a fraction of a dB of clipping.
    const MARGIN_DB: f64 = 0.1;
    let f_min = 20.0_f64;
    let f_max = 20000.0_f64;
    let written: Vec<EqBandConfig> = bands.iter().filter_map(written_band).collect();
    if written.is_empty() {
        return 0.0;
    }
    let sum_at = |f: f64| -> f64 { written.iter().map(|b| eval_band_db_at(b, f, FS)).sum() };

    // Coarse log grid plus every band centre (narrow peaks can sit between grid points).
    let mut candidates: Vec<f64> = (0..BINS)
        .map(|i| f_min * (f_max / f_min).powf((i as f64) / ((BINS - 1) as f64)))
        .collect();
    candidates.extend(written.iter().map(|b| b.freq_hz as f64));
    let (mut best_f, mut best_db) = (f_min, f64::MIN);
    for f in candidates {
        let db = sum_at(f);
        if db > best_db {
            best_db = db;
            best_f = f;
        }
    }
    // Refine around the best point (± one grid step) for overlapping bands.
    let step = (f_max / f_min).powf(1.0 / ((BINS - 1) as f64));
    let (lo, hi) = ((best_f / step).max(f_min), (best_f * step).min(f_max));
    for i in 0..=64 {
        let f = lo * (hi / lo).powf(i as f64 / 64.0);
        best_db = best_db.max(sum_at(f));
    }

    if best_db <= 0.05 {
        0.0
    } else {
        -((best_db + MARGIN_DB) as f32).min(24.0)
    }
}

pub fn render_parametric_eq_lines(bands: &[EqBandConfig], auto_preamp: bool) -> Vec<String> {
    let active: Vec<EqBandConfig> = bands.iter().filter_map(written_band).collect();
    if active.is_empty() {
        return Vec::new();
    }

    let mut lines = Vec::new();
    if auto_preamp {
        let preamp = compute_summed_auto_preamp_db(bands);
        if preamp < -0.05 {
            // Round towards more attenuation so the written value never under-compensates.
            let preamp = (preamp * 100.0).floor() / 100.0;
            lines.push(format!("Preamp: {:.2} dB", preamp));
        }
    }
    for b in active {
        lines.push(format!(
            "Filter: ON {} Fc {} Hz Gain {:+.2} dB Q {:.2}",
            b.kind, b.freq_hz as i32, b.gain_db, b.q
        ));
    }
    lines
}

fn collect_preset_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                let lower = name.to_ascii_lowercase();
                if lower.ends_with(".txt") && lower != "config.txt" {
                    out.push(name.to_string());
                }
            }
        } else if p.is_dir() {
            let folder = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            if let Ok(sub) = fs::read_dir(&p) {
                for sub_entry in sub.flatten() {
                    let sp = sub_entry.path();
                    if sp.is_file() {
                        if let Some(sname) = sp.file_name().and_then(|s| s.to_str()) {
                            if sname.to_ascii_lowercase().ends_with(".txt") {
                                out.push(format!("{folder}/{sname}"));
                            }
                        }
                    }
                }
            }
        }
    }
    out.sort();
    out
}

pub fn extract_active_preset(raw: &str) -> Option<String> {
    let mut inside = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == BEGIN_MARKER {
            inside = true;
            continue;
        }
        if trimmed == END_MARKER {
            break;
        }
        if inside {
            if let Some(rest) = trimmed.strip_prefix("Include:") {
                let p = rest.trim();
                if !p.is_empty() {
                    return Some(p.to_string());
                }
            }
        }
    }
    None
}

pub fn update_eq_apo_block_with_eq(
    existing: &str,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
) -> String {
    let mut kept_lines: Vec<String> = Vec::new();
    let mut skipping = false;
    for line in existing.lines() {
        let t = line.trim();
        if t == BEGIN_MARKER {
            skipping = true;
            continue;
        }
        if t == END_MARKER {
            skipping = false;
            continue;
        }
        if !skipping {
            kept_lines.push(line.to_string());
        }
    }

    while kept_lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        kept_lines.pop();
    }

    let clean_preset = preset_rel.map(str::trim).filter(|s| !s.is_empty());
    let param_lines = render_parametric_eq_lines(bands, auto_preamp);

    if clean_preset.is_some() || !param_lines.is_empty() {
        if !kept_lines.is_empty() {
            kept_lines.push(String::new());
        }
        kept_lines.push(BEGIN_MARKER.to_string());
        // Reset any `Device:` / `Channel:` selector left by the user's own lines above (or by an
        // included preset), otherwise FlowMix's EQ would silently apply to one device/channel only.
        kept_lines.push("Device: all".to_string());
        kept_lines.push("Channel: all".to_string());
        if let Some(preset) = clean_preset {
            kept_lines.push(format!("Include: {preset}"));
            if !param_lines.is_empty() {
                kept_lines.push("Device: all".to_string());
                kept_lines.push("Channel: all".to_string());
            }
        }
        for l in param_lines {
            kept_lines.push(l);
        }
        kept_lines.push(END_MARKER.to_string());
    }

    let mut result = kept_lines.join("\n");
    if !result.is_empty() && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

#[cfg(test)]
pub fn update_eq_apo_block(existing: &str, preset_rel: Option<&str>) -> String {
    update_eq_apo_block_with_eq(existing, preset_rel, &[], true)
}

#[cfg(test)]
pub fn apply_eq_apo_preset_in_dir(
    config_dir: &Path,
    preset_rel: Option<&str>,
) -> Result<EqApoStatus, String> {
    apply_eq_apo_profile_in_dir(config_dir, preset_rel, &[], true, None)
}

pub fn apply_eq_apo_profile_in_dir(
    config_dir: &Path,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
    active_output_id: Option<&str>,
) -> Result<EqApoStatus, String> {
    let config_file = config_dir.join("config.txt");
    if !config_file.exists() {
        return Err("Equalizer APO config.txt not found".to_string());
    }
    if let Some(rel) = preset_rel.map(str::trim).filter(|s| !s.is_empty()) {
        if rel.contains("..") {
            return Err("Invalid EQ preset path".to_string());
        }
        let target = config_dir.join(rel);
        if !target.exists() {
            return Err(format!("Preset '{rel}' not found"));
        }
    }
    let existing = fs::read_to_string(&config_file)
        .map_err(|e| format!("Failed to read config.txt: {e}"))?;
    let next = update_eq_apo_block_with_eq(&existing, preset_rel, bands, auto_preamp);
    if next != existing {
        write_config_atomically(&config_file, &next)?;
    }
    Ok(probe_eq_apo_dir_for_device(config_dir, active_output_id))
}

/// Equalizer APO reloads `config.txt` as soon as it changes; a truncate-then-write would let it
/// read an empty or half-written file (audible dropout / wrong EQ). Write a sibling temp file and
/// swap it in with `ReplaceFileW` (keeps the original ACL, which matters when users were granted
/// write access to `config.txt` only). Falls back to an in-place write when the folder itself is
/// not writable.
fn write_config_atomically(config_file: &Path, contents: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        REPLACEFILE_IGNORE_MERGE_ERRORS,
    };

    let tmp = config_file.with_extension("txt.flowmix-tmp");
    let tmp_written = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(contents.as_bytes())?;
        f.sync_all()
    })();

    if tmp_written.is_ok() {
        let dst_w = to_wide_null(&config_file.to_string_lossy());
        let tmp_w = to_wide_null(&tmp.to_string_lossy());
        let replaced = unsafe {
            ReplaceFileW(
                PCWSTR(dst_w.as_ptr()),
                PCWSTR(tmp_w.as_ptr()),
                PCWSTR::null(),
                REPLACEFILE_IGNORE_MERGE_ERRORS,
                None,
                None,
            )
        };
        if replaced.is_ok() {
            return Ok(());
        }
        let moved = unsafe {
            MoveFileExW(
                PCWSTR(tmp_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved.is_ok() {
            return Ok(());
        }
        tracing::warn!("EQ: atomic replace of config.txt failed ({replaced:?}); writing in place");
        let _ = fs::remove_file(&tmp);
    }

    // In-place fallback: overwrite without truncating first (the file is never empty), then trim.
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).open(config_file)?;
        f.write_all(contents.as_bytes())?;
        f.set_len(contents.len() as u64)?;
        f.sync_all()
    })();
    res.map_err(|e| {
        format!(
            "Cannot write {}: {e}. Grant your user write access to this file or folder, \
             or open the Equalizer APO Configurator.",
            config_file.display()
        )
    })
}

/// Generation of the most recently *requested* EQ write. Requests are numbered while the config
/// store is locked, so the highest number always carries the newest bands.
static EQ_WRITE_REQUESTED: AtomicU64 = AtomicU64::new(0);
static EQ_WRITE_LOCK: parking_lot::Mutex<()> = parking_lot::const_mutex(());

/// Reserves a write generation; call while holding the config store lock.
pub fn next_write_generation() -> u64 {
    EQ_WRITE_REQUESTED.fetch_add(1, Ordering::AcqRel) + 1
}

/// Serialized, coalescing write: while a fader is dragged many requests queue up; only the newest
/// one touches the disk and older ones can never overwrite newer bands. Returns `Ok(None)` when
/// the request was superseded by a newer one.
pub fn apply_profile_if_latest(
    generation: u64,
    config_dir: &Path,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
    active_output_id: Option<&str>,
) -> Result<Option<EqApoStatus>, String> {
    let _guard = EQ_WRITE_LOCK.lock();
    if generation < EQ_WRITE_REQUESTED.load(Ordering::Acquire) {
        return Ok(None);
    }
    apply_eq_apo_profile_in_dir(config_dir, preset_rel, bands, auto_preamp, active_output_id)
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_apo_block_updates_and_removes_cleanly_preserving_user_rules() {
        let base = "Preamp: -4 dB\nFilter: ON PK Fc 1000 Hz Gain 2 dB Q 1.41\n";
        let with_inc = update_eq_apo_block(base, Some("presets/gaming_fps.txt"));
        assert!(with_inc.contains("Preamp: -4 dB"));
        assert!(with_inc.contains("Include: presets/gaming_fps.txt"));
        assert_eq!(
            extract_active_preset(&with_inc).as_deref(),
            Some("presets/gaming_fps.txt")
        );

        let replaced = update_eq_apo_block(&with_inc, Some("flat.txt"));
        assert_eq!(extract_active_preset(&replaced).as_deref(), Some("flat.txt"));
        assert_eq!(replaced.matches(BEGIN_MARKER).count(), 1);

        let removed = update_eq_apo_block(&replaced, None);
        assert!(removed.contains("Preamp: -4 dB"));
        assert!(!removed.contains(BEGIN_MARKER));
        assert_eq!(extract_active_preset(&removed), None);
    }

    #[test]
    fn eq_apo_probe_and_apply_roundtrip_on_temp_dir() {
        let tmp = std::env::temp_dir().join(format!(
            "flowmix-eqapo-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(tmp.join("presets")).unwrap();
        fs::write(tmp.join("config.txt"), "Preamp: -2 dB\n").unwrap();
        fs::write(tmp.join("presets").join("night.txt"), "Preamp: -6 dB\n").unwrap();

        let status = probe_eq_apo_dir(&tmp);
        assert!(status.installed);
        assert!(status.writable);
        assert!(status.presets.iter().any(|p| p == "presets/night.txt"));

        let applied = apply_eq_apo_preset_in_dir(&tmp, Some("presets/night.txt")).unwrap();
        assert_eq!(applied.active_preset.as_deref(), Some("presets/night.txt"));

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn summed_curve_auto_preamp_accounts_for_overlapping_adjacent_boosts() {
        let bands = vec![
            EqBandConfig {
                kind: "PK".to_string(),
                freq_hz: 1000.0,
                gain_db: 5.0,
                q: 1.0,
                enabled: true,
            },
            EqBandConfig {
                kind: "PK".to_string(),
                freq_hz: 1200.0,
                gain_db: 5.0,
                q: 1.0,
                enabled: true,
            },
        ];
        let preamp = compute_summed_auto_preamp_db(&bands);
        // Summed response of two adjacent +5 dB wide bands reaches ~+9.7 dB (< -5.0 dB)
        assert!(preamp < -8.0, "expected preamp < -8 dB, got {preamp}");

        let lines = render_parametric_eq_lines(&bands, true);
        assert!(lines[0].starts_with("Preamp: -"));
        assert!(lines[1].starts_with("Filter: ON PK Fc 1000 Hz Gain +5.00 dB"));
    }

    #[test]
    fn managed_block_resets_device_and_channel_selectors() {
        let user = "Device: Speakers Realtek\nChannel: L\nFilter: ON PK Fc 100 Hz Gain 3 dB Q 1\n";
        let bands = vec![EqBandConfig {
            kind: "PK".to_string(),
            freq_hz: 3000.0,
            gain_db: 4.0,
            q: 1.0,
            enabled: true,
        }];
        let out = update_eq_apo_block_with_eq(user, Some("presets/x.txt"), &bands, true);
        let block: Vec<&str> = out
            .lines()
            .skip_while(|l| l.trim() != BEGIN_MARKER)
            .collect();
        assert_eq!(block[1], "Device: all");
        assert_eq!(block[2], "Channel: all");
        assert_eq!(block[3], "Include: presets/x.txt");
        assert_eq!(block[4], "Device: all");
        assert_eq!(block[5], "Channel: all");
        assert!(block[6].starts_with("Preamp: -"));
        assert!(out.starts_with("Device: Speakers Realtek\nChannel: L\n"));
    }

    #[test]
    fn preamp_uses_written_values_and_catches_narrow_peaks() {
        // +20 dB is written as +15 dB: the preamp must compensate what Equalizer APO applies.
        let loud = vec![EqBandConfig {
            kind: "PK".to_string(),
            freq_hz: 1000.0,
            gain_db: 20.0,
            q: 1.0,
            enabled: true,
        }];
        let p = compute_summed_auto_preamp_db(&loud);
        assert!((-15.25..=-15.0).contains(&p), "preamp {p}");

        // A very narrow peak between grid points must still be fully compensated.
        let narrow = vec![EqBandConfig {
            kind: "PK".to_string(),
            freq_hz: 3333.0,
            gain_db: 9.0,
            q: 12.0,
            enabled: true,
        }];
        let p = compute_summed_auto_preamp_db(&narrow);
        assert!(p <= -9.0, "narrow peak preamp {p}");
    }

    #[test]
    fn atomic_write_replaces_content_and_leaves_no_temp_file() {
        let tmp = std::env::temp_dir().join(format!(
            "flowmix-eq-atomic-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let cfg = tmp.join("config.txt");
        fs::write(&cfg, "Preamp: -2 dB\nsome much longer original content line\n").unwrap();
        write_config_atomically(&cfg, "Preamp: -3 dB\n").unwrap();
        assert_eq!(fs::read_to_string(&cfg).unwrap(), "Preamp: -3 dB\n");
        assert!(!cfg.with_extension("txt.flowmix-tmp").exists());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn stale_eq_write_generation_is_skipped() {
        let tmp = std::env::temp_dir().join(format!(
            "flowmix-eq-gen-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("config.txt"), "").unwrap();
        let old = next_write_generation();
        let new = next_write_generation();
        assert!(apply_profile_if_latest(old, &tmp, None, &[], true, None)
            .unwrap()
            .is_none());
        assert!(apply_profile_if_latest(new, &tmp, None, &[], true, None)
            .unwrap()
            .is_some());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn is_valid_pe_installer_accepts_large_mz_and_rejects_html_or_tiny() {
        let tmp = std::env::temp_dir().join(format!(
            "flowmix-pe-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();

        let tiny = tmp.join("tiny.exe");
        fs::write(&tiny, b"MZtiny").unwrap();
        assert!(!is_valid_pe_installer(&tiny));

        let html = tmp.join("redirect.exe");
        let mut html_bytes = b"<!DOCTYPE html>".to_vec();
        html_bytes.resize(600_000, b' ');
        fs::write(&html, &html_bytes).unwrap();
        assert!(!is_valid_pe_installer(&html));

        let valid = tmp.join("valid.exe");
        let mut mz_bytes = b"MZ\x90\x00".to_vec();
        mz_bytes.resize(600_000, 0u8);
        fs::write(&valid, &mz_bytes).unwrap();
        assert!(is_valid_pe_installer(&valid));

        let _ = fs::remove_dir_all(tmp);
    }
}
