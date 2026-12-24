//! Disk logging for beta diagnostics: daily-rotated `flowmix.YYYY-MM-DD.log` files under
//! `%APPDATA%\com.flowmix.desktop\logs`, plus an append-only `crash.log` written by the panic hook.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set once Tauri `setup` finished; panics before that are reported as startup errors.
static STARTUP_COMPLETE: AtomicBool = AtomicBool::new(false);
static LOGGING_READY: AtomicBool = AtomicBool::new(false);
/// Panics recorded so far; a recurring panic must not fill the disk with backtraces.
static PANIC_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const MAX_DETAILED_PANICS: u32 = 20;

const MAX_LOG_FILES: usize = 7;

/// Same directory Tauri resolves for `app_data_dir()` with identifier `com.flowmix.desktop`.
pub fn app_data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("com.flowmix.desktop")
}

pub fn log_dir() -> PathBuf {
    app_data_dir().join("logs")
}

pub fn crash_log_path() -> PathBuf {
    app_data_dir().join("crash.log")
}

pub fn mark_startup_complete() {
    STARTUP_COMPLETE.store(true, Ordering::Release);
}

pub fn meter_debug_enabled() -> bool {
    std::env::var_os("FLOWMIX_DEBUG_METERS").is_some_and(|v| v == "1")
}

/// Installs the global `tracing` subscriber writing to the rolling log file. Safe to call once;
/// failures (read-only profile, full disk) leave logging disabled instead of aborting startup.
pub fn init() {
    let dir = log_dir();
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!("FlowMix: cannot create log dir {}: {err}", dir.display());
        return;
    }
    let appender = match tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("flowmix")
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(&dir)
    {
        Ok(a) => a,
        Err(err) => {
            eprintln!("FlowMix: cannot open log file in {}: {err}", dir.display());
            return;
        }
    };
    // Blocking writer on purpose: log volume is low, and lines must reach disk before a crash.
    let subscriber = tracing_subscriber::fmt()
        .with_writer(appender)
        .with_max_level(if meter_debug_enabled() {
            tracing::Level::DEBUG
        } else {
            tracing::Level::INFO
        })
        .with_thread_names(true)
        .with_target(false)
        .finish();
    if tracing::subscriber::set_global_default(subscriber).is_ok() {
        LOGGING_READY.store(true, Ordering::Release);
        tracing::info!(
            "FlowMix {} starting · {} · args={:?}",
            env!("CARGO_PKG_VERSION"),
            windows_version_label(),
            std::env::args().skip(1).collect::<Vec<_>>()
        );
    }
}

/// Human-readable Windows version, e.g. `Windows 11 Pro 24H2 (build 26100.2605)`.
pub fn windows_version_label() -> String {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    fn read(name: PCWSTR) -> Option<String> {
        let mut buf = [0u16; 128];
        let mut size = (buf.len() * 2) as u32;
        let res = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
                name,
                RRF_RT_REG_SZ,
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

    let product = read(w!("ProductName")).unwrap_or_else(|| "Windows".to_string());
    let display = read(w!("DisplayVersion")).unwrap_or_default();
    let build = read(w!("CurrentBuild")).unwrap_or_default();
    // ProductName still says "Windows 10" on Windows 11; builds >= 22000 are Windows 11.
    let product = if build.parse::<u32>().map(|b| b >= 22000).unwrap_or(false) {
        product.replacen("Windows 10", "Windows 11", 1)
    } else {
        product
    };
    format!("{product} {display} (build {build})")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn timestamp_label() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("unix:{secs}")
}

/// Appends an entry to `crash.log` (never truncates earlier crashes).
pub fn append_crash_log(entry: &str) -> PathBuf {
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(
            f,
            "==== {} · FlowMix {} · {} ====\n{entry}\n",
            timestamp_label(),
            env!("CARGO_PKG_VERSION"),
            windows_version_label()
        );
    }
    path
}

pub fn show_error_box(title: &str, text: &str) {
    let text_w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
            None,
            windows::core::PCWSTR(text_w.as_ptr()),
            windows::core::PCWSTR(title_w.as_ptr()),
            windows::Win32::UI::WindowsAndMessaging::MB_OK
                | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
    }
}

/// Global panic hook: logs with backtrace, appends to `crash.log`, and only interrupts the user
/// with a dialog when the main (UI) thread panics. Worker threads are supervised and restarted.
pub fn handle_panic(info: &std::panic::PanicHookInfo<'_>) {
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("<unnamed>").to_string();
    let n = PANIC_COUNT.fetch_add(1, Ordering::AcqRel) + 1;
    if n > MAX_DETAILED_PANICS && thread_name != "main" {
        if n.is_multiple_of(100) && LOGGING_READY.load(Ordering::Acquire) {
            tracing::error!("{n} panics so far; latest in '{thread_name}': {info}");
        }
        return;
    }
    let backtrace = std::backtrace::Backtrace::force_capture();
    let entry = format!("panic in thread '{thread_name}': {info}\nbacktrace:\n{backtrace}");

    if LOGGING_READY.load(Ordering::Acquire) {
        tracing::error!("{entry}");
    }
    let path = append_crash_log(&entry);

    if thread_name == "main" {
        let title = if STARTUP_COMPLETE.load(Ordering::Acquire) {
            "FlowMix Error"
        } else {
            "FlowMix Startup Error"
        };
        show_error_box(
            title,
            &format!(
                "FlowMix hit an unexpected error and may close.\n\n{info}\n\nPlease send this file with your bug report:\n{}",
                path.display()
            ),
        );
    }
}
