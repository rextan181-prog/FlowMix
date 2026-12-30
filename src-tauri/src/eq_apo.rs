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
    if body[range.clone()].lines().any(|s| s == INDEPENDENT_MARKER) {
        // A per-device manual layer also has a Device selector. Only an exact
        // independent receipt can establish that a correction was written.
        return (None, false);
    }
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
#[cfg(test)]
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

/// Automatic attenuation for the exact rounded manual filters written to APO.
/// The backend uses a rate-independent upper bound, not a 48 kHz-only preview.
pub fn compute_summed_auto_preamp_db(bands: &[EqBandConfig]) -> f32 {
    let written: Vec<_> = bands.iter().filter_map(written_band).collect();
    rate_robust_auto_preamp_db(&written)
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
        // A high shelf is a low shelf with inverted frequency ratio.
        let x = if self.shelf == 1 { self.center / t } else { t / self.center };
        self.db_ratio(x)
    }

    fn db_ratio(&self, x: f64) -> f64 {
        let a = self.a;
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

/// Rate-independent conservative upper bound for a cascade of valid RBJ filters.
/// The filter centres must be below Nyquist (otherwise actual APO behavior is
/// unverified). For 0 < f < Fc, tan(pi*f/fs)/tan(pi*Fc/fs) lies in [0,f/Fc];
/// for f > Fc it lies in [f/Fc,infinity]. These inequalities follow from the
/// monotone tan(x)/x on (0,pi/2). Tighten the other endpoint with the minimum
/// valid Nyquist (highest active centre): tan(a*x)/tan(b*x) is monotonic on
/// their common valid interval because y/sin(y) increases on (0,pi).
/// Bound each response on those intervals rather
/// than silently assuming one sample rate. Include all band centres and bound
/// whole log-frequency bins, not just samples, so narrow between-bin peaks
/// cannot escape. A negative PK contributes at most zero; shelves can overshoot
/// in either direction, so their analytic stationary points must be included.
/// Exactly reciprocal pairs cancel at every valid sample rate; remove these
/// only from the headroom calculation, never from the written filter list.
/// Independently bounded overlapping filters can produce extra attenuation,
/// especially when an unrelated cut would mask a boost at only some rates.
/// The verified written gain, not the graph's 48 kHz preview, is authoritative.
pub fn rate_robust_auto_preamp_db(bands: &[EqBandConfig]) -> f32 {
    let active: Vec<_> = bands.iter().filter(|b| b.enabled && b.gain_db != 0.0).collect();
    let mut cancelled = vec![false; active.len()];
    for (i, b) in active.iter().enumerate() {
        if cancelled[i] { continue; }
        if let Some(j) = ((i + 1)..active.len()).find(|&j| {
            !cancelled[j] && b.kind == active[j].kind && b.freq_hz == active[j].freq_hz
                && b.q == active[j].q && b.gain_db == -active[j].gain_db
        }) {
            cancelled[i] = true;
            cancelled[j] = true;
        }
    }
    let curves: Vec<_> = active.iter().enumerate().filter(|(i, _)| !cancelled[*i])
        .map(|(_, b)| (b.freq_hz as f64, Response::new(b))).collect();
    if curves.is_empty() { return 0.0; }

    // For positive PKs and shelf filters, bound a ratio interval analytically.
    // Squared ratio y=x^2: the shelf derivative is proportional to
    // b*y^2 + 2*(1+a^2)*y + b, where b=a*(1/q^2-2).
    fn interval_peak(curve: &Response, lo: f64, hi: f64) -> f64 {
        let mut peak = curve.db_ratio(lo).max(curve.db_ratio(hi));
        if curve.shelf == 0 {
            if lo <= 1.0 && hi >= 1.0 { peak = peak.max(curve.db_ratio(1.0)); }
        } else {
            let a = curve.a;
            let b = a * (1.0 / (curve.q * curve.q) - 2.0);
            let s = 1.0 + a * a;
            let disc = s * s - b * b;
            if b < 0.0 && disc >= 0.0 {
                // Stable small root; the other root is its reciprocal.
                let small = -b / (s + disc.sqrt());
                for x in [small.sqrt(), 1.0 / small.sqrt()] {
                    if lo <= x && x <= hi { peak = peak.max(curve.db_ratio(x)); }
                }
            }
        }
        peak
    }

    let mut frequencies: Vec<f64> = (0..=512).map(|i| (1.0e5_f64).powf(i as f64 / 512.0)).collect();
    frequencies.extend(curves.iter().map(|(fc, _)| *fc));
    frequencies.push(0.0);
    frequencies.push(f64::INFINITY);
    frequencies.sort_unstable_by(f64::total_cmp);
    frequencies.dedup();
    let min_nyquist = curves.iter().map(|(fc, _)| *fc).fold(0.0_f64, f64::max);
    let mut peak = 0.0_f64;
    for pair in frequencies.windows(2) {
        let mut total = 0.0;
        for (fc, curve) in &curves {
            let (mut lo, mut hi) = if pair[1] <= *fc {
                let lower = if *fc < min_nyquist {
                    (PI * pair[0] / (2.0 * min_nyquist)).tan()
                        / (PI * fc / (2.0 * min_nyquist)).tan()
                } else { 0.0 };
                (lower, pair[1] / fc)
            } else if pair[0] >= *fc {
                let upper = if pair[1] < min_nyquist {
                    (PI * pair[1] / (2.0 * min_nyquist)).tan()
                        / (PI * fc / (2.0 * min_nyquist)).tan()
                } else { f64::INFINITY };
                (pair[0] / fc, upper)
            } else {
                (0.0, f64::INFINITY)
            };
            if curve.shelf == 1 {
                (lo, hi) = (1.0 / hi, 1.0 / lo);
            }
            total += interval_peak(curve, lo, hi);
        }
        peak = peak.max(total);
    }
    if peak <= 1e-8 { 0.0 } else { -((peak + 0.1) as f32) }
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
        total = total.min(rate_robust_auto_preamp_db(&combined));
    }
    // APO adds preamps. Only compensate attenuation actually written above.
    // Treat f32 noise around an exact hundredth as that hundredth.
    let delta = rounded_attenuation_cents(total) - global_cents;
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

// An independent block is recognizable without guessing from a Device: line
// (which may be either a manual layer or a headphone correction).
const INDEPENDENT_MARKER: &str = "# FlowMix independent output EQ v1";
const CORRECTION_MARKER: &str = "# FlowMix headphone correction";

/// A receipt describes exact config.txt read-back, not device presence, APO
/// attachment, or proof that Windows is currently rendering sound through it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct IndependentWriteReceipt {
    pub outputs: std::collections::BTreeMap<String, IndependentWrittenOutput>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct IndependentWrittenOutput {
    pub manual_written: bool,
    pub correction_written: bool,
    pub preamp_db: f32,
}

/// All new-scope writes and transitions share this rule, including clearing
/// the block entirely. A following user directive might inherit selectors.
fn strict_managed_tail(existing: &str) -> Result<(&str, std::ops::Range<usize>), String> {
    let body = existing.strip_prefix('\u{feff}').unwrap_or(existing);
    let range = managed_range(body)?;
    if range.end != body.len() {
        return Err("The FlowMix-managed EQ block must be last in config.txt. Review the rules below it in Equalizer APO and preserve their device/channel scope before retrying; no changes made".into());
    }
    // A CR-only file may hide APO lines from our LF-oriented marker scanner.
    if body.as_bytes().iter().enumerate().any(|(i, b)| {
        *b == b'\r' && body.as_bytes().get(i + 1) != Some(&b'\n')
    }) || body.contains('\0') {
        return Err("Unsupported Equalizer APO config.txt encoding or line endings".into());
    }
    Ok((body, range))
}

fn independent_config(
    existing: &str,
    plan: &crate::output_eq::IndependentOutputPlan,
) -> Result<(String, IndependentWriteReceipt), String> {
    use crate::output_eq::{canonical_output_id, MAX_OUTPUT_EQ};

    let (body, range) = strict_managed_tail(existing)?;
    // Per-map limits: the union can have one set of manual-only devices and
    // another of correction-only devices. The planner already bounded each.
    if plan.outputs.len() > MAX_OUTPUT_EQ * 2 || plan.unresolved_corrections.len() > MAX_OUTPUT_EQ {
        return Err("too_many_output_eq_entries".into());
    }
    if plan.unresolved_corrections.iter().any(|id| canonical_output_id(id).as_ref() != Some(id)) {
        return Err("invalid_output_eq".into());
    }

    let mut receipt = IndependentWriteReceipt::default();
    let mut lines = Vec::new();
    for (id, layer) in &plan.outputs {
        if canonical_output_id(id).as_ref() != Some(id) {
            return Err("invalid_output_eq".into());
        }
        let guid = endpoint_guid(id).ok_or("invalid_output_eq")?;
        if !crate::output_eq::valid_manual_bands(&layer.bands) {
            return Err("invalid_output_eq".into());
        }
        let correction = layer.correction.as_ref();
        if correction.is_some_and(|c| !c.enabled || !c.is_valid())
            || (correction.is_some() && (layer.before || plan.unresolved_corrections.contains(id)))
        {
            return Err("invalid_output_correction".into());
        }
        let manual: Vec<_> = layer.bands.iter().filter(|_| layer.manual_enabled)
            .filter_map(written_band).collect();
        if manual.is_empty() && correction.is_none() {
            continue;
        }
        let mut filters = manual.clone();
        let imported_db = correction.map_or(0.0, |c| c.preamp_db);
        if let Some(c) = correction {
            filters.extend(c.bands.iter().cloned());
        }
        // Compensate the combined transfer function of THIS device, once.
        // Do not cap an overlapping set of boosts at the legacy -24 dB limit.
        let db = if layer.auto_preamp {
            imported_db.min(rate_robust_auto_preamp_db(&filters))
        } else {
            imported_db
        };
        let cents = rounded_attenuation_cents(db);
        if lines.is_empty() {
            lines.push(INDEPENDENT_MARKER.to_owned());
        }
        lines.push(format!("Device: {guid}"));
        lines.push("Channel: all".into());
        if cents != 0 {
            lines.push(format!("Preamp: {:.2} dB", f64::from(cents) / 100.0));
        }
        lines.extend(manual_lines(&manual, 0));
        if let Some(c) = correction {
            lines.push(CORRECTION_MARKER.into());
            for b in &c.bands {
                // is_valid accepts only our three numeric filter kinds, never
                // a raw APO directive, device name, Include, or model label.
                lines.push(format!(
                    "Filter: ON {} Fc {} Hz Gain {:+} dB Q {}",
                    b.kind, b.freq_hz, b.gain_db, b.q
                ));
            }
        }
        receipt.outputs.insert(id.clone(), IndependentWrittenOutput {
            manual_written: !manual.is_empty(),
            correction_written: correction.is_some(),
            preamp_db: cents as f32 / 100.0,
        });
    }
    Ok((replace_managed_lines(existing, body, range, lines), receipt))
}

fn rounded_attenuation_cents(db: f32) -> i32 {
    let cents = db.min(0.0) * 100.0;
    (if (cents - cents.round()).abs() < 0.0005 {
        cents.round()
    } else {
        cents.floor()
    }) as i32
}

fn independent_read(file: &Path) -> Result<String, String> {
    fs::read_to_string(file).map_err(|e| format!("Cannot read Equalizer APO config.txt: {e}"))
}

/// Nonmutating status, including after restart. Never report planned values
/// as written if even one byte of our generated block differs.
pub(crate) fn verify_independent_plan(
    config_dir: &Path,
    plan: &crate::output_eq::IndependentOutputPlan,
) -> Result<IndependentWriteReceipt, String> {
    let _guard = EQ_WRITE_LOCK.lock();
    let existing = independent_read(&config_dir.join("config.txt"))?;
    verify_independent_snapshot(&existing, plan)
}

fn verify_independent_snapshot(
    existing: &str,
    plan: &crate::output_eq::IndependentOutputPlan,
) -> Result<IndependentWriteReceipt, String> {
    let (expected, receipt) = independent_config(existing, plan)?;
    if expected != existing {
        return Err("Equalizer APO independent output EQ is not confirmed on disk".into());
    }
    Ok(receipt)
}

/// The caller verifies current Windows endpoint/attachment for newly audible
/// edits and compares its settings revision in save_settings. Never acquire
/// this lock while holding a store lock needed by that callback.
pub(crate) fn apply_independent_transaction(
    generation: u64,
    config_dir: &Path,
    plan: &crate::output_eq::IndependentOutputPlan,
    save_settings: impl FnOnce() -> Result<(), String>,
) -> Result<IndependentWriteReceipt, String> {
    let _guard = EQ_WRITE_LOCK.lock();
    ensure_current_generation(generation)?;
    let file = config_dir.join("config.txt");
    let existing = independent_read(&file)?;
    let (next, receipt) = independent_config(&existing, plan)?;
    commit_strict_transaction(generation, &file, &existing, &next, || Ok(receipt), save_settings)
}

pub(crate) fn ensure_current_generation(generation: u64) -> Result<(), String> {
    if generation != EQ_WRITE_REQUESTED.load(Ordering::Acquire) {
        Err("Equalizer APO update superseded; retry".into())
    } else {
        Ok(())
    }
}

/// Caller holds EQ_WRITE_LOCK. The same bytes checked for trailing rules are
/// the compare-before-write/rollback bytes, never a fresh unchecked snapshot.
fn commit_strict_transaction<T>(
    generation: u64,
    file: &Path,
    existing: &str,
    next: &str,
    prepare_result: impl FnOnce() -> Result<T, String>,
    save_settings: impl FnOnce() -> Result<(), String>,
) -> Result<T, String> {
    ensure_current_generation(generation)?;
    commit_eq_file_with_policy(
        existing, next, false,
        || independent_read(file),
        |data| {
            let expected = if data == next { existing } else { next };
            // Rollback still restores our own write even if a newer generation
            // was reserved while committing settings.
            if data == next { ensure_current_generation(generation)?; }
            write_independent_if_unchanged(file, expected, data)
        },
        || {
            let receipt = prepare_result()?;
            // Prevent in-place editing or atomic replacement between exact
            // read-back and the settings save. Windows sharing denial is a
            // conflict (rollback), not permission to force a write.
            let (_file_guard, confirmed) = read_without_writers(file, false)?;
            if confirmed != next.as_bytes() {
                return Err("Equalizer APO config changed before settings save; retry".into());
            }
            ensure_current_generation(generation)?;
            save_settings()?;
            Ok(receipt)
        },
    )
}

/// Lock a snapshot against writers. For a displaced backup only, allow
/// renaming/deleting it while we verify and dispose of our own copy.
fn read_without_writers(file: &Path, allow_delete: bool) -> Result<(fs::File, Vec<u8>), String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    let share = FILE_SHARE_READ.0 | if allow_delete { FILE_SHARE_DELETE.0 } else { 0 };
    let mut f = fs::OpenOptions::new().read(true).share_mode(share).open(file)
        .map_err(|e| format!("Cannot lock Equalizer APO file for verification: {e}"))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(|e| format!("Cannot verify Equalizer APO file: {e}"))?;
    Ok((f, bytes))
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
    if range.end != body.len() && body[range.clone()].lines().any(|s| s == INDEPENDENT_MARKER) {
        strict_managed_tail(existing)?;
    }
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
    Ok(replace_managed_lines(existing, body, range, lines))
}

fn replace_managed_lines(
    existing: &str,
    body: &str,
    range: std::ops::Range<usize>,
    mut lines: Vec<String>,
) -> String {
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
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
    result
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
    read: impl FnMut() -> Result<String, String>,
    write: impl FnMut(&str) -> Result<(), String>,
    commit: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    commit_eq_file_with_policy(existing, next, true, read, write, commit)
}

// A failed rename/restore is not proof of the old audible state. This
// explicit suffix also covers an unverified strict write that returned Err.
pub(crate) const EQ_STATE_UNCONFIRMED: &str =
    "Equalizer APO file/audio state is unconfirmed; new filters may be active even though FlowMix did not commit the requested settings.";

fn unconfirmed_eq_error(detail: String) -> String {
    if detail.contains(EQ_STATE_UNCONFIRMED) {
        detail
    } else {
        format!("{detail}; {EQ_STATE_UNCONFIRMED}")
    }
}

fn commit_eq_file_with_policy<T>(
    existing: &str,
    next: &str,
    rollback_on_write_error: bool,
    mut read: impl FnMut() -> Result<String, String>,
    mut write: impl FnMut(&str) -> Result<(), String>,
    commit: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if read()? != existing { return Err("Equalizer APO config changed; retry".into()); }
    let changed = next != existing;
    let mut wrote = false;
    let result = (|| {
        if changed { write(next)?; wrote = true; }
        if read()? != next { return Err("Equalizer APO write could not be verified".into()); }
        commit()
    })();
    match result {
        Ok(value) => Ok(value),
        Err(error) if changed && (wrote || rollback_on_write_error) => {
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
                Err(rollback) => {
                    let detail = format!("{error}; Equalizer APO rollback not confirmed: {rollback}");
                    Err(if rollback_on_write_error { detail } else { unconfirmed_eq_error(detail) })
                }
            }
        }
        // The strict writer tags ambiguous *post-swap* outcomes itself.
        // An ordinary CAS refusal before replacing the file must not carry
        // that sticky marker, even when an external editor changed the bytes.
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

/// Explicit return from per-output mode. Unlike ordinary legacy edits, also
/// enforce a final managed block and an atomic, conditional replacement.
pub(crate) fn apply_legacy_transition(
    request: CorrectionTransaction<'_>,
    save_settings: impl FnOnce() -> Result<(), String>,
) -> Result<EqApoStatus, String> {
    apply_legacy_verified(request, true, save_settings)
}

/// Explicit master-off from an enabled legacy configuration: commit the
/// settings only after exact file readback. Never leave a disabled preference
/// claiming success if the old filters could not be removed.
pub(crate) fn apply_legacy_disable(
    generation: u64,
    config_dir: &Path,
    active_output_id: Option<&str>,
    save_settings: impl FnOnce() -> Result<(), String>,
) -> Result<EqApoStatus, String> {
    apply_legacy_verified(CorrectionTransaction {
        generation, config_dir, preset_rel: None, bands: &[], auto_preamp: true,
        active_output_id, correction: None, require_attached: false,
    }, false, save_settings)
}

/// Restore legacy A/B with exact readback and conditional atomic replacement.
/// Legacy mode historically permits user rules below its managed block. A reset
/// does not migrate the scope or impose independent-mode layout restrictions.
pub(crate) fn apply_legacy_reset(request: CorrectionTransaction<'_>) -> Result<EqApoStatus, String> {
    apply_legacy_verified(request, false, || Ok(()))
}

fn apply_legacy_verified(
    request: CorrectionTransaction<'_>,
    require_tail: bool,
    save_settings: impl FnOnce() -> Result<(), String>,
) -> Result<EqApoStatus, String> {
    let _guard = EQ_WRITE_LOCK.lock();
    let CorrectionTransaction { generation, config_dir, preset_rel, bands, auto_preamp,
        active_output_id, correction, require_attached } = request;
    ensure_current_generation(generation)?;
    let file = config_dir.join("config.txt");
    let (existing, next) = proposed_config(config_dir, preset_rel, bands, auto_preamp,
        active_output_id, correction)?;
    if require_tail { strict_managed_tail(&existing)?; }
    if require_attached && check_equalizer_apo_device_enabled(active_output_id) != Some(true) {
        return Err("Equalizer APO attachment to this output is not confirmed".into());
    }
    commit_strict_transaction(generation, &file, &existing, &next, || {
        let status = probe_eq_apo_dir_for_device(config_dir, active_output_id);
        if let Some(error) = &status.error { return Err(error.clone()); }
        if !status.installed || status.correction_written != correction.is_some_and(|c| c.enabled) {
            return Err("Equalizer APO legacy correction write was not confirmed".into());
        }
        if require_attached && status.active_device_apo_enabled != Some(true) {
            return Err("Equalizer APO attachment to this output is not confirmed".into());
        }
        Ok(status)
    }, save_settings)
}

/// Also keep the bytes displaced by the *actual* Windows replace. The normal
/// two reads catch cooperative editors; the backup closes the smaller race
/// with an editor that atomically renames a new config between read and swap.
/// If multiple external editors contend, preserve their recovery copy and
/// report the conflict rather than repeatedly overwriting the live file.
fn write_independent_if_unchanged(
    file: &Path,
    expected: &str,
    contents: &str,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, ReplaceFileW, MOVEFILE_WRITE_THROUGH};

    let disputed = std::cell::Cell::new(false);
    static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = file.parent().ok_or("Missing Equalizer APO config folder")?;
    // Only operate on fresh files we created. Never truncate someone's
    // existing .tmp or backup; do not recursively remove a shared directory.
    let stage = dir.join(format!(".flowmix-eq-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default().as_nanos(),
        STAGE_SEQ.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&stage).map_err(|e| format!("Cannot create atomic EQ staging directory: {e}"))?;
    // Do not expose recovery files as selectable APO presets.
    let staged = stage.join("new.stage");
    let displaced = stage.join("displaced.bak");
    let intervening = stage.join("intervening.bak");
    let wide = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<_>>();
    let replace = |source: &Path, backup: &Path| -> Result<(), String> {
        let (dst, src, bak) = (wide(file), wide(source), wide(backup));
        // No ignore-ACL-merge flag, MoveFileEx fallback, or in-place write.
        unsafe {
            ReplaceFileW(PCWSTR(dst.as_ptr()), PCWSTR(src.as_ptr()), PCWSTR(bak.as_ptr()),
                Default::default(), None, None)
        }.map_err(|e| format!("Cannot atomically replace Equalizer APO config.txt: {e}"))
    };
    let conflict = || unconfirmed_eq_error(format!(
        "Equalizer APO replacement could not be verified or safely restored. Close any external EQ editor and review config.txt and the retained recovery files before retrying: {}",
        stage.display()
    ));
    let result = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&staged)
            .map_err(|e| format!("Cannot stage Equalizer APO config: {e}"))?;
        f.write_all(contents.as_bytes()).and_then(|_| f.sync_all())
            .map_err(|e| format!("Cannot finish staging Equalizer APO config: {e}"))?;
        drop(f);
        if independent_read(file)? != expected {
            return Err("Equalizer APO config changed; retry".into());
        }
        if let Err(e) = replace(&staged, &displaced) {
            // Certain Windows failures move the original before returning an
            // error. Never remove this backup or try a blind overwrite.
            if displaced.try_exists().unwrap_or(true) {
                disputed.set(true);
                // ReplaceFileW can move the original to its backup and then
                // fail (ERROR_UNABLE_TO_MOVE_REPLACEMENT_2). Restore a missing
                // pathname without REPLACE_EXISTING: a new external file wins.
                if matches!(file.try_exists(), Ok(false)) {
                    if let Ok((_backup_guard, previous)) = read_without_writers(&displaced, true) {
                        let (src, dst) = (wide(&displaced), wide(file));
                        if unsafe { MoveFileExW(PCWSTR(src.as_ptr()), PCWSTR(dst.as_ptr()),
                            MOVEFILE_WRITE_THROUGH) }.is_ok()
                        {
                            if fs::read(file).is_ok_and(|bytes| bytes == previous) {
                                return Err(format!("{e}; displaced original restored at config.txt"));
                            }
                            return Err(unconfirmed_eq_error(format!("{e}; original moved back to config.txt but read-back failed; inspect {}", stage.display())));
                        }
                    }
                }
                return Err(format!("{e}; {}", conflict()));
            }
            return Err(e);
        }
        let (backup_guard, previous) = match read_without_writers(&displaced, true) {
            Ok(snapshot) => snapshot,
            Err(e) => {
                // The swap succeeded, but a writer may still hold (and
                // modify) the old file across rename. Restoring any snapshot
                // now would be blind. Keep its bytes; report the indeterminate
                // audible/file state, and never write settings or retry here.
                disputed.set(true);
                return Err(format!("{e}; {}", conflict()));
            }
        };
        if previous == expected.as_bytes() {
            // No writer can acquire a write handle before deletion, so the
            // inspected backup cannot be edited out from under that check.
            if let Err(e) = fs::remove_file(&displaced) {
                tracing::warn!("EQ: could not dispose of verified backup: {e}");
            }
            return Ok(());
        }
        drop(backup_guard);
        // The displaced file is authoritative, even when it is binary. If
        // ours is still live, swap the real original back. Capture anything
        // moved by a second simultaneous edit rather than deleting it.
        disputed.set(true);
        if independent_read(file).is_ok_and(|s| s == contents)
            && replace(&displaced, &intervening).is_ok()
        {
            if let Ok((_guard, intervening_bytes)) = read_without_writers(&intervening, true) {
                if intervening_bytes == contents.as_bytes() &&
                    read_without_writers(file, false).is_ok_and(|(_f, bytes)| bytes == previous)
                {
                    // Confirm both the displaced bytes and the restored
                    // bytes before deleting our now-obsolete copy.
                    let _ = fs::remove_file(&intervening);
                    drop(_guard);
                    let _ = fs::remove_dir(&stage);
                    return Err("External Equalizer APO edit detected and restored; retry".into());
                }
            }
        }
        Err(conflict())
    })();
    if !disputed.get() {
        let _ = fs::remove_file(&staged);
        // The backup was already checked and deleted while denying write
        // access; don't delete a retained backup after releasing that guard.
        let _ = fs::remove_dir(&stage);
    }
    result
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

/// Unit tests with real APO write generations must isolate each complete
/// request sequence from other fixture tests. Do not acquire EQ_WRITE_LOCK
/// here: the real transactions acquire it themselves.
#[cfg(test)]
pub(crate) fn generation_test_guard() -> parking_lot::MutexGuard<'static, ()> {
    static TEST_GENERATIONS: parking_lot::Mutex<()> = parking_lot::const_mutex(());
    TEST_GENERATIONS.lock()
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

    const OUT_A: &str = "{0.0.0.00000000}.{12345678-90ab-cdef-1234-567890abcdef}";
    const OUT_B: &str = "{0.0.0.00000000}.{87654321-4321-4321-4321-0987654321ab}";

    fn independent_fixture() -> crate::output_eq::IndependentOutputPlan {
        use crate::output_eq::{IndependentOutputPlan, OutputEqLayer};
        let mut plan = IndependentOutputPlan::default();
        for (id, freq, gain) in [(OUT_B, 2400.0_f32, -4.0_f32), (OUT_A, 400.4, 3.2)] {
            let mut c = correction(); // Same model on two independent outputs.
            c.bands = vec![band("PK", freq.round(), gain * 2.0, 1.0)];
            plan.outputs.insert(id.into(), OutputEqLayer {
                manual_enabled: true,
                bands: vec![band("PK", freq, gain, 0.758)],
                auto_preamp: true,
                correction: Some(c),
                before: false,
            });
        }
        plan
    }

    fn device_section<'a>(text: &'a str, id: &str) -> &'a str {
        let marker = format!("Device: {}\n", endpoint_guid(id).unwrap());
        text.split_once(&marker).unwrap().1.split("Device: ").next().unwrap()
            .split(END_MARKER).next().unwrap()
    }

    #[test]
    fn independent_render_isolated_even_for_identical_model_names() {
        let mut plan = independent_fixture();
        let (raw, receipt) = independent_config("", &plan).unwrap();
        assert_eq!(verify_independent_snapshot(&raw, &plan).unwrap(), receipt);
        assert!(raw.find(endpoint_guid(OUT_A).unwrap()).unwrap()
            < raw.find(endpoint_guid(OUT_B).unwrap()).unwrap());
        assert_eq!(raw.matches("Device: ").count(), 2);
        assert!(!raw.contains("Device: all") && !raw.contains("Include:"));
        assert!(!raw.contains("Test headphones")); // Labels don't become directives.
        for id in [OUT_A, OUT_B] {
            let section = device_section(&raw, id);
            assert!(section.starts_with("Channel: all\n"));
            assert_eq!(section.matches("Preamp: ").count(), 1);
            assert_eq!(section.matches("Filter: ").count(), 2);
            let out = &receipt.outputs[id];
            assert!(out.manual_written && out.correction_written);
        }
        assert!(device_section(&raw, OUT_A).contains("400 Hz Gain +3.20 dB Q 0.76"));
        assert!(!device_section(&raw, OUT_A).contains("2400 Hz"));
        assert!(receipt.outputs[OUT_A].preamp_db < -9.5);
        assert_eq!(receipt.outputs[OUT_B].preamp_db, -5.25);
        let a = plan.outputs.get_mut(OUT_A).unwrap();
        a.before = true;
        a.correction = None;
        let (bypassed, after) = independent_config(&raw, &plan).unwrap();
        assert_eq!(device_section(&raw, OUT_B), device_section(&bypassed, OUT_B));
        assert_eq!(receipt.outputs[OUT_B], after.outputs[OUT_B]);
        assert!(after.outputs[OUT_A].manual_written && !after.outputs[OUT_A].correction_written);
        assert!(after.outputs[OUT_A].preamp_db > receipt.outputs[OUT_A].preamp_db);
        assert_eq!(device_section(&bypassed, OUT_A).matches("Filter: ").count(), 1);
        assert!(verify_independent_snapshot(&raw, &plan).is_err());
    }

    #[test]
    fn independent_bypass_disabled_and_unresolved_never_become_global() {
        let mut plan = independent_fixture();
        let a = plan.outputs.get_mut(OUT_A).unwrap();
        a.correction = None;
        a.manual_enabled = false;
        a.before = true;
        let b = plan.outputs.get_mut(OUT_B).unwrap();
        b.correction = None;
        plan.unresolved_corrections.insert(OUT_B.into());
        let (raw, receipt) = independent_config("", &plan).unwrap();
        assert_eq!(raw.matches("Device: ").count(), 1);
        assert!(!raw.contains(endpoint_guid(OUT_A).unwrap()));
        assert!(!raw.contains(CORRECTION_MARKER));
        assert!(receipt.outputs[OUT_B].manual_written);
        assert!(!receipt.outputs[OUT_B].correction_written);
        assert!(!receipt.outputs.contains_key(OUT_A));
        plan.outputs.get_mut(OUT_B).unwrap().manual_enabled = false;
        assert_eq!(independent_config(&raw, &plan).unwrap(), (String::new(), Default::default()));
    }

    #[test]
    fn independent_preamp_uses_rendered_bands_and_no_legacy_minus_24_cap() {
        let mut plan = independent_fixture();
        let a = plan.outputs.get_mut(OUT_A).unwrap();
        a.correction = None;
        a.bands = vec![band("PK", 1000.0, 15.0, 0.71); 3];
        let (raw, receipt) = independent_config("", &plan).unwrap();
        assert!(receipt.outputs[OUT_A].preamp_db <= -45.0);
        assert_eq!(device_section(&raw, OUT_A).matches("Preamp: ").count(), 1);
        let a = plan.outputs.get_mut(OUT_A).unwrap();
        a.auto_preamp = false;
        a.correction = Some(correction());
        let (raw, receipt) = independent_config("", &plan).unwrap();
        assert_eq!(receipt.outputs[OUT_A].preamp_db, -5.25);
        assert_eq!(device_section(&raw, OUT_A).matches("Preamp: ").count(), 1);
    }

    #[test]
    fn independent_refuses_unsafe_ids_layers_and_ambiguous_activation() {
        let mut plan = independent_fixture();
        let a = plan.outputs.remove(OUT_A).unwrap();
        for invalid in [GUID_A, "all", "Headphones", "", &OUT_A.to_ascii_uppercase(),
            &OUT_A.replace("0.0.0.", "0.0.1."), &format!("{OUT_A}\nDevice: all")] {
            plan.outputs.insert(invalid.to_string(), a.clone());
            assert!(independent_config("unmodified", &plan).is_err(), "{invalid:?}");
            plan.outputs.remove(invalid);
        }
        plan.outputs.insert(OUT_A.into(), a);
        plan.outputs.get_mut(OUT_A).unwrap().before = true;
        assert!(independent_config("", &plan).is_err());
        let a = plan.outputs.get_mut(OUT_A).unwrap();
        a.before = false;
        a.bands[0].kind = "PK\nInclude: external.txt".into();
        assert!(independent_config("", &plan).is_err());
        let a = plan.outputs.get_mut(OUT_A).unwrap();
        a.bands.clear();
        a.correction.as_mut().unwrap().bands[0].gain_db = f32::NAN;
        assert!(independent_config("", &plan).is_err());
    }

    #[test]
    fn independent_preserves_external_bytes_and_refuses_a_nonfinal_block() {
        let plan = independent_fixture();
        for external in ["", "\u{feff}", "# user's filter", "\u{feff}Include: external.txt\r\n#   note  ",
            "Device: all\nFilter: ON PK Fc 250 Hz Gain -1 dB Q 1\n"] {
            let legacy = updated_config(external, Some("legacy.txt"), &[], false, None, None).unwrap();
            let (new, receipt) = independent_config(&legacy, &plan).unwrap();
            assert!(new.starts_with(external));
            assert!(!new.contains("Include: legacy.txt"));
            if external.contains("\r\n") { assert!(!new.replace("\r\n", "").contains('\n')); }
            assert_eq!(verify_independent_snapshot(&new, &plan).unwrap(), receipt);
            let (removed, _) = independent_config(&new, &Default::default()).unwrap();
            assert_eq!(removed, external);
            let suffix = "Filter: ON PK Fc 500 Hz Gain 3 dB Q 1\n";
            let middle = format!("{new}{suffix}");
            assert!(independent_config(&middle, &plan).is_err());
            assert!(updated_config(&middle, None, &[], true, None, None).is_err());
            assert!(independent_config(&format!("{legacy}{suffix}"), &plan).is_err());
            assert!(verify_independent_snapshot(&new.replace("Q 0.76", "Q 2.0"), &plan).is_err());
        }
        assert!(independent_config("user\rDevice: all", &plan).is_err());
        assert!(independent_config("user\0binary", &plan).is_err());
        assert!(independent_config(BEGIN_MARKER, &plan).is_err());
    }

    #[test]
    fn independent_transaction_stale_or_contested_never_commits_settings() {
        use std::cell::{Cell, RefCell};
        let (new, _) = independent_config("user", &independent_fixture()).unwrap();
        let state = RefCell::new("edited before transaction".to_owned());
        let saves = Cell::new(0);
        let saved = || { saves.set(saves.get() + 1); Ok(()) };
        let read = || Ok(state.borrow().clone());
        let write = |s: &str| { *state.borrow_mut() = s.into(); Ok(()) };
        assert!(commit_eq_file_with_policy("user", &new, false, read, write, saved).is_err());
        assert_eq!(saves.get(), 0);
        assert_eq!(&*state.borrow(), "edited before transaction");
        *state.borrow_mut() = "user".into();
        // Another writer may already have copied our proposed bytes. A
        // failed conditional write must not trigger a blind second write.
        let writes = Cell::new(0);
        let denied = |_s: &str| {
            writes.set(writes.get() + 1);
            *state.borrow_mut() = new.clone();
            Err(unconfirmed_eq_error("displaced backup still in use; retained recovery copy".into()))
        };
        let ambiguous = commit_eq_file_with_policy("user", &new, false, read, denied, saved).unwrap_err();
        assert!(ambiguous.contains(EQ_STATE_UNCONFIRMED));
        assert!(ambiguous.contains("retained recovery copy"));
        assert_eq!(writes.get(), 1);
        assert_eq!(&*state.borrow(), &new);
        assert_eq!(saves.get(), 0);
        *state.borrow_mut() = "user".into();
        assert!(commit_eq_file_with_policy("user", &new, false, read, write,
            || Err::<(), _>("settings revision changed after rendering".into())).is_err());
        assert_eq!(&*state.borrow(), "user");
        assert_eq!(saves.get(), 0);
        let denied_without_swap = commit_eq_file_with_policy("user", &new, false, read,
            |_| Err("write refused before replacement".into()), saved).unwrap_err();
        assert!(!denied_without_swap.contains(EQ_STATE_UNCONFIRMED));
        let pre_swap_conflict = commit_eq_file_with_policy("user", &new, false, read,
            |_| {
                *state.borrow_mut() = "external edit before swap".into();
                Err("Equalizer APO config changed; retry".into())
            }, saved).unwrap_err();
        assert!(!pre_swap_conflict.contains(EQ_STATE_UNCONFIRMED));
        assert_eq!(&*state.borrow(), "external edit before swap");
        *state.borrow_mut() = "user".into();
        // Preserve the writer's explicit warning even if subsequent read-back
        // happens to see the old bytes; an external writer may still be open.
        let warning = unconfirmed_eq_error("retained backup".into());
        let err = commit_eq_file_with_policy("user", &new, false, read,
            |_| Err(warning.clone()), saved).unwrap_err();
        assert_eq!(err, warning);
        assert_eq!(saves.get(), 0);
    }

    #[test]
    fn legacy_transition_refuses_appended_rules_without_committing_settings() {
        let _generation_guard = generation_test_guard();
        use std::cell::Cell;
        let dir = std::env::temp_dir().join(format!("flowmix-transition-test-{}-{}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("config.txt");
        let plans = [
            independent_config("# user\n", &independent_fixture()).unwrap().0,
            updated_config("# user\n", None, &[band("PK", 100.0, -3.0, 1.0)], true, None, None).unwrap(),
        ];
        for managed in plans {
            let previous = format!("{managed}Filter: ON PK Fc 250 Hz Gain 4 dB Q 1\n");
                    fs::write(&file, &previous).unwrap();
            let saved = Cell::new(false);
            let generation = next_write_generation();
            let error = apply_legacy_transition(CorrectionTransaction {
                generation, config_dir: &dir, preset_rel: None, bands: &[],
                auto_preamp: true, active_output_id: None, correction: None,
                require_attached: false,
            }, || { saved.set(true); Ok(()) }).unwrap_err();
            assert!(error.contains("must be last"), "{error}");
            assert_eq!(fs::read_to_string(&file).unwrap(), previous);
            assert!(!saved.get());
        }
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn verified_snapshot_denies_writers_until_settings_are_saved() {
        let dir = std::env::temp_dir().join(format!("flowmix-snapshot-test-{}-{}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("config.txt");
        fs::write(&file, b"verified").unwrap();
        let (guard, snapshot) = read_without_writers(&file, false).unwrap();
        assert_eq!(snapshot, b"verified");
        assert!(fs::OpenOptions::new().write(true).open(&file).is_err());
        assert_eq!(independent_read(&file).unwrap(), "verified");
        drop(guard);
        write_independent_if_unchanged(&file, "verified", "new").unwrap();
        assert_eq!(independent_read(&file).unwrap(), "new");
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn independent_atomic_writer_uses_only_owned_staging_and_keeps_stale_config() {
        let dir = std::env::temp_dir().join(format!("flowmix-independent-test-{}-{}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("config.txt");
        let unrelated = dir.join("config.txt.flowmix-tmp");
        fs::write(&unrelated, b"not ours").unwrap();
        fs::write(&file, b"external").unwrap();
        assert!(write_independent_if_unchanged(&file, "old", "new").is_err());
        assert_eq!(independent_read(&file).unwrap(), "external");
        write_independent_if_unchanged(&file, "external", "new").unwrap();
        assert_eq!(independent_read(&file).unwrap(), "new");
        assert_eq!(fs::read(&unrelated).unwrap(), b"not ours");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_file(file).unwrap();
        fs::remove_file(unrelated).unwrap();
        fs::remove_dir(dir).unwrap();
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
    fn automatic_headroom_covers_high_rate_overlap_and_no_legacy_cap() {
        let high = [band("PK", 15000.0, 12.0, 2.0), band("PK", 19000.0, 12.0, 2.0)];
        let headroom = compute_summed_auto_preamp_db(&high);
        assert!(headroom < -18.57 && headroom > -21.0, "{headroom}");
        let high_legacy = updated_config("", None, &high, true, None, None).unwrap();
        assert!(preamps(&high_legacy)[0] < -1857);
        let coincident = vec![band("PK", 1000.0, 15.0, 1.0); 3];
        assert!(compute_summed_auto_preamp_db(&coincident) <= -45.0);
        assert!(preamps(&updated_config("", None, &coincident, true, None, None).unwrap())[0] <= -4500);
        let mut plan = independent_fixture();
        let layer = plan.outputs.get_mut(OUT_A).unwrap();
        layer.bands = high.to_vec();
        layer.correction = None;
        let (_, receipt) = independent_config("", &plan).unwrap();
        assert!(receipt.outputs[OUT_A].preamp_db < -18.57);
    }

    #[test]
    fn robust_bound_covers_sample_rates_and_preserves_reasonable_separation() {
        let examples = vec![
            vec![band("PK", 15000.0, 12.0, 2.0), band("PK", 19000.0, 12.0, 2.0)],
            vec![band("LSC", 33.0, -12.0, 20.0), band("HSC", 18000.0, 12.0, 12.0),
                 band("PK", 16000.0, 5.0, 3.0)],
            vec![band("PK", 20.0, 12.0, 4.0), band("PK", 19000.0, 12.0, 4.0)],
            vec![band("PK", 1000.0, 15.0, 1.0), band("PK", 1000.0, -15.0, 1.0)],
        ];
        for bands in &examples {
            let attenuation = rate_robust_auto_preamp_db(bands) as f64;
            for fs in [44100.0_f64, 48000.0, 88200.0, 96000.0, 176400.0, 192000.0, 384000.0] {
                // Independent direct biquad response, valid centres below Nyquist.
                for i in 0..=8192 {
                    let f = (fs * 0.499).powf(i as f64 / 8192.0);
                    let db: f64 = bands.iter().map(|b| eval_band_db_at(b, f, fs)).sum();
                    assert!(db + attenuation < 1e-4, "fs={fs} f={f} db={db} attenuation={attenuation}");
                }
            }
        }
        assert!(rate_robust_auto_preamp_db(&examples[2]) > -13.0); // not blanket -24 dB
        assert_eq!(rate_robust_auto_preamp_db(&examples[3]), 0.0); // exact inverse pair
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
    fn strict_restore_refusal_and_final_readback_do_not_report_success() {
        use std::cell::RefCell;
        let disk = RefCell::new("Before".to_owned());
        let refused = commit_eq_file_with_policy("Before", "After", false,
            || Ok(disk.borrow().clone()), |_| Err("read-only mock".into()), || Ok(()));
        assert_eq!(refused, Err("read-only mock".into()));
        assert_eq!(&*disk.borrow(), "Before");
        let raced = commit_eq_file_with_policy("Before", "After", false,
            || Ok(disk.borrow().clone()), |data| { *disk.borrow_mut() = data.to_owned(); Ok(()) },
            || { *disk.borrow_mut() = "External edit".into(); Err::<(), _>("final readback superseded".into()) });
        assert!(raced.unwrap_err().contains(EQ_STATE_UNCONFIRMED));
        assert_eq!(&*disk.borrow(), "External edit");
        *disk.borrow_mut() = "Before".into();
        let verified = commit_eq_file_with_policy("Before", "After", false,
            || Ok(disk.borrow().clone()), |data| { *disk.borrow_mut() = data.to_owned(); Ok(()) }, || Ok(()));
        assert_eq!(verified, Ok(()));
        assert_eq!(&*disk.borrow(), "After");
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
        let _generation_guard = generation_test_guard();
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
