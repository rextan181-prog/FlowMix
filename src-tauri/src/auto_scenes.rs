use crate::audio_engine::AudioHandle;
use crate::hotkeys::show_osd_overlay;
use crate::models::{AppConfig, AutoSceneConfig, OsdPayload, RunningProcessInfo, ScheduleConfig};
use crate::profiles::ProfileStore;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{CloseHandle, HANDLE, SYSTEMTIME};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

extern "system" {
    fn GetLocalTime(lp_system_time: *mut SYSTEMTIME);
}

fn current_local_minute_stamp() -> (String, String) {
    let mut st = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut st) };
    (
        format!("{:04}-{:02}-{:02} {:02}:{:02}", st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute),
        format!("{:02}:{:02}", st.wHour, st.wMinute),
    )
}

pub fn match_schedule_for_hhmm(
    hhmm: &str,
    schedule: &ScheduleConfig,
    current_profile_id: Option<&str>,
) -> Option<String> {
    if !schedule.enabled {
        return None;
    }
    let matched = schedule
        .rules
        .iter()
        .find(|r| r.enabled && r.time_hhmm.trim() == hhmm)?;
    if current_profile_id == Some(matched.profile_id.as_str()) {
        return None;
    }
    Some(matched.profile_id.clone())
}

struct SnapshotGuard(HANDLE);
impl Drop for SnapshotGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub fn normalize_exe_name(input: &str) -> String {
    let trimmed = input.trim().trim_matches('"');
    if trimmed.is_empty() {
        return String::new();
    }
    let file_part = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed);
    let lower = file_part.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        lower
    } else {
        format!("{lower}.exe")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoSceneTransition {
    pub target_profile_id: String,
    pub active_rule_id: Option<String>,
    pub reason_label: String,
}

#[derive(Debug, Default)]
pub struct AutoSceneTracker {
    pub previous_profile_id: Option<String>,
    pub active_rule_id: Option<String>,
    pub suppressed_rule_id: Option<String>,
}

impl AutoSceneTracker {
    pub fn notify_manual_profile_switch(&mut self) {
        if let Some(active) = self.active_rule_id.take() {
            self.suppressed_rule_id = Some(active);
        }
        self.previous_profile_id = None;
    }

    pub fn evaluate_tick(
        &mut self,
        running_exes: &HashSet<String>,
        current_profile_id: Option<&str>,
        config: &AutoSceneConfig,
    ) -> Option<AutoSceneTransition> {
        if !config.enabled {
            self.suppressed_rule_id = None;
            if self.active_rule_id.take().is_some() {
                if let Some(prev) = self.previous_profile_id.take() {
                    if current_profile_id != Some(prev.as_str()) {
                        return Some(AutoSceneTransition {
                            target_profile_id: prev,
                            active_rule_id: None,
                            reason_label: "Auto-Scenes Disabled".to_string(),
                        });
                    }
                }
            }
            return None;
        }

        let matched = config.rules.iter().find(|r| {
            if !r.enabled {
                return false;
            }
            let norm = normalize_exe_name(&r.exe_name);
            !norm.is_empty() && running_exes.contains(&norm)
        });

        match matched {
            Some(rule) => {
                if self.suppressed_rule_id.as_deref() == Some(rule.id.as_str()) {
                    return None;
                }
                self.suppressed_rule_id = None;
                if self.active_rule_id.as_deref() == Some(rule.id.as_str()) {
                    return None;
                }

                if self.active_rule_id.is_none() {
                    self.previous_profile_id = current_profile_id.map(str::to_string);
                }
                self.active_rule_id = Some(rule.id.clone());

                if current_profile_id == Some(rule.profile_id.as_str()) {
                    return None;
                }

                Some(AutoSceneTransition {
                    target_profile_id: rule.profile_id.clone(),
                    active_rule_id: Some(rule.id.clone()),
                    reason_label: format!("Matched {}", normalize_exe_name(&rule.exe_name)),
                })
            }
            None => {
                self.suppressed_rule_id = None;
                if self.active_rule_id.take().is_some() {
                    if let Some(prev) = self.previous_profile_id.take() {
                        if current_profile_id != Some(prev.as_str()) {
                            return Some(AutoSceneTransition {
                                target_profile_id: prev,
                                active_rule_id: None,
                                reason_label: "Restored Previous Scene".to_string(),
                            });
                        }
                    }
                }
                None
            }
        }
    }
}

pub fn enumerate_running_exe_set() -> HashSet<String> {
    let mut set = HashSet::new();
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return set;
    };
    let _guard = SnapshotGuard(snap);

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
            if !exe.is_empty() {
                set.insert(exe);
            }
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    set
}

pub fn is_self_process_tree_pid(target_pid: u32) -> bool {
    let self_pid = std::process::id();
    if target_pid == 0 {
        return false;
    }
    if target_pid == self_pid {
        return true;
    }
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return false;
    };
    let _guard = SnapshotGuard(snap);

    let mut parent_of = std::collections::HashMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            parent_of.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }

    let mut cur = target_pid;
    for _ in 0..10 {
        let Some(&ppid) = parent_of.get(&cur) else {
            break;
        };
        if ppid == 0 || ppid == cur {
            break;
        }
        if ppid == self_pid {
            return true;
        }
        cur = ppid;
    }
    false
}

const SYSTEM_PROCESS_NOISE: &[&str] = &[
    "[system process]",
    "system",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "conhost.exe",
    "winlogon.exe",
    "memory compression",
    "sihost.exe",
    "taskhostw.exe",
    "ctfmon.exe",
    "runtimebroker.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "applicationframehost.exe",
    "msedgewebview2.exe",
    "flowmix.exe",
    "backgroundtaskhost.exe",
    "audiodg.exe",
    "spoolsv.exe",
    "wudfhost.exe",
    "dllhost.exe",
    "smartscreen.exe",
    "securityhealthservice.exe",
];

pub fn list_user_processes() -> Vec<RunningProcessInfo> {
    let raw = enumerate_running_exe_set();
    let mut dedup: BTreeMap<String, RunningProcessInfo> = BTreeMap::new();
    for exe in raw {
        if SYSTEM_PROCESS_NOISE.contains(&exe.as_str()) || !exe.ends_with(".exe") {
            continue;
        }
        let stem = exe.trim_end_matches(".exe");
        let mut chars = stem.chars();
        let display_name = match chars.next() {
            Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
            None => exe.clone(),
        };
        dedup.insert(
            exe.clone(),
            RunningProcessInfo {
                exe_name: exe,
                display_name,
            },
        );
    }
    dedup.into_values().collect()
}

pub struct AutoSceneHandle {
    stop: Arc<AtomicBool>,
    tracker: Arc<Mutex<AutoSceneTracker>>,
    worker_thread: Thread,
}

impl AutoSceneHandle {
    pub fn notify_manual_profile_switch(&self) {
        self.tracker.lock().notify_manual_profile_switch();
    }

    pub fn wake(&self) {
        self.worker_thread.unpark();
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        self.worker_thread.unpark();
    }
}

pub fn spawn_auto_scene_watcher(
    app: AppHandle,
    audio: AudioHandle,
    store: Arc<Mutex<ProfileStore>>,
    shared_config: Arc<Mutex<AppConfig>>,
    osd_seq: Arc<AtomicU64>,
) -> Result<AutoSceneHandle, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let tracker = Arc::new(Mutex::new(AutoSceneTracker::default()));

    let stop_thread = Arc::clone(&stop);
    let tracker_thread = Arc::clone(&tracker);

    let join = std::thread::Builder::new()
        .name("flowmix-auto-scenes".to_string())
        .spawn(move || {
            let poll_interval = Duration::from_millis(1750);
            let mut last_schedule_stamp: Option<String> = None;
            while !stop_thread.load(Ordering::Acquire) {
                std::thread::park_timeout(poll_interval);
                if stop_thread.load(Ordering::Acquire) {
                    break;
                }

                let (cfg_snapshot, sched_snapshot, current_id) = {
                    let guard = shared_config.lock();
                    (
                        guard.auto_scenes.clone(),
                        guard.schedule.clone(),
                        guard.active_profile_id.clone(),
                    )
                };

                // Check Day/Night time schedule rules (fires once per matching minute stamp)
                if sched_snapshot.enabled && !sched_snapshot.rules.is_empty() {
                    let (stamp, hhmm) = current_local_minute_stamp();
                    if last_schedule_stamp.as_deref() != Some(stamp.as_str()) {
                        if let Some(target_pid) =
                            match_schedule_for_hhmm(&hhmm, &sched_snapshot, current_id.as_deref())
                        {
                            last_schedule_stamp = Some(stamp);
                            let (profile_opt, updated_cfg) = {
                                let mut st = store.lock();
                                let found = st
                                    .config
                                    .profiles
                                    .iter()
                                    .find(|p| p.id == target_pid)
                                    .cloned();
                                if let Some(ref p) = found {
                                    st.config.active_profile_id = Some(p.id.clone());
                                    st.config.ducking = p.ducking.clone();
                                    let _ = st.save();
                                }
                                let snap_cfg = st.config.clone();
                                (found, snap_cfg)
                            };
                            *shared_config.lock() = updated_cfg.clone();
                            if let Some(profile) = profile_opt {
                                tracker_thread.lock().notify_manual_profile_switch();
                                let app_c = app.clone();
                                let audio_c = audio.clone();
                                let seq_c = Arc::clone(&osd_seq);
                                let profile_name = profile.name.clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Ok(snap) = audio_c.apply_profile(profile.clone()).await {
                                        crate::sync_eq_apo_for_profile(&updated_cfg, &profile).await;
                                        crate::rebuild_tray_menu(&app_c, &updated_cfg, &snap.outputs);
                                        let _ = app_c.emit("audio://sessions", &snap);
                                        let _ = app_c.emit("config://updated", &updated_cfg);
                                        let payload = OsdPayload {
                                            title: format!("Scene: {profile_name}"),
                                            subtitle: format!("SCHEDULE {hhmm}"),
                                            volume: snap.master_volume,
                                            muted: snap.master_muted,
                                            show_bar: false,
                                            icon_base64: None,
                                            kind: "profile".to_string(),
                                            timestamp_ms: SystemTime::now()
                                                .duration_since(UNIX_EPOCH)
                                                .map(|d| d.as_millis() as u64)
                                                .unwrap_or(0),
                                        };
                                        show_osd_overlay(&app_c, &seq_c, payload).await;
                                    }
                                });
                                continue;
                            }
                        } else {
                            last_schedule_stamp = Some(stamp);
                        }
                    }
                }

                if !cfg_snapshot.enabled && cfg_snapshot.active_rule_id.is_none() {
                    continue;
                }

                let running = enumerate_running_exe_set();
                let transition = {
                    let mut tr = tracker_thread.lock();
                    tr.evaluate_tick(&running, current_id.as_deref(), &cfg_snapshot)
                };

                if let Some(tr) = transition {
                    let (target_profile_opt, updated_cfg) = {
                        let mut st = store.lock();
                        st.config.auto_scenes.active_rule_id = tr.active_rule_id.clone();
                        let found = st
                            .config
                            .profiles
                            .iter()
                            .find(|p| p.id == tr.target_profile_id)
                            .cloned();
                        if let Some(ref p) = found {
                            st.config.active_profile_id = Some(p.id.clone());
                            st.config.ducking = p.ducking.clone();
                            let _ = st.save();
                        }
                        let snap_cfg = st.config.clone();
                        (found, snap_cfg)
                    };
                    *shared_config.lock() = updated_cfg.clone();

                    if let Some(profile) = target_profile_opt {
                        let app_c = app.clone();
                        let audio_c = audio.clone();
                        let seq_c = Arc::clone(&osd_seq);
                        let reason = tr.reason_label.clone();
                        let profile_name = profile.name.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Ok(snap) = audio_c.apply_profile(profile.clone()).await {
                                crate::sync_eq_apo_for_profile(&updated_cfg, &profile).await;
                                crate::rebuild_tray_menu(&app_c, &updated_cfg, &snap.outputs);
                                let _ = app_c.emit("audio://sessions", &snap);
                                let _ = app_c.emit("config://updated", &updated_cfg);

                                let payload = OsdPayload {
                                    title: format!("Scene: {profile_name}"),
                                    subtitle: reason,
                                    volume: snap.master_volume,
                                    muted: snap.master_muted,
                                    show_bar: false,
                                    icon_base64: None,
                                    kind: "profile".to_string(),
                                    timestamp_ms: SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .map(|d| d.as_millis() as u64)
                                        .unwrap_or(0),
                                };
                                show_osd_overlay(&app_c, &seq_c, payload).await;
                            }
                        });
                    }
                }
            }
        })
        .map_err(|e| format!("Failed to spawn auto-scenes watcher: {e}"))?;

    Ok(AutoSceneHandle {
        stop,
        tracker,
        worker_thread: join.thread().clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AutoSceneRule;

    #[test]
    fn exe_name_normalization_handles_paths_and_extensions() {
        assert_eq!(normalize_exe_name("Deadlock"), "deadlock.exe");
        assert_eq!(
            normalize_exe_name(r#"C:\Games\VALORANT\VALORANT-Win64-Shipping.exe"#),
            "valorant-win64-shipping.exe"
        );
        assert_eq!(normalize_exe_name("  \"Spotify.EXE\" "), "spotify.exe");
    }

    #[test]
    fn auto_scene_switches_on_launch_and_restores_on_exit() {
        let cfg = AutoSceneConfig {
            enabled: true,
            active_rule_id: None,
            rules: vec![AutoSceneRule {
                id: "r1".to_string(),
                exe_name: "deadlock.exe".to_string(),
                profile_id: "gaming".to_string(),
                enabled: true,
            }],
        };

        let mut tracker = AutoSceneTracker::default();
        let mut running = HashSet::new();
        running.insert("chrome.exe".to_string());

        // Not running yet -> no change
        assert_eq!(
            tracker.evaluate_tick(&running, Some("focus"), &cfg),
            None
        );

        // Game launches -> switches from "focus" to "gaming"
        running.insert("deadlock.exe".to_string());
        let enter = tracker
            .evaluate_tick(&running, Some("focus"), &cfg)
            .expect("should switch to gaming");
        assert_eq!(enter.target_profile_id, "gaming");
        assert_eq!(enter.active_rule_id.as_deref(), Some("r1"));

        // Still running on next tick -> no redundant transition
        assert_eq!(
            tracker.evaluate_tick(&running, Some("gaming"), &cfg),
            None
        );

        // Game exits -> restores previous "focus" profile
        running.remove("deadlock.exe");
        let exit = tracker
            .evaluate_tick(&running, Some("gaming"), &cfg)
            .expect("should restore focus");
        assert_eq!(exit.target_profile_id, "focus");
        assert_eq!(exit.active_rule_id, None);
    }

    #[test]
    fn manual_override_suppresses_rule_until_process_exits() {
        let cfg = AutoSceneConfig {
            enabled: true,
            active_rule_id: None,
            rules: vec![AutoSceneRule {
                id: "r1".to_string(),
                exe_name: "cs2.exe".to_string(),
                profile_id: "gaming".to_string(),
                enabled: true,
            }],
        };

        let mut tracker = AutoSceneTracker::default();
        let mut running = HashSet::new();
        running.insert("cs2.exe".to_string());

        let enter = tracker.evaluate_tick(&running, Some("media"), &cfg);
        assert_eq!(enter.unwrap().target_profile_id, "gaming");

        // User manually selects Focus while cs2 is still running
        tracker.notify_manual_profile_switch();
        assert_eq!(
            tracker.evaluate_tick(&running, Some("focus"), &cfg),
            None
        );

        // Once cs2 closes, suppression resets so next launch triggers again
        running.remove("cs2.exe");
        assert_eq!(
            tracker.evaluate_tick(&running, Some("focus"), &cfg),
            None
        );

        running.insert("cs2.exe".to_string());
        let reenter = tracker.evaluate_tick(&running, Some("focus"), &cfg);
        assert_eq!(reenter.unwrap().target_profile_id, "gaming");
    }

    #[test]
    fn schedule_matcher_triggers_only_on_matching_enabled_time() {
        use crate::models::ScheduleRule;
        let sched = ScheduleConfig {
            enabled: true,
            rules: vec![
                ScheduleRule {
                    id: "night".to_string(),
                    time_hhmm: "23:00".to_string(),
                    profile_id: "focus".to_string(),
                    enabled: true,
                },
                ScheduleRule {
                    id: "day".to_string(),
                    time_hhmm: "09:00".to_string(),
                    profile_id: "gaming".to_string(),
                    enabled: false,
                },
            ],
        };
        assert_eq!(
            match_schedule_for_hhmm("23:00", &sched, Some("gaming")),
            Some("focus".to_string())
        );
        assert_eq!(match_schedule_for_hhmm("23:00", &sched, Some("focus")), None);
        assert_eq!(match_schedule_for_hhmm("09:00", &sched, Some("focus")), None);
        assert_eq!(match_schedule_for_hhmm("15:30", &sched, Some("gaming")), None);
    }
}
