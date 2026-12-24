use crate::models::{EqApoStatus, EqBandConfig, HeadphoneCorrection};
use serde::Serialize;
use std::f64::consts::PI;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const BEGIN_MARKER: &str = "# --- BEGIN FLOWMIX MANAGED EQ ---";
const END_MARKER: &str = "# --- END FLOWMIX MANAGED EQ ---";
const ADDED_EOL: &str = "# FlowMix added the preceding line break";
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

/// APO matches the braced endpoint GUID, not the full MMDevice render ID.
pub fn endpoint_guid(id: &str) -> Option<&str> {
    let guid = id.strip_prefix("{0.0.0.00000000}.").unwrap_or(id);
    let hex = guid.strip_prefix('{')?.strip_suffix('}')?;
    let valid = hex.bytes().enumerate().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => c == b'-',
        _ => c.is_ascii_hexdigit(),
    });
    (hex.len() == 36 && valid).then_some(guid)
}

/// Inspects `HKLM\SOFTWARE\EqualizerAPO\Child APOs` to see whether Equalizer APO
/// is configured on the currently selected Windows output endpoint GUID.
pub fn check_equalizer_apo_device_enabled(active_output_id: Option<&str>) -> Option<bool> {
    let guid_suffix = endpoint_guid(active_output_id?)?.to_ascii_lowercase();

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
            ..Default::default()
        };
    }

    let writable = fs::OpenOptions::new().append(true).open(&config_file).is_ok();
    let presets = collect_preset_files(config_dir);
    let raw = fs::read_to_string(&config_file).unwrap_or_default();
    let active_preset = extract_active_preset(&raw);
    let (preamp_db, correction_written) = managed_levels(&raw, active_output_id);
    let active_device_apo_enabled = check_equalizer_apo_device_enabled(active_output_id);

    EqApoStatus {
        installed: true,
        writable,
        config_path: config_file.to_string_lossy().to_string(),
        presets,
        active_preset,
        active_device_apo_enabled,
        preamp_db,
        correction_written,
        error: if writable {
            None
        } else {
            Some(
                "config.txt is read-only; grant Users write permission or run FlowMix as Admin"
                    .to_string(),
            )
        },
        ..Default::default()
    }
}

/// Report the exact saved value to the graph instead of estimating it in JavaScript.
/// Do not count the user's own Preamp directives or the contents of an Include.
fn managed_levels(raw: &str, output: Option<&str>) -> (Option<f32>, bool) {
    let body = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let Ok(range) = managed_range(body) else { return (None, false) };
    if range.is_empty() { return (None, false) }
    let target = output.and_then(endpoint_guid);
    let (mut selected, mut correction, mut db) = (true, false, 0.0_f32);
    for line in body[range].lines() {
        if let Some(id) = line.strip_prefix("Device: ") {
            let is_target = target.is_some_and(|t| t.eq_ignore_ascii_case(id));
            selected = id == "all" || is_target;
            correction |= is_target;
        } else if selected {
            if let Some(value) = line.strip_prefix("Preamp: ").and_then(|s| s.strip_suffix(" dB")) {
                db += value.parse::<f32>().unwrap_or(0.0);
            }
        }
    }
    (db.is_finite().then_some(db), correction)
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

/// RBJ magnitude in bilinear-transform coordinates. Sampling log(tan(pi*f/fs))
/// resolves high-Q resonances near Nyquist as well as those at low frequencies.
struct Response {
    center: f64,
    a: f64,
    q: f64,
    shelf: i8,
}

impl Response {
    fn new(b: &EqBandConfig) -> Self {
        Self {
            center: (PI * b.freq_hz as f64 / 48000.0).tan(),
            a: 10.0_f64.powf(b.gain_db as f64 / 40.0),
            q: b.q as f64,
            shelf: match b.kind.as_str() {
                "LSC" => -1,
                "HSC" => 1,
                _ => 0,
            },
        }
    }

    fn db(&self, t: f64) -> f64 {
        let a = self.a;
        // A high shelf is a low shelf with inverted frequency ratio.
        let x = if self.shelf == 1 { self.center / t } else { t / self.center };
        if x.is_infinite() {
            return 0.0;
        }
        let x2 = x * x;
        let d = (x / self.q).powi(2);
        let power = if self.shelf == 0 {
            let r = (1.0 - x2).powi(2);
            (r + d * a * a) / (r + d / (a * a))
        } else {
            a * a * ((a - x2).powi(2) + a * d) / ((1.0 - a * x2).powi(2) + a * d)
        };
        10.0 * power.log10()
    }
}

/// For validated, unrounded import bands (or their union with written manual
/// bands). Never cap the result: an import below -48 dB must be rejected.
pub fn correction_preamp_db(bands: &[EqBandConfig]) -> f32 {
    let curves: Vec<_> = bands
        .iter()
        .filter(|b| b.enabled && b.gain_db != 0.0)
        .map(Response::new)
        .collect();
    if curves.is_empty() {
        return 0.0;
    }
    let sum = |t: f64| curves.iter().map(|c| c.db(t)).sum::<f64>();
    let mut peak = sum(0.0).max(sum(f64::INFINITY));
    let mut grid: Vec<_> = (-1792..=1792).map(|i| i as f64 / 128.0).collect();
    for c in &curves {
        let center = c.center.ln();
        grid.push(center);
        if c.shelf != 0 {
            grid.push(center + c.shelf as f64 * c.a.ln() / 2.0);
        }
    }
    grid.sort_unstable_by(f64::total_cmp);
    grid.dedup();
    let values: Vec<_> = grid.iter().map(|x| sum(x.exp())).collect();
    // Refine every local maximum: the tallest sampled point need not be
    // adjacent to the tallest true peak when narrow filters overlap.
    for (i, v) in values.windows(3).enumerate() {
        peak = peak.max(v[1]);
        if v[1] <= v[0] || v[1] < v[2] || v[1] <= 0.0 || v[1] - v[0].min(v[2]) < 1e-10 {
            continue;
        }
        let (mut lo, mut hi) = (grid[i], grid[i + 2]);
        for _ in 0..16 {
            let third = (hi - lo) / 3.0;
            let left = sum((lo + third).exp());
            let right = sum((hi - third).exp());
            peak = peak.max(left).max(right);
            if left < right {
                lo += third;
            } else {
                hi -= third;
            }
        }
    }
    if peak <= 1e-8 {
        0.0
    } else {
        -((peak + 0.1) as f32)
    }
}

fn global_preamp_cents(bands: &[EqBandConfig], auto_preamp: bool) -> i32 {
    if auto_preamp {
        (compute_summed_auto_preamp_db(bands) * 100.0).floor() as i32
    } else {
        0
    }
}

#[cfg(test)]
pub fn render_parametric_eq_lines(bands: &[EqBandConfig], auto_preamp: bool) -> Vec<String> {
    manual_lines(bands, global_preamp_cents(bands, auto_preamp))
}

fn manual_lines(bands: &[EqBandConfig], preamp_cents: i32) -> Vec<String> {
    let active: Vec<EqBandConfig> = bands.iter().filter_map(written_band).collect();
    if active.is_empty() {
        return Vec::new();
    }

    let mut lines = Vec::new();
    if preamp_cents != 0 {
        lines.push(format!("Preamp: {:.2} dB", preamp_cents as f64 / 100.0));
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
    for line in raw.trim_start_matches('\u{feff}').lines() {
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

fn checked_preset(preset: Option<&str>) -> Result<Option<&str>, String> {
    let Some(rel) = preset.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if rel.chars().any(|c| c.is_control() || matches!(c, '`' | ':' | ';' | '\u{2028}' | '\u{2029}'))
        || rel.split(['/', '\\']).any(|part| {
            part.is_empty() || part.trim() != part || part.ends_with('.')
        })
        || !rel.to_ascii_lowercase().ends_with(".txt")
        || rel.eq_ignore_ascii_case("config.txt")
    {
        return Err("Invalid EQ preset path".into());
    }
    Ok(Some(rel))
}

// Keep offsets into the original UTF-8 string so editing a block never
// normalizes unrelated whitespace, line endings, or a leading BOM.
fn managed_range(body: &str) -> Result<std::ops::Range<usize>, String> {
    let mut start = None;
    let mut end = None;
    let mut offset = 0;
    let error = "Damaged or duplicate FlowMix EQ markers in config.txt";
    for line in body.split_inclusive('\n') {
        match line.trim() {
            BEGIN_MARKER if start.is_none() => start = Some(offset),
            END_MARKER if start.is_some() && end.is_none() => end = Some(offset + line.len()),
            s if s.starts_with("# --- BEGIN FLOWMIX MANAGED EQ")
                || s.starts_with("# --- END FLOWMIX MANAGED EQ") => return Err(error.into()),
            _ => {}
        }
        offset += line.len();
    }
    match (start, end) {
        (None, None) => Ok(offset..offset),
        (Some(a), Some(b)) => Ok(a..b),
        _ => Err(error.into()),
    }
}

fn correction_lines(
    correction: &HeadphoneCorrection,
    active_output_id: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
    global_cents: i32,
) -> Result<Vec<String>, String> {
    let guid = active_output_id
        .and_then(endpoint_guid)
        .ok_or("Invalid AutoEq output GUID")?;
    if !correction.is_valid() {
        return Err("Invalid headphone correction".into());
    }
    let mut total = correction.preamp_db;
    if auto_preamp {
        let mut combined: Vec<_> = bands.iter().filter_map(written_band).collect();
        combined.extend(correction.bands.iter().filter(|b| b.enabled).cloned());
        total = total.min(correction_preamp_db(&combined));
    }
    // APO adds preamps. Only compensate attenuation actually written above.
    // Treat f32 noise around an exact hundredth as that hundredth.
    let cents = total.min(0.0) * 100.0;
    let total_cents = if (cents - cents.round()).abs() < 0.0005 {
        cents.round()
    } else {
        cents.floor()
    };
    let delta = total_cents as i32 - global_cents;
    let mut lines = vec![format!("Device: {guid}"), "Channel: all".into()];
    if delta != 0 {
        lines.push(format!("Preamp: {:.2} dB", delta as f64 / 100.0));
    }
    for b in correction.bands.iter().filter(|b| b.enabled) {
        if !matches!(b.kind.as_str(), "PK" | "LSC" | "HSC") {
            return Err("Invalid AutoEq filter type".into());
        }
        lines.push(format!(
            "Filter: ON {} Fc {} Hz Gain {:+} dB Q {}",
            b.kind, b.freq_hz, b.gain_db, b.q
        ));
    }
    lines.push("Device: all".into());
    lines.push("Channel: all".into());
    Ok(lines)
}

fn updated_config(
    existing: &str,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
    active_output_id: Option<&str>,
    correction: Option<&HeadphoneCorrection>,
) -> Result<String, String> {
    let body = existing.strip_prefix('\u{feff}').unwrap_or(existing);
    let range = managed_range(body)?;
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let preset = checked_preset(preset_rel)?;
    let global = global_preamp_cents(bands, auto_preamp);
    let manual = manual_lines(bands, global);
    let mut lines = Vec::new();
    if preset.is_some() || !manual.is_empty() {
        lines.push("Device: all".into());
        lines.push("Channel: all".into());
        if let Some(rel) = preset {
            lines.push(format!("Include: {rel}"));
            if !manual.is_empty() {
                lines.push("Device: all".into());
                lines.push("Channel: all".into());
            }
        }
        lines.extend(manual);
    }
    if let Some(c) = correction.filter(|c| c.enabled) {
        lines.extend(correction_lines(c, active_output_id, bands, auto_preamp, global)?);
    }
    let mut result = existing[..existing.len() - body.len() + range.start].to_owned();
    let added_eol = body[range.clone()].lines().nth(1) == Some(ADDED_EOL);
    if !lines.is_empty() {
        let needs_eol = range.start > 0 && !result.ends_with('\n');
        if needs_eol {
            result.push_str(newline);
        }
        if needs_eol || added_eol {
            lines.insert(0, ADDED_EOL.to_owned());
        }
        result.push_str(BEGIN_MARKER);
        result.push_str(newline);
        result.push_str(&lines.join(newline));
        result.push_str(newline);
        result.push_str(END_MARKER);
        result.push_str(newline);
    } else if added_eol && range.end == body.len() && result.ends_with('\n') {
        result.pop();
        if result.ends_with('\r') {
            result.pop();
        }
    }
    result.push_str(&body[range.end..]);
    Ok(result)
}

#[cfg(test)]
pub fn update_eq_apo_block_with_eq(
    existing: &str,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
) -> String {
    updated_config(existing, preset_rel, bands, auto_preamp, None, None)
        .unwrap_or_else(|_| existing.to_owned())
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

#[cfg(test)]
pub fn apply_eq_apo_profile_in_dir(
    config_dir: &Path,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
    active_output_id: Option<&str>,
) -> Result<EqApoStatus, String> {
    apply_in_dir(config_dir, preset_rel, bands, auto_preamp, active_output_id, None)
}

fn apply_in_dir(
    config_dir: &Path,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
    active_output_id: Option<&str>,
    correction: Option<&HeadphoneCorrection>,
) -> Result<EqApoStatus, String> {
    let (existing, next) = proposed_config(config_dir, preset_rel, bands, auto_preamp, active_output_id, correction)?;
    if next != existing {
        write_config_atomically(&config_dir.join("config.txt"), &next)?;
    }
    Ok(probe_eq_apo_dir_for_device(config_dir, active_output_id))
}

fn proposed_config(
    config_dir: &Path,
    preset_rel: Option<&str>,
    bands: &[EqBandConfig],
    auto_preamp: bool,
    active_output_id: Option<&str>,
    correction: Option<&HeadphoneCorrection>,
) -> Result<(String, String), String> {
    let config_file = config_dir.join("config.txt");
    if !config_file.is_file() {
        return Err("Equalizer APO config.txt not found".to_string());
    }
    if let Some(rel) = checked_preset(preset_rel)? {
        let root = config_dir.canonicalize().map_err(|e| e.to_string())?;
        let target = config_dir.join(rel).canonicalize()
            .map_err(|e| format!("Cannot open EQ preset '{rel}': {e}"))?;
        if !target.is_file() || !target.starts_with(root)
            || target == config_file.canonicalize().map_err(|e| e.to_string())?
        {
            return Err("Invalid EQ preset path".into());
        }
    }
    let existing = fs::read_to_string(&config_file)
        .map_err(|e| format!("Failed to read config.txt: {e}"))?;
    let next = updated_config(&existing, preset_rel, bands, auto_preamp, active_output_id, correction)?;
    Ok((existing, next))
}

// Commit the new EQ block before committing settings. On any failure restore exactly
// the previous file, but only if it still contains our write (do not overwrite a concurrent edit).
fn commit_eq_file<T>(
    existing: &str,
    next: &str,
    mut read: impl FnMut() -> Result<String, String>,
    mut write: impl FnMut(&str) -> Result<(), String>,
    commit: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if read()? != existing { return Err("Equalizer APO config changed; retry".into()); }
    let changed = next != existing;
    let result = (|| {
        if changed { write(next)?; }
        if read()? != next { return Err("Equalizer APO write could not be verified".into()); }
        commit()
    })();
    match result {
        Ok(value) => Ok(value),
        Err(error) if changed => {
            let rollback = (|| {
                let actual = read()?;
                if actual == existing { return Ok(()); }
                if actual != next {
                    return Err("config.txt changed outside this operation; it was not overwritten".to_string());
                }
                write(existing)?;
                if read()? != existing { return Err("could not verify restored config.txt".into()); }
                Ok(())
            })();
            match rollback {
                Ok(()) => Err(error),
                Err(rollback) => Err(format!("{error}; Equalizer APO rollback not confirmed: {rollback}")),
            }
        }
        Err(error) => Err(error),
    }
}

/// Explicit per-device correction edits are a transaction. No in-place write is allowed:
/// on a failure the old audible correction and old saved settings remain the default.
pub(crate) struct CorrectionTransaction<'a> {
    pub generation: u64,
    pub config_dir: &'a Path,
    pub preset_rel: Option<&'a str>,
    pub bands: &'a [EqBandConfig],
    pub auto_preamp: bool,
    pub active_output_id: Option<&'a str>,
    pub correction: Option<&'a HeadphoneCorrection>,
    pub require_attached: bool,
}

pub(crate) fn apply_correction_transaction(
    request: CorrectionTransaction<'_>,
    save_settings: impl FnOnce() -> Result<(), String>,
) -> Result<EqApoStatus, String> {
    let CorrectionTransaction { generation, config_dir, preset_rel, bands, auto_preamp,
        active_output_id, correction, require_attached } = request;
    let _guard = EQ_WRITE_LOCK.lock();
    if generation != EQ_WRITE_REQUESTED.load(Ordering::Acquire) {
        return Err("Equalizer APO update superseded; retry".into());
    }
    let file = config_dir.join("config.txt");
    if require_attached && check_equalizer_apo_device_enabled(active_output_id) == Some(false) {
        return Err("Equalizer APO is not attached to this output".into());
    }
    let (existing, next) = proposed_config(config_dir, preset_rel, bands, auto_preamp, active_output_id, correction)?;
    commit_eq_file(
        &existing, &next,
        || fs::read_to_string(&file).map_err(|e| format!("Cannot read config.txt: {e}")),
        |data| write_config_with_policy(&file, data, false),
        || {
            let status = probe_eq_apo_dir_for_device(config_dir, active_output_id);
            if let Some(error) = &status.error { return Err(error.clone()); }
            if !status.installed || status.correction_written != correction.is_some() {
                return Err("Equalizer APO correction write was not confirmed".into());
            }
            if require_attached && status.active_device_apo_enabled == Some(false) {
                return Err("Equalizer APO is not attached to this output".into());
            }
            save_settings()?;
            Ok(status)
        },
    )
}

/// Equalizer APO reloads `config.txt` as soon as it changes; a truncate-then-write would let it
/// read an empty or half-written file (audible dropout / wrong EQ). Write a sibling temp file and
/// swap it in with `ReplaceFileW` (keeps the original ACL, which matters when users were granted
/// write access to `config.txt` only). Falls back to an in-place write when the folder itself is
/// not writable.
fn write_config_atomically(config_file: &Path, contents: &str) -> Result<(), String> {
    write_config_with_policy(config_file, contents, true)
}

fn write_config_with_policy(config_file: &Path, contents: &str, allow_in_place: bool) -> Result<(), String> {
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
        tracing::warn!("EQ: atomic replace of config.txt failed ({replaced:?})");
    }
    let _ = fs::remove_file(&tmp);
    if !allow_in_place {
        return Err("Cannot atomically replace Equalizer APO config.txt; settings not committed".into());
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
    correction: Option<&HeadphoneCorrection>,
) -> Result<Option<EqApoStatus>, String> {
    let _guard = EQ_WRITE_LOCK.lock();
    if generation < EQ_WRITE_REQUESTED.load(Ordering::Acquire) {
        return Ok(None);
    }
    apply_in_dir(config_dir, preset_rel, bands, auto_preamp, active_output_id, correction)
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID_A: &str = "{12345678-90AB-cdef-1234-567890abcdef}";
    const GUID_B: &str = "{87654321-4321-4321-4321-0987654321ab}";

    fn band(kind: &str, freq_hz: f32, gain_db: f32, q: f32) -> EqBandConfig {
        EqBandConfig { kind: kind.into(), freq_hz, gain_db, q, enabled: true }
    }

    fn correction() -> HeadphoneCorrection {
        HeadphoneCorrection {
            model: "Test headphones".into(),
            source: "AutoEq".into(),
            preamp_db: -5.25,
            bands: vec![band("PK", 1000.0, -4.0, 1.0)],
            enabled: true,
        }
    }

    fn preamps(text: &str) -> Vec<i32> {
        text.lines().filter_map(|l| {
            let db = l.strip_prefix("Preamp: ")?.strip_suffix(" dB")?;
            Some((db.parse::<f64>().unwrap() * 100.0).round() as i32)
        }).collect()
    }

    #[test]
    fn only_braced_guids_and_render_endpoints_are_accepted() {
        assert_eq!(endpoint_guid(GUID_A), Some(GUID_A));
        assert_eq!(endpoint_guid(&format!("{{0.0.0.00000000}}.{GUID_A}")), Some(GUID_A));
        for bad in ["", &GUID_A[1..37], &format!(" {GUID_A}"), &format!("{GUID_A}\n"),
            &format!("{{0.0.1.00000000}}.{GUID_A}"), &format!("foo.{GUID_A}"),
            &format!("{GUID_A}; all"), &GUID_A.replace('-', "0"), &GUID_A.replace('A', "G")] {
            assert_eq!(endpoint_guid(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn correction_moves_between_outputs_and_leaves_global_rules_unchanged() {
        let mut c = correction();
        let manual = [band("PK", 1000.0, 4.0, 1.0)];
        let base = "\u{feff}Channel: L  \r\n\r\n";
        let preset = Some("presets/music.txt");
        let global = updated_config(base, preset, &manual, true, None, None).unwrap();
        let id = format!("{{0.0.0.00000000}}.{GUID_A}");
        let a = updated_config(base, preset, &manual, true, Some(&id), Some(&c)).unwrap();
        assert!(a.starts_with(global.split(END_MARKER).next().unwrap()));
        assert!(a.contains(&format!("Device: {GUID_A}\r\nChannel: all\r\n")));
        assert!(a.ends_with(&format!("Device: all\r\nChannel: all\r\n{END_MARKER}\r\n")));
        assert!(!a.replace("\r\n", "").contains('\n'));
        assert_eq!(preamps(&a).iter().sum::<i32>(), -525);
        assert_eq!(managed_levels(&a, Some(&id)), (Some(-5.25), true));
        assert_eq!(managed_levels(&a, Some(GUID_B)), managed_levels(&global, Some(GUID_B)));
        assert_eq!(managed_levels("Preamp: -6 dB\n", Some(&id)), (None, false));
        let b = updated_config(&a, preset, &manual, true, Some(GUID_B), Some(&c)).unwrap();
        assert_eq!(b, a.replace(GUID_A, GUID_B));
        assert_eq!(b, updated_config(&b, preset, &manual, true, Some(GUID_B), Some(&c)).unwrap());
        c.enabled = false;
        assert_eq!(updated_config(&b, preset, &manual, true, None, Some(&c)).unwrap(), global);
        assert_eq!(updated_config(&b, None, &[], true, None, None).unwrap(), base);
    }

    #[test]
    fn correction_only_preserves_raw_shelves_q_and_all_32_filters() {
        let mut c = correction();
        c.preamp_db = -48.0;
        c.bands = vec![band("LSC", 10.0, 24.0, 0.1), band("HSC", 22000.0, -24.0, 20.0)];
        c.bands.extend(vec![band("PK", 1234.567, 0.012, 0.7041); 30]);
        let out = updated_config("", None, &[], false, Some(GUID_A), Some(&c)).unwrap();
        assert!(out.starts_with(&format!("{BEGIN_MARKER}\nDevice: {GUID_A}\nChannel: all\n")));
        assert!(out.contains("LSC Fc 10 Hz Gain +24 dB Q 0.1"));
        assert!(out.contains("HSC Fc 22000 Hz Gain -24 dB Q 20"));
        assert_eq!(out.matches("PK Fc 1234.567 Hz Gain +0.012 dB Q 0.7041").count(), 30);
        assert_eq!(preamps(&out), [-4800]);
        assert_eq!(updated_config(&out, None, &[], false, None, None).unwrap(), "");
    }

    #[test]
    fn correction_delta_compensates_only_written_global_attenuation() {
        let mut c = correction();
        c.preamp_db = -1.23;
        c.bands = vec![band("PK", 1000.0, -15.0, 1.0)];
        let manual = [band("PK", 1000.4, 20.0, 1.001)]; // written as 1000 / +15 / Q 1
        let render = |c: &HeadphoneCorrection, auto| {
            preamps(&updated_config("", None, &manual, auto, Some(GUID_A), Some(c)).unwrap())
        };
        let gains = render(&c, true);
        assert!(gains[0] < 0 && gains[1] > 0);
        assert_eq!(gains.iter().sum::<i32>(), -123);
        c.bands = vec![band("PK", 1000.0, 24.0, 20.0); 2];
        assert_eq!(render(&c, false), [-123]);
        assert_eq!(render(&c, true).iter().sum::<i32>(), -6310);
    }

    #[test]
    fn imported_peaks_and_shelf_resonances_are_not_clamped() {
        let narrow = band("PK", 21987.125, 24.0, 20.0);
        assert!((correction_preamp_db(&[narrow.clone(), narrow]) + 48.1).abs() < 0.001);
        let pair = [band("PK", 21990.0, 24.0, 20.0), band("PK", 22000.0, 24.0, 20.0)];
        assert!((correction_preamp_db(&pair) + 46.80615).abs() < 0.001);
        for b in [band("LSC", 10.0, 8.0, 0.7), band("HSC", 22000.0, 8.0, 0.7)] {
            assert!((correction_preamp_db(&[b]) + 8.1).abs() < 0.001);
        }
        for b in [band("LSC", 33.0, 12.0, 20.0), band("HSC", 21999.0, 12.0, 20.0)] {
            let pre = correction_preamp_db(std::slice::from_ref(&b));
            assert!(pre < -30.0);
            let response = Response::new(&b);
            for f in [10.0, 23.4, 1000.0, 21990.0, 22555.0, 23999.0] {
                let reference = eval_band_db_at(&b, f, 48000.0);
                assert!((response.db((PI * f / 48000.0).tan()) - reference).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn editing_preserves_user_bytes_and_marker_position() {
        for base in ["\u{feff}", "\u{feff}# user", "a\r\nb  ", "line\n \n\n"] {
            let once = update_eq_apo_block(base, Some("x.txt"));
            assert_eq!(extract_active_preset(&once).as_deref(), Some("x.txt"));
            assert_eq!(update_eq_apo_block(&once, Some("x.txt")), once);
            assert_eq!(update_eq_apo_block(&once, None), base);
        }
        let base = format!("\u{feff}{BEGIN_MARKER}\r\n{END_MARKER}\r\n# user\n  ");
        let out = update_eq_apo_block(&base, Some("x.txt"));
        assert!(out.ends_with("\r\n# user\n  "));
        assert_eq!(update_eq_apo_block(&out, None), "\u{feff}# user\n  ");
    }

    #[test]
    fn damaged_markers_invalid_guid_and_unsafe_includes_never_write() {
        let tmp = std::env::temp_dir().join(format!("flowmix-eq-invalid-{}", std::process::id()));
        fs::create_dir(&tmp).unwrap();
        let cfg = tmp.join("config.txt");
        let pair = format!("{BEGIN_MARKER}\n{END_MARKER}\n");
        for raw in [format!("{BEGIN_MARKER}\nuser"), END_MARKER.to_owned(),
            format!("{BEGIN_MARKER}\n{pair}"), pair.repeat(2), format!("{END_MARKER}\n{pair}")] {
            fs::write(&cfg, &raw).unwrap();
            assert!(apply_in_dir(&tmp, None, &[], true, None, None).is_err());
            assert_eq!(fs::read_to_string(&cfg).unwrap(), raw);
        }
        fs::write(&cfg, &pair).unwrap();
        for id in [None, Some("all"), Some("bad\nDevice: all")] {
            assert!(apply_in_dir(&tmp, None, &[], true, id, Some(&correction())).is_err());
        }
        let mut bad = correction();
        bad.bands[0].kind = "PK\nDevice: all".into();
        assert!(apply_in_dir(&tmp, None, &[], true, Some(GUID_A), Some(&bad)).is_err());
        for rel in ["../a.txt", "..\\a.txt", "C:\\a.txt", "\\a.txt", "config.txt",
            "a\r\nDevice: all\nx.txt", "`deviceName`.txt", "a.txt:stream.txt", "a\0.txt"] {
            assert!(checked_preset(Some(rel)).is_err(), "{rel:?}");
        }
        assert_eq!(fs::read_to_string(&cfg).unwrap(), pair);
        fs::remove_dir_all(tmp).unwrap();
    }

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
    fn correction_transaction_rolls_back_after_failed_settings_save_or_apowrite() {
        use std::cell::{Cell, RefCell};
        let raw = "# user rule\nold managed correction\n";
        let next = "# user rule\nnew managed correction\n";
        let body = RefCell::new(raw.to_owned());
        let saved = Cell::new(false);
        let read = || Ok(body.borrow().clone());
        let write = |data: &str| { *body.borrow_mut() = data.to_owned(); Ok(()) };
        let res = commit_eq_file(raw, next, read, write, || {
            Err::<(), _>("settings write failed".into())
        });
        assert!(res.is_err());
        assert_eq!(&*body.borrow(), raw);
        let res = commit_eq_file(raw, next, read, |_| Err("APO write denied".into()), || {
            saved.set(true); Ok(())
        });
        assert!(res.is_err());
        assert!(!saved.get());
        assert_eq!(&*body.borrow(), raw);
        commit_eq_file(raw, next, read, write, || { saved.set(true); Ok(()) }).unwrap();
        assert_eq!(&*body.borrow(), next);
        assert!(saved.get());
    }

    #[test]
    fn correction_transaction_does_not_overwrite_an_external_edit() {
        use std::cell::RefCell;
        let body = RefCell::new("old".to_owned());
        let err = commit_eq_file("old", "new", || Ok(body.borrow().clone()),
            |data| { *body.borrow_mut() = data.to_owned(); Ok(()) },
            || { *body.borrow_mut() = "user changed".into(); Err::<(), _>("save failed".into()) }
        ).unwrap_err();
        assert!(err.contains("rollback not confirmed"));
        assert_eq!(&*body.borrow(), "user changed");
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
        let c = correction();
        assert!(apply_profile_if_latest(old, &tmp, None, &[], true, None, Some(&c))
            .unwrap()
            .is_none());
        assert!(apply_profile_if_latest(new, &tmp, None, &[], true, Some(GUID_A), Some(&c))
            .unwrap()
            .is_some());
        assert!(apply_profile_if_latest(old, &tmp, None, &[], true, None, None)
            .unwrap().is_none());
        assert!(fs::read_to_string(tmp.join("config.txt")).unwrap().contains(GUID_A));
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
