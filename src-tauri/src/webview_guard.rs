//! Wait for a previous FlowMix WebView2 browser to leave before creating windows.
//! The caller holds FlowMix's single-instance guard. If ownership, identity or staleness
//! is uncertain, leave the process alone: a stale-window workaround must not kill another app.

use std::{path::Path, time::{Duration, Instant}};
use windows::core::{PCWSTR, PWSTR, HRESULT};
use windows::Win32::Foundation::{CloseHandle, LocalFree, ERROR_NO_MORE_FILES, HANDLE, HLOCAL, NTSTATUS, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{EqualSid, GetTokenInformation, TokenSessionId, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::CommandLineToArgvW;

const WEBVIEW_EXE: &str = "msedgewebview2.exe";
const FLOWMIX_EXE: &str = "flowmix.exe";
const GRACE: Duration = Duration::from_secs(5);
const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(process: HANDLE, class: u32, info: *mut core::ffi::c_void,
        len: u32, ret_len: *mut u32) -> NTSTATUS;
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) { let _ = unsafe { CloseHandle(self.0) }; }
}

fn argv(cmdline: &str) -> Option<Vec<String>> {
    let wide: Vec<u16> = cmdline.encode_utf16().chain([0]).collect();
    let mut count = 0;
    let ptr = unsafe { CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut count) };
    if ptr.is_null() { return None; }
    if count <= 0 { let _ = unsafe { LocalFree(Some(HLOCAL(ptr.cast()))) }; return None; }
    let result = unsafe { std::slice::from_raw_parts(ptr, count as usize) }.iter()
        .map(|p| unsafe { p.to_string() }.ok()).collect::<Option<Vec<_>>>();
    let _ = unsafe { LocalFree(Some(HLOCAL(ptr.cast()))) };
    result
}

fn canonical_dir(path: &str) -> Option<String> {
    let path = Path::new(path);
    if !path.is_absolute() { return None; }
    path.canonicalize().ok()?.into_os_string().into_string().ok()
}

/// Exact, unique browser flags and exact resolved folder, never substring matching.
fn is_flowmix_browser(args: &[String], expected_dir: &str, resolve: impl Fn(&str) -> Option<String>) -> bool {
    if !args.first().and_then(|a| Path::new(a).file_name()?.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(WEBVIEW_EXE)) { return false; }
    let mut directory = None;
    let mut owner = None;
    let mut embedded = None;
    for arg in args.iter().skip(1) {
        let (key, value) = arg.split_once('=').unwrap_or((arg, ""));
        let unique = match key.to_ascii_lowercase().as_str() {
            "--type" => return false,
            "--user-data-dir" => &mut directory,
            "--webview-exe-name" => &mut owner,
            "--embedded-browser-webview" => &mut embedded,
            _ => continue,
        };
        if unique.replace(value).is_some() { return false; }
    }
    owner.is_some_and(|s| s.eq_ignore_ascii_case(FLOWMIX_EXE))
        && embedded == Some("1")
        && directory.and_then(resolve).is_some_and(|d| d.eq_ignore_ascii_case(expected_dir))
}

#[derive(Clone)]
struct ProcessEntry { pid: u32, parent: u32, name: String }

fn processes() -> Option<Vec<ProcessEntry>> {
    let snapshot = OwnedHandle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
    let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    unsafe { Process32FirstW(snapshot.0, &mut entry) }.ok()?;
    let mut out = Vec::new();
    loop {
        let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        out.push(ProcessEntry { pid: entry.th32ProcessID, parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..len]) });
        if let Err(e) = unsafe { Process32NextW(snapshot.0, &mut entry) } {
            // A partial/failed enumeration cannot prove the previous parent is gone.
            if e.code() != HRESULT::from_win32(ERROR_NO_MORE_FILES.0) { return None; }
            break;
        }
    }
    Some(out)
}

fn token(process: HANDLE) -> Option<OwnedHandle> {
    let mut h = HANDLE::default();
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut h) }.ok()?;
    Some(OwnedHandle(h))
}
fn session(t: HANDLE) -> Option<u32> {
    let mut id = 0u32;
    let mut size = 0u32;
    unsafe { GetTokenInformation(t, TokenSessionId, Some((&mut id as *mut u32).cast()), 4, &mut size) }.ok()?;
    (size == 4).then_some(id)
}
fn user(t: HANDLE) -> Option<Vec<usize>> {
    let mut size = 0u32;
    let _ = unsafe { GetTokenInformation(t, TokenUser, None, 0, &mut size) };
    if size < std::mem::size_of::<TOKEN_USER>() as u32 || size > 65536 { return None; }
    let mut buf = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
    unsafe { GetTokenInformation(t, TokenUser, Some(buf.as_mut_ptr().cast()), size, &mut size) }.ok()?;
    Some(buf)
}
fn same_context(a: HANDLE, b: HANDLE) -> Option<bool> {
    let a = token(a)?;
    let b = token(b)?;
    if session(a.0)? != session(b.0)? { return Some(false); }
    let ua = user(a.0)?;
    let ub = user(b.0)?;
    let sa = unsafe { (*ua.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let sb = unsafe { (*ub.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    // Buffers own the SID storage through this comparison. Any error => no match.
    Some(unsafe { EqualSid(sa, sb) }.is_ok())
}

fn command_line(process: HANDLE) -> Option<String> {
    let mut buf = vec![0u64; 4096];
    loop {
        let bytes = (buf.len() * 8) as u32;
        let mut needed = 0;
        let status = unsafe { NtQueryInformationProcess(process, PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr().cast(), bytes, &mut needed) };
        if status.is_ok() { break; }
        if needed > bytes && needed < 1 << 20 {
            buf = vec![0u64; (needed as usize).div_ceil(8)];
        } else { return None; }
    }
    #[repr(C)]
    struct UnicodeString { length: u16, maximum_length: u16, buffer: *const u16 }
    let header = unsafe { &*(buf.as_ptr() as *const UnicodeString) };
    let start = buf.as_ptr() as usize;
    let end = start.checked_add(buf.len() * 8)?;
    let ptr = header.buffer as usize;
    if ptr < start || !ptr.is_multiple_of(2) || !header.length.is_multiple_of(2)
        || header.length > header.maximum_length || ptr.checked_add(header.length as usize)? > end {
        return None;
    }
    Some(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(header.buffer, header.length as usize / 2)
    }))
}

fn image_path(handle: HANDLE) -> Option<String> {
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_FORMAT(0), PWSTR(buffer.as_mut_ptr()), &mut size) }.ok()?;
    canonical_dir(&String::from_utf16(buffer.get(..size as usize)?).ok()?)
}

fn matches(handle: HANDLE, current: HANDLE, expected_dir: &str) -> bool {
    if same_context(handle, current) != Some(true) { return false; }
    let Some(actual_image) = image_path(handle) else { return false; };
    command_line(handle).and_then(|line| argv(&line)).is_some_and(|args| {
        // The real process image must resolve to the command's executable too.
        args.first().and_then(|a| canonical_dir(a)).is_some_and(|a| a.eq_ignore_ascii_case(&actual_image))
            && is_flowmix_browser(&args, expected_dir, canonical_dir)
    })
}

fn fresh_candidate<'a>(old: &ProcessEntry, snapshot: &'a [ProcessEntry]) -> Option<&'a ProcessEntry> {
    snapshot.iter().find(|e| e.pid == old.pid && e.parent == old.parent && e.name.eq_ignore_ascii_case(WEBVIEW_EXE))
}

/// A living or uninspectable parent, another FlowMix in the same context, or a failed
/// snapshot all make termination unsafe. An unrelated PID reuse is conservatively live.
fn orphaned(entry: &ProcessEntry, snapshot: &[ProcessEntry], current: HANDLE, current_pid: u32) -> bool {
    entry.parent != 0
        && !snapshot.iter().any(|e| e.pid == entry.parent)
        && !snapshot.iter().filter(|e| e.pid != current_pid && e.name.eq_ignore_ascii_case(FLOWMIX_EXE))
            .any(|e| unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.pid) }.ok()
                .map(OwnedHandle).and_then(|h| same_context(h.0, current)) != Some(false))
}

pub fn clear_stale_webview() {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return; };
    let dir = Path::new(&local).join("com.flowmix.desktop").join("EBWebView");
    let Some(expected_dir) = dir.to_str().and_then(canonical_dir) else { return; };
    let current = unsafe { GetCurrentProcess() };
    let current_pid = unsafe { GetCurrentProcessId() };
    let Some(snapshot) = processes() else { return; };
    let deadline = Instant::now() + GRACE;
    for e in snapshot.iter().filter(|e| e.name.eq_ignore_ascii_case(WEBVIEW_EXE)) {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        let Ok(h) = (unsafe { OpenProcess(access, false, e.pid) }) else { continue; };
        let h = OwnedHandle(h);
        if !matches(h.0, current, &expected_dir) { continue; }
        let left = deadline.saturating_duration_since(Instant::now());
        match unsafe { WaitForSingleObject(h.0, left.as_millis() as u32) } {
            WAIT_OBJECT_0 => tracing::info!("previous FlowMix WebView2 (pid {}) exited", e.pid),
            WAIT_TIMEOUT => {
                // Recheck identity and orphan status after the bounded wait. Never kill a
                // live parent's browser, or terminate on WAIT_FAILED.
                let Some(now) = processes() else { continue; };
                let Some(fresh) = fresh_candidate(e, &now) else { continue; };
                if !orphaned(fresh, &now, current, current_pid)
                    || !matches(h.0, current, &expected_dir)
                    || unsafe { WaitForSingleObject(h.0, 0) } != WAIT_TIMEOUT { continue; }
                if unsafe { TerminateProcess(h.0, 1) }.is_ok() {
                    let left = (deadline + Duration::from_secs(2)).saturating_duration_since(Instant::now());
                    let _ = unsafe { WaitForSingleObject(h.0, left.as_millis() as u32) };
                    tracing::warn!("orphaned FlowMix WebView2 (pid {}) did not exit; ended it", e.pid);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_own_process_command_line() {
        let me = unsafe { GetCurrentProcess() };
        let line = command_line(me).expect("command line");
        let exe = std::env::current_exe().unwrap();
        assert!(line.contains(exe.file_stem().unwrap().to_string_lossy().as_ref()));
    }
    #[test]
    fn changed_or_missing_snapshot_entry_cannot_prove_orphanhood() {
        let p = ProcessEntry { pid: 44, parent: 11, name: WEBVIEW_EXE.into() };
        assert!(fresh_candidate(&p, std::slice::from_ref(&p)).is_some());
        assert!(fresh_candidate(&p, &[]).is_none());
        assert!(fresh_candidate(&p, &[ProcessEntry { parent: 12, ..p.clone() }]).is_none());
        assert!(fresh_candidate(&p, &[ProcessEntry { name: "unrelated.exe".into(), ..p.clone() }]).is_none());
    }
    #[test]
    fn matches_only_exact_browser_and_folder() {
        let folder = r"C:\Users\u\AppData\Local\com.flowmix.desktop\EBWebView";
        let base = format!(r#""C:\Program Files (x86)\Microsoft\EdgeWebView\Application\159.0.4402.55\msedgewebview2.exe" --embedded-browser-webview=1 --webview-exe-name=flowmix.exe --user-data-dir="{folder}" --noerrdialogs"#);
        let check = |cmd: &str| is_flowmix_browser(&argv(cmd).unwrap(), folder, |s| Some(s.into()));
        assert!(check(&base));
        assert!(!check(&format!("{base} --type=renderer")));
        assert!(!check(&format!("{base} --user-data-dir=\"{folder}\"")));
        assert!(!check(&base.replace(folder, &format!("{folder}-copy"))));
        assert!(!check(&base.replace(folder, &format!("{folder}\\child"))));
        assert!(!check(&base.replace(r"C:\Users\u\", r"C:\Users\other\")));
        assert!(!check(&base.replace("flowmix.exe", "other.exe")));
        assert!(!check(&base.replace("--embedded-browser-webview=1", "--embedded-browser-webview=0")));
    }
}
