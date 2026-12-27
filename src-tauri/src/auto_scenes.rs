pub(crate) mod game_mode;
mod observer;
use crate::audio_engine::{AudioHandle, ProfileRouteMode};
use crate::hotkeys::show_osd_overlay;
use crate::models::{AppConfig, AutoSceneConfig, OsdPayload, RunningProcessInfo};
#[cfg(test)]
use crate::models::ScheduleConfig;
use crate::profiles::ProfileStore;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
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

#[cfg(test)]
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

#[derive(Debug, Default, Clone)]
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
    game: Arc<Mutex<game_mode::Tracker>>,
    worker_thread: Thread,
}

fn snake_name(value: impl std::fmt::Debug) -> String {
    let mut out = String::new();
    for (i, c) in format!("{value:?}").chars().enumerate() {
        if i > 0 && c.is_ascii_uppercase() { out.push('_'); }
        out.push(c.to_ascii_lowercase());
    }
    out
}

fn game_status(status: &game_mode::Status) -> crate::models::GameModeStatus {
    crate::models::GameModeStatus {
        phase: snake_name(status.phase),
        reason: snake_name(status.reason),
        process: status.process.as_ref().map(|p| crate::models::GameProcessStatus {
            pid: p.pid,
            started_at: p.started_at.to_string(),
            exe_name: p.exe_name.clone(),
        }),
        profile_id: status.profile_id.clone(),
        elapsed_ms: status.elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
    }
}

impl AutoSceneHandle {
    /// Called only under the serialized profile coordinator lock.
    pub fn notify_manual_profile_switch(&self) {
        self.tracker.lock().notify_manual_profile_switch();
        self.game.lock().notify_manual_profile_switch();
    }

    pub(crate) fn game_status(&self) -> crate::models::GameModeStatus {
        game_status(self.game.lock().status())
    }

    pub(crate) fn emit_game_status(&self, app: &AppHandle) {
        let _ = app.emit("game://status", self.game_status());
    }

    pub(crate) fn owned_previous_profile(&self, current: Option<&str>, active_rule_id: Option<&str>) -> Option<String> {
        if let Some(previous) = self.game.lock().owned_previous_profile(current) {
            return Some(previous.to_owned());
        }
        let tracker = self.tracker.lock();
        if active_rule_id.is_some() && tracker.active_rule_id.as_deref() == active_rule_id {
            return tracker.previous_profile_id.clone();
        }
        None
    }

    pub fn wake(&self) {
        self.worker_thread.unpark();
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        self.worker_thread.unpark();
    }
}

async fn show_profile_osd(
    app: &AppHandle, st: &crate::InnerAppState, snap: &crate::models::AudioSnapshot,
    cfg: &AppConfig, reason: &str,
) {
    let name = cfg.active_profile_id.as_ref().and_then(|id| cfg.profiles.iter().find(|p| &p.id == id))
        .map(|p| p.name.as_str()).unwrap_or("Scene");
    let payload = OsdPayload {
        title: format!("Scene: {name}"),
        subtitle: reason.to_owned(),
        volume: snap.master_volume, muted: snap.master_muted,
        show_bar: false, icon_base64: None, kind: "profile".to_string(),
        timestamp_ms: SystemTime::now().duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64).unwrap_or(0),
    };
    show_osd_overlay(app, &st.osd_seq, payload).await;
}

/// Under coordinator lock: only a matching token and matching current
/// profile can write. Acknowledge actual audio state, not just desired config.
async fn apply_game_intent(
    app: &AppHandle, st: &crate::InnerAppState, intent: game_mode::Transition,
) -> Result<(), String> {
    if !st.auto_scenes.game.lock().is_transition_current(intent.token) {
        return Err("Obsolete game transition".into());
    }
    let result = crate::profile_switch::apply_locked(
        app, st, &intent.target_profile_id, None, Some(&intent.expected_current_profile_id),
        match intent.kind {
            game_mode::TransitionKind::Enter => ProfileRouteMode::Temporary,
            game_mode::TransitionKind::Restore => ProfileRouteMode::Restore,
        },
    ).await;
    let actual = match &result {
        Ok((snap, _)) => snap.active_profile_id.clone(),
        Err(_) => st.audio.get_snapshot().await.ok().and_then(|s| s.active_profile_id),
    };
    st.auto_scenes.game.lock().finish_transition(intent.token, result.is_ok(), actual.as_deref());
    if intent.kind==game_mode::TransitionKind::Restore && result.is_err() {
        crate::profile_switch::pause_unconfirmed_restore_locked(st);
    }
    st.auto_scenes.emit_game_status(app);
    match result {
        Ok((snap, cfg)) => {
            let reason = match intent.kind {
                game_mode::TransitionKind::Enter => format!("GAME: {}", intent.process.exe_name),
                game_mode::TransitionKind::Restore => "Game profile restored".to_string(),
            };
            show_profile_osd(app, st, &snap, &cfg, &reason).await;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// "This is not a game" must refer to the current process identity and the
/// exclusion must be durably saved before revoking automatic ownership.
pub(crate) async fn dismiss_game(
    app: &AppHandle, st: &crate::InnerAppState, process: crate::models::GameProcessStatus,
) -> Result<crate::models::GameModeStatus, String> {
    let _guard = st.profile_switch.serial.lock().await;
    let identity = game_mode::ProcessIdentity::new(
        process.pid, process.started_at.parse().map_err(|_| "Invalid process identity")?, &process.exe_name,
    ).ok_or("Invalid process identity")?;
    {
        let game = st.auto_scenes.game.lock();
        let status = game.status();
        if status.process.as_ref() != Some(&identity) || !matches!(status.phase,
            game_mode::Phase::Pending | game_mode::Phase::Entering | game_mode::Phase::Active)
        {
            return Err("Game candidate changed".into());
        }
    }
    let (current, available) = {
        let mut store = st.store.lock();
        let mut config = store.config.auto_scenes.clone();
        if !config.game_mode.excluded_exes.contains(&identity.exe_name) {
            if config.game_mode.excluded_exes.len() >= 512 { return Err("Game exclusion list is full".into()); }
            config.game_mode.excluded_exes.push(identity.exe_name.clone());
        }
        store.set_auto_scenes(config)?;
        let current = store.config.active_profile_id.clone();
        let available: HashSet<String> = store.config.profiles.iter().map(|p| p.id.clone()).collect();
        (current, available)
    };
    let dismissal = st.auto_scenes.game.lock().dismiss(&identity, current.as_deref(), &available)
        .ok_or("Game candidate changed")?;
    debug_assert_eq!(dismissal.excluded_exe, identity.exe_name);
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    if let Some(restore) = dismissal.restore {
        apply_game_intent(app, st, restore).await?;
    } else {
        st.auto_scenes.emit_game_status(app);
    }
    Ok(st.auto_scenes.game_status())
}

fn commit_rule_tracker(
    st: &crate::InnerAppState, next: AutoSceneTracker,
) -> Result<(), String> {
    {
        let mut store = st.store.lock();
        if store.config.auto_scenes.active_rule_id != next.active_rule_id {
            let old = std::mem::replace(&mut store.config.auto_scenes.active_rule_id,
                next.active_rule_id.clone());
            if let Err(e) = store.save() {
                store.config.auto_scenes.active_rule_id = old;
                return Err(e);
            }
        }
    }
    *st.auto_scenes.tracker.lock() = next;
    Ok(())
}

async fn worker_tick(
    app: &AppHandle, st: &crate::InnerAppState, started: std::time::Instant,
    last_schedule_stamp: &mut Option<String>,
) {
    let _guard = st.profile_switch.serial.lock().await;
    if crate::shutdown_started() || st.profile_switch.recovery_pending() { return; }
    if let Err(e) = crate::profile_switch::maybe_clear_restored_locked(st).await {
        // Pending disconnected routes are normal; the engine's status event
        // exposes them. Never clear the crash marker solely on plan acceptance.
        tracing::debug!("Temporary route recovery pending: {e}");
    }
    let cfg = st.store.lock().config.clone();
    let current_id = cfg.active_profile_id.as_deref();
    let available: HashSet<_> = cfg.profiles.iter().map(|p| p.id.clone()).collect();

    // Schedule is an explicit choice, including when it selects the
    // currently active game profile. That choice revokes game restoration.
    if cfg.schedule.enabled && !cfg.schedule.rules.is_empty() {
        let (stamp, hhmm) = current_local_minute_stamp();
        if last_schedule_stamp.as_deref() != Some(&stamp) {
            *last_schedule_stamp = Some(stamp);
            if let Some(rule) = cfg.schedule.rules.iter().find(|r| r.enabled
                && r.time_hhmm.trim() == hhmm && available.contains(&r.profile_id))
            {
                match crate::profile_switch::permanent_choice_locked(app, st, &rule.profile_id, current_id).await {
                    Ok((snap, next)) => show_profile_osd(app, st, &snap, &next, &format!("SCHEDULE {hhmm}")).await,
                    Err(e) => tracing::warn!("Schedule profile switch failed: {e}"),
                }
                return;
            }
        }
    }

    let rules = &cfg.auto_scenes;
    let old_game_status = st.auto_scenes.game_status();
    // A single ToolHelp snapshot supplies existing process rules and game
    // candidates. Failed enumeration is not interpreted as "everything exited".
    let table = observer::ProcessTable::read();
    let explicit_running = table.as_ref().map(observer::ProcessTable::running_exes);
    let matched_rule = explicit_running.as_ref().and_then(|running| {
        rules.rules.iter().find(|rule| rules.enabled && rule.enabled && available.contains(&rule.profile_id)
            && running.contains(&normalize_exe_name(&rule.exe_name)))
    });
    let preemption_baseline = st.auto_scenes.game.lock().owned_previous_profile(current_id).map(str::to_owned);
    let old_tracker = st.auto_scenes.tracker.lock().clone();
    let mut next = old_tracker.clone();
    // Preserve existing explicit rules' order. Ignore references to deleted
    // profiles, rather than suppressing every valid later rule indefinitely.
    let mut valid_rules = rules.clone();
    valid_rules.rules.retain(|rule| available.contains(&rule.profile_id));
    let explicit = if !rules.enabled {
        next.evaluate_tick(&HashSet::new(), current_id, &valid_rules)
    } else if let Some(running) = &explicit_running {
        next.evaluate_tick(running, current_id, &valid_rules)
    } else {
        None
    };
    if old_tracker.active_rule_id.is_none() && next.active_rule_id.is_some() {
        if let Some(baseline) = preemption_baseline {
            next.previous_profile_id = Some(baseline);
        }
    }
    if let Some(transition) = explicit {
        match crate::profile_switch::apply_locked(
            app, st, &transition.target_profile_id, transition.active_rule_id.clone(), current_id,
            if transition.active_rule_id.is_some() { ProfileRouteMode::Temporary }
            else { ProfileRouteMode::Restore },
        ).await {
            Ok((snap, updated)) => {
                *st.auto_scenes.tracker.lock() = next;
                // The explicit process rule now owns the profile, so never let
                // the older game restore across it.
                st.auto_scenes.game.lock().evaluate(game_mode::Tick {
                    now: started.elapsed(), preferences: game_mode::Preferences::default(),
                    current_profile_id: updated.active_profile_id.as_deref(),
                    available_profiles: &available, foreground: None, running: None,
                    higher_priority: transition.active_rule_id.is_some(),
                });
                st.auto_scenes.emit_game_status(app);
                show_profile_osd(app, st, &snap, &updated, &transition.reason_label).await;
            }
            Err(e) => {
                tracing::warn!("Explicit auto-scene failed: {e}");
                let actual = st.audio.get_snapshot().await.ok().and_then(|s| s.active_profile_id);
                let stored = st.store.lock().config.active_profile_id.clone();
                if actual.as_deref() == Some(transition.target_profile_id.as_str()) && stored == actual {
                    // Profile selected, but a route/ancillary step failed.
                    // Keep the new rule's restoration baseline rather than
                    // leaving the actually selected temporary profile ownerless.
                    *st.auto_scenes.tracker.lock() = next;
                    if transition.active_rule_id.is_some() {
                        st.auto_scenes.game.lock().evaluate(game_mode::Tick {
                            now: started.elapsed(), preferences: game_mode::Preferences::default(),
                            current_profile_id: actual.as_deref(), available_profiles: &available,
                            foreground: None, running: None, higher_priority: true,
                        });
                        st.auto_scenes.emit_game_status(app);
                    }
                } else {
                    next.notify_manual_profile_switch();
                    let _ = commit_rule_tracker(st, next);
                }
            }
        }
        return;
    }
    let explicit_owns = next.active_rule_id.is_some();
    let rule_match = matched_rule.is_some();
    let metadata_changed = old_tracker.active_rule_id != next.active_rule_id;
    if let Err(e) = commit_rule_tracker(st, next) {
        tracing::warn!("Could not save explicit scene ownership: {e}");
        return;
    }
    if old_tracker.active_rule_id.is_some() && !explicit_owns
        && cfg.temporary_profile_recovery.is_some()
    {
        // Explicit rule ended while already on the baseline profile. Although
        // no volume/profile transition is needed, its route lease still has
        // to be released, including outstanding disconnected-app restores.
        if let Err(e) = crate::profile_switch::refresh_routes_locked(st, ProfileRouteMode::Restore).await {
            tracing::warn!("Explicit scene route restoration not accepted: {e}");
        } else if let Err(e) = crate::profile_switch::maybe_clear_restored_locked(st).await {
            tracing::debug!("Explicit scene route restoration remains pending: {e}");
        }
    }
    if metadata_changed {
        let updated = st.sync_shared_config();
        let _ = app.emit("config://updated", &updated);
    }

    let preferences = game_mode::Preferences {
        enabled: rules.enabled && rules.game_mode.enabled,
        profile_id: rules.game_mode.profile_id.as_deref(),
        excluded_exes: &rules.game_mode.excluded_exes,
    };
    let known = st.auto_scenes.game.lock().known_processes();
    let game_active = matches!(st.auto_scenes.game.lock().status().phase,
        game_mode::Phase::Active | game_mode::Phase::Entering | game_mode::Phase::Restoring);
    // A suppressed explicit rule is a manual choice. Do not start a fresh
    // auto game over it; an already-owned game may still finish naturally.
    let priority = explicit_owns || (!game_active && (rule_match
        || (explicit_running.is_none() && rules.enabled && !valid_rules.rules.is_empty())));
    let mut foreground = if preferences.enabled && !priority {
        table.as_ref().and_then(|t| t.foreground(preferences.excluded_exes))
    } else { None };
    if let Some(fg) = foreground.as_mut() {
        if fg.coverage == game_mode::Coverage::Borderless {
            fg.has_render_audio_session = st.audio.get_snapshot().await.ok().is_some_and(|snap| {
                snap.groups.iter().flat_map(|group| &group.sessions).any(|s| {
                    s.pid == fg.process.pid && s.is_active_session && !s.is_system_sounds
                })
            });
        }
    }
    let running = table.as_ref().and_then(|t| t.relevant_running(known, foreground.as_ref()));
    let transition = st.auto_scenes.game.lock().evaluate(game_mode::Tick {
        now: started.elapsed(), preferences,
        current_profile_id: current_id, available_profiles: &available,
        foreground: foreground.as_ref(), running: running.as_ref(), higher_priority: priority,
    });
    if let Some(intent) = transition {
        if let Err(e) = apply_game_intent(app, st, intent).await {
            tracing::warn!("Game mode profile switch failed: {e}");
        }
    } else if old_game_status != st.auto_scenes.game_status() {
        st.auto_scenes.emit_game_status(app);
    }
}

pub fn spawn_auto_scene_watcher(
    app: AppHandle,
    _audio: AudioHandle,
    _store: Arc<Mutex<ProfileStore>>,
    shared_config: Arc<Mutex<AppConfig>>,
    _osd_seq: Arc<AtomicU64>,
) -> Result<AutoSceneHandle, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let tracker = Arc::new(Mutex::new(AutoSceneTracker::default()));
    let game = Arc::new(Mutex::new(game_mode::Tracker::default()));
    let stop_thread = Arc::clone(&stop);
    let join = std::thread::Builder::new().name("flowmix-auto-scenes".to_string())
        .spawn(move || {
            let started = std::time::Instant::now();
            let mut last_schedule_stamp: Option<String> = None;
            while !stop_thread.load(Ordering::Acquire) {
                let enabled = {
                    let cfg = shared_config.lock();
                    cfg.auto_scenes.enabled && cfg.auto_scenes.game_mode.enabled
                };
                std::thread::park_timeout(Duration::from_millis(if enabled { 500 } else { 1750 }));
                if stop_thread.load(Ordering::Acquire) || crate::shutdown_started() { break; }
                let Some(st) = app.try_state::<crate::AppState>().and_then(|s| s.try_get()) else { continue; };
                // One synchronous worker iteration; no overlapping automatic
                // tasks capturing stale profile configurations.
                tauri::async_runtime::block_on(worker_tick(&app, &st, started, &mut last_schedule_stamp));
            }
        }).map_err(|e| format!("Failed to spawn auto-scenes watcher: {e}"))?;
    Ok(AutoSceneHandle { stop, tracker, game, worker_thread: join.thread().clone() })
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
            game_mode: Default::default(),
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
            game_mode: Default::default(),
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
