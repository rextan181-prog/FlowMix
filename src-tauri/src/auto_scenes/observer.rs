//! Conservative Windows observations for the pure game tracker.
//! No process is modified; only the foreground/relevant PIDs are queried.
use super::game_mode::{self, Coverage, Foreground, ProcessIdentity};
use std::collections::{HashMap, HashSet};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, GA_ROOT, GWL_STYLE, SM_CMONITORS,
    WS_CAPTION, WS_THICKFRAME,
};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub(super) struct ProcessTable {
    entries: HashMap<u32, (String, u32)>,
}

impl ProcessTable {
    pub(super) fn read() -> Option<Self> {
        use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, GetLastError};
        let snapshot = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        unsafe { Process32FirstW(snapshot.0, &mut entry) }.ok()?;
        let mut entries = HashMap::new();
        loop {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
            entries.insert(entry.th32ProcessID, (name, entry.th32ParentProcessID));
            if unsafe { Process32NextW(snapshot.0, &mut entry) }.is_err() {
                // Incomplete enumeration is not evidence that a game exited.
                if unsafe { GetLastError() } != ERROR_NO_MORE_FILES { return None; }
                break;
            }
        }
        Some(Self { entries })
    }

    pub(super) fn running_exes(&self) -> HashSet<String> {
        self.entries.values().filter(|(name, _)| !name.is_empty())
            .map(|(name, _)| name.clone()).collect()
    }

    fn self_tree(&self, pid: u32) -> bool {
        let self_pid = std::process::id();
        let mut cur = pid;
        let mut seen = HashSet::new();
        while cur != 0 && seen.insert(cur) {
            if cur == self_pid { return true; }
            let Some((_, parent)) = self.entries.get(&cur) else { break; };
            cur = *parent;
        }
        false
    }

    fn identity(&self, pid: u32) -> Option<ProcessIdentity> {
        let (snapshot_name, _) = self.entries.get(&pid)?;
        let process = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
        // A nonzero process exit time means this exact process has ended.
        if exited.dwHighDateTime != 0 || exited.dwLowDateTime != 0 { return None; }
        let start = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len) }.ok()?;
        let actual = String::from_utf16_lossy(path.get(..len as usize)?);
        let id = ProcessIdentity::new(pid, start, &actual)?;
        // A PID may have been reused between the ToolHelp snapshot and OpenProcess.
        if game_mode::normalize_exe(snapshot_name).as_deref() != Some(id.exe_name.as_str()) { return None; }
        Some(id)
    }

    pub(super) fn relevant_running(
        &self, known: HashSet<ProcessIdentity>, foreground: Option<&Foreground>,
    ) -> Option<HashSet<ProcessIdentity>> {
        let mut running = HashSet::new();
        if let Some(fg) = foreground { running.insert(fg.process.clone()); }
        for previous in known {
            if !self.entries.contains_key(&previous.pid) { continue; }
            // Access-denied/query race is UNKNOWN, not absent. If the PID was
            // reused, the fresh identity is different and the old one is gone.
            let fresh = self.identity(previous.pid)?;
            if fresh == previous { running.insert(fresh); }
        }
        Some(running)
    }

    pub(super) fn foreground(&self, excluded_exes: &[String]) -> Option<Foreground> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_invalid()
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd
        {
            return None;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || self.self_tree(pid) { return None; }
        let name = &self.entries.get(&pid)?.0;
        if game_mode::is_excluded(name, excluded_exes) { return None; }
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
        let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
        if mon.is_invalid() { return None; }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !unsafe { GetMonitorInfoW(mon, &mut info) }.as_bool() || !covers_monitor(&rect, &info.rcMonitor) {
            return None;
        }
        // Maximized normal application windows are intentionally not candidates.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        if style == 0 || style & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0 { return None; }
        // Shell's Direct3D fullscreen observation is not per-window. With
        // multiple monitors, do not attribute global D3D state to the foreground
        // HWND; require its verified audio session as for borderless fullscreen.
        let exclusive = unsafe { GetSystemMetrics(SM_CMONITORS) } == 1
            && unsafe { SHQueryUserNotificationState() }.ok() == Some(QUNS_RUNNING_D3D_FULL_SCREEN);
        let process = self.identity(pid)?;
        let mut final_pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut final_pid)) };
        if unsafe { GetForegroundWindow() } != hwnd || final_pid != pid { return None; }
        Some(Foreground {
            process, valid_window: true,
            coverage: if exclusive { Coverage::Fullscreen } else { Coverage::Borderless },
            has_render_audio_session: false,
            self_process_tree: false,
        })
    }
}

/// Compare complete monitor bounds, including negative secondary-monitor
/// coordinates. Do not mistake maximization to work area for fullscreen.
/// Tiny non-client or DPI rounding differences are permitted.
fn covers_monitor(window: &RECT, monitor: &RECT) -> bool {
    if monitor.right <= monitor.left || monitor.bottom <= monitor.top
        || window.right <= window.left || window.bottom <= window.top {
        return false;
    }
    let near = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs() <= 4;
    near(window.left, monitor.left) && near(window.top, monitor.top)
        && near(window.right, monitor.right) && near(window.bottom, monitor.bottom)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coverage_requires_the_whole_monitor_not_work_area_or_spanning_windows() {
        let monitor = RECT { left: -1920, top: -100, right: 0, bottom: 980 };
        assert!(covers_monitor(&monitor, &monitor));
        assert!(covers_monitor(&RECT { left: -1922, right: 2, ..monitor }, &monitor));
        assert!(!covers_monitor(&RECT { bottom: 940, ..monitor }, &monitor));
        assert!(!covers_monitor(&RECT { right: 1920, ..monitor }, &monitor));
        assert!(!covers_monitor(&RECT::default(), &monitor));
    }
}
