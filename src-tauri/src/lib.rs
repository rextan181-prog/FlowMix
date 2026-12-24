mod audio_doctor;
mod audio_engine;
mod audio_mirror;
mod auto_scenes;
mod autoeq;
mod autostart;
mod ducking_engine;
mod eq_apo;
mod eq_sync;
mod file_dialog;
mod hotkeys;
mod icon_extractor;
mod logging;
mod midi_engine;
mod models;
mod peak_guard;
mod profiles;
mod profile_switch;
mod qrcode;
mod remote_server;
mod sidetone;
mod scene_share;
mod updater;
mod tray_menu_gate;
mod webview_guard;
mod volume_journal;
mod windows_audio_settings;

use audio_engine::{spawn_audio_engine, AudioHandle, AudioProbeReport, ComHealthReport};
use audio_mirror::{spawn_audio_mirror, AudioMirrorHandle};
use auto_scenes::{list_user_processes, spawn_auto_scene_watcher, AutoSceneHandle};
use eq_sync::Change as EqChange;
use hotkeys::{show_osd_overlay, spawn_hotkey_manager, HotkeyHandle};
use midi_engine::{list_midi_input_devices, spawn_midi_engine, MidiHandle};
use models::{
    AppConfig, AudioDevice, AudioMirrorConfig, AudioMirrorStatus, AudioProfile, AudioSnapshot,
    AutoSceneConfig, DeviceFlow, DuckingConfig, EqApoStatus, EqBandConfig, HoldDuckShortcut,
    HotkeyBinding, HudConfig, MidiConfig, MidiDeviceInfo, MidiKind, OsdPayload, PeakGuardConfig,
    RemoteServerConfig, RemoteStatus, RunningProcessInfo, ScheduleConfig, SidetoneConfig,
    SidetoneStatus, ToggleDevicesConfig,
};
use parking_lot::Mutex;
use profiles::ProfileStore;
use remote_server::{spawn_remote_server, RemoteHandle};
use sidetone::{spawn_sidetone_engine, SidetoneHandle};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::menu::{CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, State, WindowEvent};

struct InnerAppState {
    audio: AudioHandle,
    hotkeys: HotkeyHandle,
    auto_scenes: AutoSceneHandle,
    midi: MidiHandle,
    remote: RemoteHandle,
    mirror: AudioMirrorHandle,
    sidetone: SidetoneHandle,
    store: Arc<Mutex<ProfileStore>>,
    eq: tokio::sync::Mutex<eq_sync::Runtime>,
    profile_switch: profile_switch::Coordinator,
    shared_config: Arc<Mutex<AppConfig>>,
    osd_seq: Arc<AtomicU64>,
    flyout_last_hidden_ms: Arc<AtomicU64>,
    normal_window_size: Mutex<Option<(f64, f64)>>,
    last_tray_master_pct: AtomicU32,
    last_tray_mic_muted: AtomicBool,
}

impl InnerAppState {
    fn sync_shared_config(&self) -> AppConfig {
        let mut cfg = self.store.lock().config.clone();
        cfg.app_meter_config_generation = self.audio.app_meter_config_generation(&cfg.ducking);
        let errors = self.hotkeys.get_registration_errors();
        for hk in &mut cfg.hotkeys {
            hk.registration_error = errors.get(&hk.id).cloned().flatten();
        }
        *self.shared_config.lock() = cfg.clone();
        cfg
    }
}

struct AppState(Arc<std::sync::OnceLock<Arc<InnerAppState>>>);

impl AppState {
    fn new() -> Self {
        Self(Arc::new(std::sync::OnceLock::new()))
    }

    fn init(&self, inner: InnerAppState) {
        let _ = self.0.set(Arc::new(inner));
    }

    fn try_get(&self) -> Option<Arc<InnerAppState>> {
        self.0.get().cloned()
    }

    async fn ready(&self) -> Result<&Arc<InnerAppState>, String> {
        if let Some(st) = self.0.get() {
            return Ok(st);
        }
        for _ in 0..300 {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            if let Some(st) = self.0.get() {
                return Ok(st);
            }
        }
        Err("FlowMix backend initialization timed out".to_string())
    }
}

#[tauri::command]
async fn ping_com_mta(state: State<'_, AppState>) -> Result<ComHealthReport, String> {
    let st = state.ready().await?;
    st.audio.ping_com_mta().await
}

#[tauri::command]
async fn get_audio_snapshot(state: State<'_, AppState>) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    st.audio.get_snapshot().await
}

#[tauri::command]
async fn get_app_config(state: State<'_, AppState>) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    Ok(st.sync_shared_config())
}

/// Returns (once) a user-facing notice if `config.json` had to be repaired or restored at startup.
#[tauri::command]
async fn take_config_notice(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let st = state.ready().await?;
    let notice = st.store.lock().take_notice();
    Ok(notice)
}

#[tauri::command]
async fn set_default_device(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: String,
    flow: DeviceFlow,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    let snap = st.audio.set_default_device(device_id, flow).await?;
    rebuild_tray_menu(&app, &st.store.lock().config, &snap.outputs);
    let _ = app.emit("audio://sessions", &snap);
    Ok(snap)
}

#[tauri::command]
async fn set_app_output_device(
    state: State<'_, AppState>,
    app_key: String,
    device_id: Option<String>,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    st.audio.set_app_output_device(app_key, device_id).await
}

#[tauri::command]
async fn set_master_volume(
    app: AppHandle,
    state: State<'_, AppState>,
    volume: f32,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_master_volume(volume).await?;
    st.last_tray_master_pct.store(
        (volume.clamp(0.0, 1.0) * 100.0).round() as u32,
        Ordering::Release,
    );
    sync_tray_tooltip(&app);
    Ok(())
}

#[tauri::command]
async fn set_master_mute(state: State<'_, AppState>, muted: bool) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_master_mute(muted).await
}

#[tauri::command]
async fn set_app_volume(
    state: State<'_, AppState>,
    app_key: String,
    volume: f32,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_app_volume(app_key, volume).await
}

#[tauri::command]
async fn set_session_volume(
    state: State<'_, AppState>,
    session_id: String,
    volume: f32,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_session_volume(session_id, volume).await
}

#[tauri::command]
async fn set_app_mute(
    state: State<'_, AppState>,
    app_key: String,
    muted: bool,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_app_mute(app_key, muted).await
}

#[tauri::command]
async fn set_session_mute(
    state: State<'_, AppState>,
    session_id: String,
    muted: bool,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_session_mute(session_id, muted).await
}

#[tauri::command]
async fn set_app_solo(
    state: State<'_, AppState>,
    app_key: String,
    solo: bool,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    st.audio.set_app_solo(app_key, solo).await
}

#[tauri::command]
async fn set_device_volume(
    state: State<'_, AppState>,
    device_id: String,
    flow: DeviceFlow,
    volume: f32,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_device_volume(device_id, flow, volume).await
}

#[tauri::command]
async fn set_device_mute(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: String,
    flow: DeviceFlow,
    muted: bool,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    let snap = st.audio.set_device_mute(device_id, flow, muted).await?;
    if flow == DeviceFlow::Capture {
        update_tray_mic_indicator(&app, snap.default_input_muted);
    }
    Ok(snap)
}

#[tauri::command]
async fn set_app_balance(
    state: State<'_, AppState>,
    app_key: String,
    balance: f32,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_app_balance(app_key, balance).await
}

#[tauri::command]
async fn toggle_output_pair_now(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    let (dev_a, dev_b) = {
        let store = st.store.lock();
        (
            store.config.toggle_devices.device_a_id.clone(),
            store.config.toggle_devices.device_b_id.clone(),
        )
    };
    let snap = st.audio.toggle_output_pair(dev_a, dev_b).await?;
    let cfg = st.shared_config.lock().clone();
    rebuild_tray_menu(&app, &cfg, &snap.outputs);
    let _ = app.emit("audio://sessions", &snap);
    Ok(snap)
}

#[tauri::command]
async fn set_sleep_fade(
    app: AppHandle,
    state: State<'_, AppState>,
    delay_seconds: Option<u32>,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    let snap = st.audio.set_sleep_fade(delay_seconds).await?;
    let _ = app.emit("audio://sessions", &snap);
    Ok(snap)
}

#[tauri::command]
async fn unmute_all_apps(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    let snap = st.audio.unmute_all_apps().await?;
    let _ = app.emit("audio://sessions", &snap);
    Ok(snap)
}

#[tauri::command]
async fn toggle_pin_app(
    state: State<'_, AppState>,
    app_key: String,
    pinned: bool,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    let (snap, pinned_list) = st.audio.toggle_pin_app(app_key, pinned).await?;
    {
        let mut store = st.store.lock();
        store.set_pinned_apps(pinned_list)?;
    }
    st.sync_shared_config();
    Ok(snap)
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

async fn push_display_prefs(st: &InnerAppState) -> Result<(AudioSnapshot, AppConfig), String> {
    let (hide_system, hidden_keys, locked_keys, order, dca_groups, cfg) = {
        let store = st.store.lock();
        let hidden: Vec<String> = store
            .config
            .hidden_apps
            .iter()
            .map(|h| h.app_key.clone())
            .collect();
        (
            store.config.hide_system_apps,
            hidden,
            store.config.locked_apps.clone(),
            store.config.channel_order.clone(),
            store.config.dca_groups.clone(),
            store.config.clone(),
        )
    };
    *st.shared_config.lock() = cfg.clone();
    let snap = st
        .audio
        .set_display_prefs(hide_system, hidden_keys, locked_keys, order, dca_groups)
        .await?;
    Ok((snap, cfg))
}

#[tauri::command]
async fn set_app_dca_group(
    app: AppHandle,
    state: State<'_, AppState>,
    app_key: String,
    group: Option<String>,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    let key = crate::icon_extractor::canonicalize_saved_key(&app_key);
    {
        let mut store = st.store.lock();
        let mut dca = store.config.dca_groups.clone();
        match group.as_deref() {
            Some("A") | Some("B") => {
                dca.insert(key, group.unwrap());
            }
            _ => {
                dca.remove(&key);
            }
        }
        store.set_dca_groups(dca)?;
    }
    let (snap, cfg) = push_display_prefs(st).await?;
    let _ = app.emit("audio://sessions", &snap);
    let _ = app.emit("config://updated", &cfg);
    Ok((snap, cfg))
}

#[tauri::command]
async fn set_peak_guard_config(
    app: AppHandle,
    state: State<'_, AppState>,
    peak_guard: PeakGuardConfig,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_peak_guard(peak_guard.clone())?;
    }
    st.audio.set_peak_guard_config(peak_guard).await?;
    let cfg = st.sync_shared_config();
    let snap = st.audio.get_snapshot().await?;
    let _ = app.emit("audio://sessions", &snap);
    let _ = app.emit("config://updated", &cfg);
    Ok((snap, cfg))
}

#[tauri::command]
async fn toggle_peak_guard_app(
    app: AppHandle,
    state: State<'_, AppState>,
    app_key: String,
    guarded: bool,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    let key = crate::icon_extractor::canonicalize_saved_key(&app_key);
    let next_pg = {
        let mut store = st.store.lock();
        let mut pg = store.config.peak_guard.clone();
        if guarded {
            if !pg.app_keys.contains(&key) {
                pg.app_keys.push(key);
            }
        } else {
            pg.app_keys.retain(|k| k != &key);
        }
        store.set_peak_guard(pg.clone())?;
        pg
    };
    st.audio.set_peak_guard_config(next_pg).await?;
    let cfg = st.sync_shared_config();
    let snap = st.audio.get_snapshot().await?;
    let _ = app.emit("audio://sessions", &snap);
    let _ = app.emit("config://updated", &cfg);
    Ok((snap, cfg))
}

#[tauri::command]
async fn get_remote_status(state: State<'_, AppState>) -> Result<RemoteStatus, String> {
    let st = state.ready().await?;
    Ok(st.remote.get_status())
}

#[tauri::command]
async fn set_remote_config(
    app: AppHandle,
    state: State<'_, AppState>,
    remote: RemoteServerConfig,
) -> Result<(AppConfig, RemoteStatus), String> {
    let st = state.ready().await?;
    let effective = {
        let mut store = st.store.lock();
        store.set_remote_config(remote)?;
        store.config.remote.clone()
    };
    st.remote.reload_config(effective);
    tokio::time::sleep(std::time::Duration::from_millis(35)).await;
    let cfg = st.sync_shared_config();
    let status = st.remote.get_status();
    let _ = app.emit("config://updated", &cfg);
    Ok((cfg, status))
}

#[tauri::command]
async fn set_auto_restore_output(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_auto_restore_output(enabled)?;
    }
    st.audio.set_auto_restore_output(enabled).await?;
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn get_mirror_status(state: State<'_, AppState>) -> Result<AudioMirrorStatus, String> {
    let st = state.ready().await?;
    Ok(st.mirror.status())
}

#[tauri::command]
async fn set_mirror_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mirror: AudioMirrorConfig,
) -> Result<(AppConfig, AudioMirrorStatus), String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_mirror(mirror.clone())?;
    }
    st.mirror.reload(mirror);
    tokio::time::sleep(std::time::Duration::from_millis(55)).await;
    let cfg = st.sync_shared_config();
    let status = st.mirror.status();
    let _ = app.emit("config://updated", &cfg);
    Ok((cfg, status))
}

#[tauri::command]
async fn set_hold_duck(
    app: AppHandle,
    state: State<'_, AppState>,
    hold_duck: HoldDuckShortcut,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_hold_duck(hold_duck)?;
    }
    let cfg = st.sync_shared_config();
    st.hotkeys.reload();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn set_manual_duck_hold(state: State<'_, AppState>, hold: bool) -> Result<(), String> {
    let st = state.ready().await?;
    st.audio.set_manual_duck_hold(hold);
    Ok(())
}

#[tauri::command]
async fn get_sidetone_status(state: State<'_, AppState>) -> Result<SidetoneStatus, String> {
    let st = state.ready().await?;
    Ok(st.sidetone.status())
}

#[tauri::command]
async fn set_sidetone_config(
    app: AppHandle,
    state: State<'_, AppState>,
    sidetone: SidetoneConfig,
) -> Result<(AppConfig, SidetoneStatus), String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_sidetone(sidetone.clone())?;
    }
    st.sidetone.reload(sidetone);
    tokio::time::sleep(std::time::Duration::from_millis(45)).await;
    let cfg = st.sync_shared_config();
    let status = st.sidetone.status();
    let _ = app.emit("config://updated", &cfg);
    Ok((cfg, status))
}

#[tauri::command]
async fn get_eq_apo_status(
    app: AppHandle,
    state: State<'_, AppState>,
    resync: Option<bool>,
) -> Result<EqApoStatus, String> {
    let st = state.ready().await?;
    let change = if resync == Some(true) { EqChange::Sync } else { EqChange::Probe };
    eq_sync::run(&app, st, change).await
}

#[tauri::command]
async fn install_eq_apo() -> Result<eq_apo::EqApoActionResult, String> {
    tokio::task::spawn_blocking(eq_apo::install_equalizer_apo)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn open_eq_apo_configurator() -> Result<eq_apo::EqApoActionResult, String> {
    tokio::task::spawn_blocking(eq_apo::open_equalizer_apo_configurator)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_headphone_eq(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: String,
    action: eq_sync::HeadphoneAction,
) -> Result<(AppConfig, EqApoStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit(&app, st, EqChange::Headphones(device_id, action)).await
}

#[tauri::command]
async fn set_eq_apo_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(AppConfig, EqApoStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit(&app, st, EqChange::Master(enabled)).await
}

#[tauri::command]
async fn set_profile_eq_preset(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    preset: Option<String>,
) -> Result<(AppConfig, EqApoStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit(&app, st, EqChange::Preset(profile_id, preset)).await
}

#[tauri::command]
async fn set_profile_eq_bands(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    eq_bands: Vec<EqBandConfig>,
    eq_auto_preamp: bool,
) -> Result<(AppConfig, EqApoStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit(&app, st, EqChange::Bands(profile_id, eq_bands, eq_auto_preamp)).await
}

#[tauri::command]
async fn set_safe_new_app_ceiling(
    app: AppHandle,
    state: State<'_, AppState>,
    ceiling: Option<f32>,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_safe_new_app_ceiling(ceiling)?;
    }
    st.audio.set_safe_new_app_ceiling(ceiling).await?;
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn set_hud_config(
    app: AppHandle,
    state: State<'_, AppState>,
    hud: HudConfig,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let next_hud = {
        let mut store = st.store.lock();
        // The position belongs to the window (saved when it is dragged). A window's copy of the
        // config can be older than the last drag, and must not move the HUD back.
        let hud = HudConfig {
            x: store.config.hud.x,
            y: store.config.hud.y,
            ..hud
        };
        store.set_hud(hud)?;
        store.config.hud.clone()
    };
    apply_hud_window_state(&app, &next_hud);
    let cfg = st.sync_shared_config();
    if let Ok(snap) = st.audio.get_snapshot().await {
        rebuild_tray_menu(&app, &cfg, &snap.outputs);
    }
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn toggle_hud_window(app: AppHandle, state: State<'_, AppState>) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let next_hud = {
        let mut store = st.store.lock();
        let mut next = store.config.hud.clone();
        next.enabled = !next.enabled;
        store.set_hud(next)?;
        store.config.hud.clone()
    };
    apply_hud_window_state(&app, &next_hud);
    let cfg = st.sync_shared_config();
    if let Ok(snap) = st.audio.get_snapshot().await {
        rebuild_tray_menu(&app, &cfg, &snap.outputs);
    }
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn save_hud_position(app: AppHandle, state: State<'_, AppState>) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    if let Some(win) = app.get_webview_window("hud") {
        if let Ok(pos) = win.outer_position() {
            let mut store = st.store.lock();
            let mut next = store.config.hud.clone();
            next.x = Some(pos.x);
            next.y = Some(pos.y);
            store.set_hud(next)?;
        }
    }
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

/// Native "Save as" for text exports (scene `.flowmix`, config backup). `None` = user cancelled.
#[tauri::command]
async fn save_text_file(
    app: AppHandle,
    suggested_name: String,
    contents: String,
    kind: String,
) -> Result<Option<String>, String> {
    let kind = file_dialog::SaveKind::parse(&kind).ok_or_else(|| format!("Unknown file kind '{kind}'"))?;
    if contents.len() > 8 * 1024 * 1024 {
        return Err("File is too large".to_string());
    }
    let owner = app
        .get_webview_window("main")
        .and_then(|w| w.hwnd().ok())
        .map(|h| h.0 as isize);
    file_dialog::save_text_with_dialog(owner, suggested_name, contents, kind).await
}

#[tauri::command]
async fn export_single_profile(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<String, String> {
    let st = state.ready().await?;
    let store = st.store.lock();
    store.export_single_profile(&profile_id)
}

#[tauri::command]
async fn import_single_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    raw_json: String,
) -> Result<(AudioProfile, AppConfig), String> {
    let st = state.ready().await?;
    let created = {
        let mut store = st.store.lock();
        store.import_single_profile(&raw_json)?
    };
    let cfg = st.sync_shared_config();
    if let Ok(snap) = st.audio.get_snapshot().await {
        rebuild_tray_menu(&app, &cfg, &snap.outputs);
    }
    let _ = app.emit("config://updated", &cfg);
    Ok((created, cfg))
}

#[tauri::command]
async fn set_schedule_config(
    app: AppHandle,
    state: State<'_, AppState>,
    schedule: ScheduleConfig,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    {
        let mut store = st.store.lock();
        store.set_schedule(schedule)?;
    }
    let cfg = st.sync_shared_config();
    st.auto_scenes.wake();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn complete_onboarding(
    app: AppHandle,
    state: State<'_, AppState>,
    completed: bool,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_onboarding_completed(completed)?;
    }
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn set_input_mute(
    app: AppHandle,
    state: State<'_, AppState>,
    muted: bool,
) -> Result<AudioSnapshot, String> {
    let st = state.ready().await?;
    let snap = st.audio.set_input_mute(muted).await?;
    update_tray_mic_indicator(&app, snap.default_input_muted);
    Ok(snap)
}

#[tauri::command]
async fn set_hide_system_apps(
    state: State<'_, AppState>,
    hide: bool,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_hide_system_apps(hide)?;
    }
    push_display_prefs(st).await
}

#[tauri::command]
async fn hide_app(
    state: State<'_, AppState>,
    app_key: String,
    display_name: String,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    let key = crate::icon_extractor::canonicalize_saved_key(&app_key);
    {
        let mut store = st.store.lock();
        let mut list = store.config.hidden_apps.clone();
        if !list.iter().any(|h| h.app_key == key) {
            list.push(models::HiddenAppConfig {
                app_key: key,
                app_name: display_name,
            });
            store.set_hidden_apps(list)?;
        }
    }
    push_display_prefs(st).await
}

#[tauri::command]
async fn unhide_app(
    state: State<'_, AppState>,
    app_key: String,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    let key = crate::icon_extractor::canonicalize_saved_key(&app_key);
    {
        let mut store = st.store.lock();
        let mut list = store.config.hidden_apps.clone();
        list.retain(|h| h.app_key != key);
        store.set_hidden_apps(list)?;
    }
    push_display_prefs(st).await
}

#[tauri::command]
async fn toggle_lock_app(
    state: State<'_, AppState>,
    app_key: String,
    locked: bool,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    let key = crate::icon_extractor::canonicalize_saved_key(&app_key);
    {
        let mut store = st.store.lock();
        let mut list = store.config.locked_apps.clone();
        if locked {
            if !list.contains(&key) {
                list.push(key);
            }
        } else {
            list.retain(|k| k != &key);
        }
        store.set_locked_apps(list)?;
    }
    push_display_prefs(st).await
}

#[tauri::command]
async fn set_channel_order(
    state: State<'_, AppState>,
    order: Vec<String>,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    let clean: Vec<String> = order
        .into_iter()
        .map(|k| crate::icon_extractor::canonicalize_saved_key(&k))
        .collect();
    {
        let mut store = st.store.lock();
        store.set_channel_order(clean)?;
    }
    push_display_prefs(st).await
}

#[tauri::command]
async fn show_full_view(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let _ = state.ready().await?;
    hide_flyout_window(&app);
    show_main_window(&app);
    Ok(())
}

#[tauri::command]
async fn hide_flyout(app: AppHandle) -> Result<(), String> {
    hide_flyout_window(&app);
    Ok(())
}

#[tauri::command]
async fn set_ducking_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mut config: DuckingConfig,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    // Serialize with profile activation and tray edits. Persist opt-in
    // before ever starting the selected application measurement.
    let _serial = st.profile_switch.serial.lock().await;
    let previous = st.store.lock().config.ducking.clone();
    config.restrict_consent(&previous);
    st.store.lock().set_ducking(config.clone())?;
    if let Err(err) = st.audio.set_ducking_config(config).await {
        st.store.lock().set_ducking(previous).map_err(|rollback| format!("{err}; settings rollback failed: {rollback}"))?;
        return Err(err);
    }
    let cfg = st.sync_shared_config();
    if let Ok(snap) = st.audio.get_snapshot().await {
        rebuild_tray_menu(&app, &cfg, &snap.outputs);
    }
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn set_isolated_app_meter(
    app: AppHandle,
    state: State<'_, AppState>,
    expected_app_key: String,
    expected_config_generation: String,
    enabled: bool,
) -> Result<AppConfig,String> {
    let st = state.ready().await?;
    let _serial = st.profile_switch.serial.lock().await;
    let previous = st.store.lock().config.ducking.clone();
    if shutdown_started() || previous.trigger_app_key != expected_app_key
        || st.audio.app_meter_config_generation(&previous).as_deref() != Some(expected_config_generation.as_str())
        || !previous.has_app_source() || (enabled && !previous.enabled) {
        return Err("The selected app meter context changed; reselect and confirm again".into());
    }
    let mut next=previous.clone();
    next.isolated_app_meter=enabled;
    if !enabled {
        // Stop measurement before any fallible disk operation. Revocation
        // is not rolled back even if saving is impossible this session.
        let stopped = st.audio.set_ducking_config(next).await;
        let saved = st.store.lock().revoke_isolated_app_meter();
        let cfg = st.sync_shared_config();
        let _ = app.emit("config://updated",&cfg);
        if let Err(err) = stopped {
            return Err(format!("Could not confirm app measurement stopped: {err}. Close FlowMix to stop measurement.{}",
                if saved.is_err() { " The permission change could not be saved; retry before restarting." } else { " Permission was revoked in settings." }));
        }
        if let Err(err) = saved {
            return Err(format!("App measurement stopped for this session, but permission revocation could not be saved: {err}. Retry saving settings before restarting FlowMix; the old permission may still be on disk."));
        }
        return Ok(cfg);
    }
    // Granting, unlike revoking, is never allowed before durable persistence.
    st.store.lock().set_ducking(next.clone())?;
    if let Err(err) = st.audio.set_ducking_config(next).await {
        st.store.lock().set_ducking(previous).map_err(|rollback| format!("{err}; settings rollback failed: {rollback}"))?;
        return Err(err);
    }
    let cfg=st.sync_shared_config();
    let _=app.emit("config://updated",&cfg);
    Ok(cfg)
}

#[tauri::command]
async fn set_hotkeys(
    state: State<'_, AppState>,
    bindings: Vec<HotkeyBinding>,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_hotkeys(bindings)?;
    }
    st.sync_shared_config();
    st.hotkeys.reload();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    Ok(st.sync_shared_config())
}

#[tauri::command]
async fn set_toggle_devices(
    state: State<'_, AppState>,
    devices: ToggleDevicesConfig,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_toggle_devices(devices)?;
    }
    Ok(st.sync_shared_config())
}

#[tauri::command]
async fn apply_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    apply_profile_manually(&app, st, &profile_id).await
}

/// A profile chosen by the user (UI or tray): becomes active, pauses the auto-scene rule that was
/// in charge, and is applied to audio, Equalizer APO, tray and every webview.
async fn apply_profile_manually(
    app: &AppHandle,
    st: &InnerAppState,
    profile_id: &str,
) -> Result<(AudioSnapshot, AppConfig), String> {
    profile_switch::manual(app, st, profile_id).await
}

#[tauri::command]
async fn set_auto_scenes(
    app: AppHandle,
    state: State<'_, AppState>,
    auto_scenes: AutoSceneConfig,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    {
        let mut store = st.store.lock();
        store.set_auto_scenes(auto_scenes)?;
    }
    let cfg = st.sync_shared_config();
    st.auto_scenes.wake();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn get_game_mode_status(state: State<'_, AppState>) -> Result<models::GameModeStatus, String> {
    let st = state.ready().await?;
    if st.profile_switch.recovery_pending() {
        let mut status = st.auto_scenes.game_status();
        status.reason = "recovery_pending".into();
        return Ok(status);
    }
    Ok(st.auto_scenes.game_status())
}

#[tauri::command]
async fn get_profile_route_status(state: State<'_, AppState>) -> Result<Vec<audio_engine::ProfileRouteStatus>, String> {
    state.ready().await?.audio.get_profile_route_status().await
}

#[tauri::command]
async fn dismiss_game_candidate(
    app: AppHandle,
    state: State<'_, AppState>,
    process: models::GameProcessStatus,
) -> Result<models::GameModeStatus, String> {
    let st = state.ready().await?;
    auto_scenes::dismiss_game(&app, st, process).await
}

#[tauri::command]
async fn set_profile_app_route(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    app_key: String,
    output_device_id: Option<String>,
    remember: bool,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    {
        let mut store = st.store.lock();
        store.set_profile_app_route(&profile_id, &app_key, output_device_id, remember)?;
    }
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    if cfg.active_profile_id.as_deref() == Some(profile_id.as_str()) {
        let live_profile = if cfg.temporary_profile_recovery.is_some() {
            st.audio.get_snapshot().await.ok().and_then(|snap| snap.active_profile_id)
        } else { None };
        let game_active = st.auto_scenes.game_status().phase == "active";
        let Some(mode) = profile_switch::route_edit_mode(
            &cfg, game_active, st.profile_switch.recovery_pending(), live_profile.as_deref(),
        ) else {
            return Err("Route preference saved. Choose a profile explicitly before changing uncertain temporary routes.".into());
        };
        profile_switch::refresh_routes_locked(st, mode).await?;
    }
    Ok(cfg)
}

#[tauri::command]
async fn set_profile_fallback_output(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    output_device_id: Option<String>,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    {
        let mut store = st.store.lock();
        store.set_profile_fallback_output(&profile_id, output_device_id)?;
    }
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn list_running_processes() -> Result<Vec<RunningProcessInfo>, String> {
    Ok(list_user_processes())
}

#[tauri::command]
async fn set_compact_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    compact: bool,
    channel_count: usize,
) -> Result<(), String> {
    let st = state.ready().await?;
    let Some(win) = app.get_webview_window("main") else {
        return Ok(());
    };
    if compact {
        {
            let mut saved = st.normal_window_size.lock();
            if saved.is_none() {
                if let (Ok(phys), Ok(scale)) = (win.inner_size(), win.scale_factor()) {
                    let s = if scale > 0.0 { scale } else { 1.0 };
                    *saved = Some((
                        (phys.width as f64) / s,
                        (phys.height as f64) / s,
                    ));
                }
            }
        }
        let target_w = ((channel_count.max(1) as f64) * 128.0 + 52.0).clamp(460.0, 1420.0);
        let target_h = if target_w < 840.0 { 520.0 } else { 468.0 };
        let _ = win.set_size(LogicalSize::new(target_w, target_h));
    } else if let Some((w, h)) = st.normal_window_size.lock().take() {
        let _ = win.set_size(LogicalSize::new(w.max(900.0), h.max(600.0)));
    } else {
        let _ = win.set_size(LogicalSize::new(1240.0, 780.0));
    }
    Ok(())
}

#[tauri::command]
async fn create_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    let snap = st.audio.get_snapshot().await?;
    let profile = {
        let mut store = st.store.lock();
        store.create_profile_from_snapshot(name, &snap)?
    };
    st.auto_scenes.notify_manual_profile_switch();
    st.auto_scenes.emit_game_status(&app);
    st.audio
        .set_active_profile_id(Some(profile.id.clone()))
        .await;
    st.audio
        .set_active_profile_app_keys(
            profile
                .app_settings
                .iter()
                .map(|s| s.app_key.clone())
                .collect(),
        )
        .await;
    profile_switch::refresh_routes_locked(st, audio_engine::ProfileRouteMode::Permanent).await?;
    profile_switch::clear_recovery_locked(st)?;
    eq_sync::sync(&app).await;
    let cfg = st.sync_shared_config();
    rebuild_tray_menu(&app, &cfg, &snap.outputs);
    Ok(cfg)
}

#[tauri::command]
async fn save_active_profile(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    let snap = st.audio.get_snapshot().await?;
    {
        let mut store = st.store.lock();
        let active_id = store
            .config
            .active_profile_id
            .clone()
            .ok_or_else(|| "No active profile selected".to_string())?;
        store.update_profile_from_snapshot(&active_id, &snap)?;
    }
    let next_keys: Vec<String> = {
        let store = st.store.lock();
        store
            .config
            .active_profile_id
            .as_ref()
            .and_then(|aid| store.config.profiles.iter().find(|p| &p.id == aid))
            .map(|p| p.app_settings.iter().map(|s| s.app_key.clone()).collect())
            .unwrap_or_default()
    };
    st.audio.set_active_profile_app_keys(next_keys).await;
    let cfg = st.sync_shared_config();
    rebuild_tray_menu(&app, &cfg, &snap.outputs);
    Ok(cfg)
}

#[tauri::command]
async fn delete_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    let snap = st.audio.get_snapshot().await?;
    let selected_changed = {
        let mut store = st.store.lock();
        let before = store.config.active_profile_id.clone();
        store.delete_profile(&profile_id)?;
        before != store.config.active_profile_id
    };
    if selected_changed {
        st.auto_scenes.notify_manual_profile_switch();
        st.auto_scenes.emit_game_status(&app);
    }
    st.auto_scenes.wake();
    let (next_id, next_keys) = {
        let s = st.store.lock();
        let aid = s.config.active_profile_id.clone();
        let keys = aid
            .as_ref()
            .and_then(|id| s.config.profiles.iter().find(|p| &p.id == id))
            .map(|p| p.app_settings.iter().map(|a| a.app_key.clone()).collect())
            .unwrap_or_default();
        (aid, keys)
    };
    st.audio.set_active_profile_id(next_id).await;
    st.audio.set_active_profile_app_keys(next_keys).await;
    if selected_changed && !st.profile_switch.recovery_pending() {
        profile_switch::refresh_routes_locked(st, audio_engine::ProfileRouteMode::Permanent).await?;
        profile_switch::clear_recovery_locked(st)?;
    }
    eq_sync::sync(&app).await;
    let cfg = st.sync_shared_config();
    rebuild_tray_menu(&app, &cfg, &snap.outputs);
    Ok(cfg)
}

#[tauri::command]
async fn test_osd(
    app: AppHandle,
    state: State<'_, AppState>,
    title: String,
    subtitle: String,
    volume: f32,
) -> Result<(), String> {
    let st = state.ready().await?;
    let payload = OsdPayload {
        title,
        subtitle,
        volume: volume.clamp(0.0, 1.0),
        muted: false,
        show_bar: true,
        icon_base64: None,
        kind: "test".to_string(),
        timestamp_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    };
    show_osd_overlay(&app, &st.osd_seq, payload).await;
    Ok(())
}

#[tauri::command]
async fn get_autostart_status() -> Result<bool, String> {
    Ok(autostart::is_autostart_enabled())
}

#[tauri::command]
async fn set_autostart(enabled: bool) -> Result<bool, String> {
    autostart::set_autostart_enabled(enabled)
}

#[tauri::command]
async fn set_preferences(
    app: AppHandle,
    state: State<'_, AppState>,
    language: String,
    start_minimized: bool,
    device_aliases: HashMap<String, String>,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_preferences(language, start_minimized, device_aliases)?;
    }
    let cfg = st.sync_shared_config();
    if let Ok(snap) = st.audio.get_snapshot().await {
        rebuild_tray_menu(&app, &cfg, &snap.outputs);
    }
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn get_midi_devices() -> Result<Vec<MidiDeviceInfo>, String> {
    Ok(list_midi_input_devices())
}

#[tauri::command]
async fn set_midi_config(
    app: AppHandle,
    state: State<'_, AppState>,
    midi: MidiConfig,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_midi_config(midi)?;
    }
    let cfg = st.sync_shared_config();
    st.midi.reload_devices();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

#[tauri::command]
async fn set_midi_learn(state: State<'_, AppState>, active: bool) -> Result<(), String> {
    let st = state.ready().await?;
    st.midi.set_learn_mode(active);
    Ok(())
}

#[tauri::command]
async fn simulate_midi_message(
    state: State<'_, AppState>,
    kind: MidiKind,
    channel: u8,
    number: u8,
    value: u8,
) -> Result<(), String> {
    let st = state.ready().await?;
    st.midi.simulate_message(kind, channel, number, value);
    Ok(())
}

#[tauri::command]
async fn export_config_json(state: State<'_, AppState>) -> Result<String, String> {
    let st = state.ready().await?;
    let store = st.store.lock();
    store.export_json()
}

#[tauri::command]
async fn import_config_json(
    app: AppHandle,
    state: State<'_, AppState>,
    raw_json: String,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    let _guard = st.profile_switch.serial.lock().await;
    let next_cfg = {
        let mut store = st.store.lock();
        store.import_json(&raw_json)?;
        store.config.clone()
    };
    st.auto_scenes.notify_manual_profile_switch();
    st.auto_scenes.emit_game_status(&app);
    let hidden_keys: Vec<String> = next_cfg
        .hidden_apps
        .iter()
        .map(|h| h.app_key.clone())
        .collect();
    let _ = st.audio.set_ducking_config(next_cfg.ducking.clone()).await;
    let _ = st.audio.set_peak_guard_config(next_cfg.peak_guard.clone()).await;
    let _ = st.audio.set_auto_restore_output(next_cfg.auto_restore_output).await;
    let _ = st
        .audio
        .set_safe_new_app_ceiling(next_cfg.safe_new_app_ceiling)
        .await;
    let active_keys: Vec<String> = next_cfg
        .active_profile_id
        .as_ref()
        .and_then(|aid| next_cfg.profiles.iter().find(|p| &p.id == aid))
        .map(|p| p.app_settings.iter().map(|s| s.app_key.clone()).collect())
        .unwrap_or_default();
    st.audio.set_active_profile_id(next_cfg.active_profile_id.clone()).await;
    st.audio.set_active_profile_app_keys(active_keys).await;
    if !st.profile_switch.recovery_pending() {
        profile_switch::refresh_routes_locked(st, audio_engine::ProfileRouteMode::Permanent).await?;
        profile_switch::clear_recovery_locked(st)?;
    }
    eq_sync::run(&app, st, EqChange::ResetComparison).await?;
    st.remote.reload_config(next_cfg.remote.clone());
    st.mirror.reload(next_cfg.mirror.clone());
    st.sidetone.reload(next_cfg.sidetone.clone());
    apply_hud_window_state(&app, &next_cfg.hud);
    let snap = st
        .audio
        .set_display_prefs(
            next_cfg.hide_system_apps,
            hidden_keys,
            next_cfg.locked_apps.clone(),
            next_cfg.channel_order.clone(),
            next_cfg.dca_groups.clone(),
        )
        .await?;
    let cfg = st.sync_shared_config();
    st.hotkeys.reload();
    st.auto_scenes.wake();
    st.midi.reload_devices();
    rebuild_tray_menu(&app, &cfg, &snap.outputs);
    let _ = app.emit("audio://sessions", &snap);
    let _ = app.emit("config://updated", &cfg);
    Ok((snap, cfg))
}

pub fn probe_com_mta_cli() -> Result<ComHealthReport, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let handle = spawn_audio_engine(
        None,
        Vec::new(),
        models::DuckingConfig::default(),
        Some("gaming".to_string()),
        true,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        HashMap::new(),
        PeakGuardConfig::default(),
        true,
        None,
        Vec::new(),
    )?;
    let report = rt.block_on(handle.ping_com_mta());
    handle.shutdown_blocking();
    report
}

pub fn probe_audio_cli() -> Result<AudioProbeReport, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let handle = spawn_audio_engine(
        None,
        Vec::new(),
        models::DuckingConfig::default(),
        Some("gaming".to_string()),
        true,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        HashMap::new(),
        PeakGuardConfig::default(),
        true,
        None,
        Vec::new(),
    )?;
    let report = rt.block_on(handle.probe_audio());
    handle.shutdown_blocking();
    report
}

fn build_tray_menu(
    app: &AppHandle,
    cfg: &AppConfig,
    outputs: &[AudioDevice],
) -> tauri::Result<Menu<tauri::Wry>> {
    let ru = cfg.language == "ru";
    let mut profiles_sub = SubmenuBuilder::new(app, if ru { "Профили" } else { "Profiles" });
    for p in &cfg.profiles {
        let checked = cfg.active_profile_id.as_deref() == Some(p.id.as_str());
        let item = CheckMenuItemBuilder::with_id(format!("profile:{}", p.id), &p.name)
            .checked(checked)
            .build(app)?;
        profiles_sub = profiles_sub.item(&item);
    }

    let mut outputs_sub = SubmenuBuilder::new(app, if ru { "Устройство вывода" } else { "Output Device" });
    for dev in outputs {
        let label = cfg
            .device_aliases
            .get(&dev.id)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| crate::icon_extractor::clean_device_display_name(&dev.name));
        let item = CheckMenuItemBuilder::with_id(format!("output:{}", dev.id), &label)
            .checked(dev.is_default)
            .build(app)?;
        outputs_sub = outputs_sub.item(&item);
    }

    let show_item = MenuItemBuilder::with_id("show", if ru { "Показать FlowMix" } else { "Show FlowMix" }).build(app)?;
    let doctor_label = {
        let base = if ru { "Починить звук" } else { "Fix My Sound" };
        match audio_doctor::PROBLEM_COUNT.load(Ordering::Relaxed) {
            0 => base.to_string(),
            n => format!("{base} ({n})"),
        }
    };
    let doctor_item = MenuItemBuilder::with_id("doctor", doctor_label).build(app)?;
    let duck_item = CheckMenuItemBuilder::with_id(
        "ducking:toggle",
        if ru { "Auto-Ducking (Приглушение)" } else { "Auto-Ducking" },
    )
    .checked(cfg.ducking.enabled)
    .build(app)?;
    let unmute_item =
        MenuItemBuilder::with_id("unmute_all", if ru { "Снять весь мут" } else { "Unmute All Channels" })
            .build(app)?;
    let hud_item = CheckMenuItemBuilder::with_id("hud:toggle", "Mini-HUD")
        .checked(cfg.hud.enabled)
        .build(app)?;
    // Click-through HUD ignores the mouse, so this is the way back if Settings is not at hand.
    let hud_ct_item = CheckMenuItemBuilder::with_id(
        "hud:clickthrough",
        if ru { "Mini-HUD: сквозные клики" } else { "Mini-HUD: Click-Through" },
    )
    .checked(cfg.hud.click_through)
    .enabled(cfg.hud.enabled)
    .build(app)?;
    let quit_item =
        MenuItemBuilder::with_id("quit", if ru { "Выйти из FlowMix" } else { "Quit FlowMix" })
            .build(app)?;

    MenuBuilder::new(app)
        .item(&show_item)
        .item(&doctor_item)
        .separator()
        .item(&duck_item)
        .item(&unmute_item)
        .item(&hud_item)
        .item(&hud_ct_item)
        .separator()
        .item(&profiles_sub.build()?)
        .item(&outputs_sub.build()?)
        .separator()
        .item(&quit_item)
        .build()
}

/// One tray command, from the native menu or FlowMix's own tray menu window: show, doctor,
/// ducking:toggle, hud:toggle, hud:clickthrough, unmute_all, quit, profile:<id>, output:<id>.
fn handle_tray_menu_id(app: &AppHandle, id: &str) {
    let id = id.to_string();
    if id == "show" {
        show_main_window(app);
    } else if id == "doctor" {
        show_main_window(app);
        let _ = app.emit("doctor://open", ());
    } else if id == "ducking:toggle" {
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(state_holder) = app_handle.try_state::<AppState>() {
                if let Some(st) = state_holder.try_get() {
                    let _serial = st.profile_switch.serial.lock().await;
                    let previous = st.store.lock().config.ducking.clone();
                    let mut next = previous.clone();
                    next.enabled = !next.enabled;
                    if st.store.lock().set_ducking(next.clone()).is_err() { return; }
                    if st.audio.set_ducking_config(next).await.is_err() {
                        let _ = st.store.lock().set_ducking(previous);
                        return;
                    }
                    let cfg = st.sync_shared_config();
                    if let Ok(snap) = st.audio.get_snapshot().await {
                        rebuild_tray_menu(&app_handle, &cfg, &snap.outputs);
                        let _ = app_handle.emit("audio://sessions", &snap);
                    }
                    let _ = app_handle.emit("config://updated", &cfg);
                }
            }
        });
    } else if id == "hud:toggle" || id == "hud:clickthrough" {
        let toggle_ct = id == "hud:clickthrough";
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            update_hud_config(&app_handle, |hud| {
                if toggle_ct {
                    hud.click_through = !hud.click_through;
                } else {
                    hud.enabled = !hud.enabled;
                }
            })
            .await;
        });
    } else if id == "unmute_all" {
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(state_holder) = app_handle.try_state::<AppState>() {
                if let Some(st) = state_holder.try_get() {
                    if let Ok(snap) = st.audio.unmute_all_apps().await {
                        let _ = app_handle.emit("audio://sessions", &snap);
                    }
                }
            }
        });
    } else if id == "quit" {
        graceful_shutdown(app, "tray quit");
        app.exit(0);
    } else if let Some(profile_id) = id.strip_prefix("profile:") {
        let profile_id = profile_id.to_string();
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(st) =
                app_handle.try_state::<AppState>().and_then(|s| s.try_get())
            {
                if let Err(err) =
                    apply_profile_manually(&app_handle, &st, &profile_id).await
                {
                    tracing::warn!("tray profile switch failed: {err}");
                }
            }
        });
    } else if let Some(dev_id) = id.strip_prefix("output:") {
        let dev_id = dev_id.to_string();
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Some(state_holder) = app_handle.try_state::<AppState>() {
                if let Some(st) = state_holder.try_get() {
                    if let Ok(snap) = st
                        .audio
                        .set_default_device(dev_id, DeviceFlow::Render)
                        .await
                    {
                        let cfg = st.sync_shared_config();
                        rebuild_tray_menu(&app_handle, &cfg, &snap.outputs);
                        let _ = app_handle.emit("audio://sessions", &snap);
                    }
                }
            }
        });
    }
}

pub(crate) fn rebuild_tray_menu(app: &AppHandle, cfg: &AppConfig, outputs: &[AudioDevice]) {
    if let Ok(menu) = build_tray_menu(app, cfg, outputs) {
        *NATIVE_TRAY_MENU.lock() = Some(menu.clone());
        if TRAY_MENU_GATE.lock().fallback() {
            if let Some(tray) = app.tray_by_id("flowmix-tray") {
                let _ = tray.set_menu(Some(menu));
            }
        }
    }
    sync_tray_tooltip(app);
}

// --- FlowMix's own tray menu ------------------------------------------------------------------
//
// Right-click on the tray icon opens the "traymenu" window (styled like the rest of FlowMix)
// instead of the Windows menu. The window must answer `traymenu://open` with `tray_menu_ready`;
// if it does not (its WebView is gone, as after the 2.2.0 black-window bug, or still starting),
// fall back to the Windows menu for the rest of this process. A late mount or ACK must
// never detach the native menu while Windows is displaying it. Quit always remains reachable.

const TRAY_MENU_WIDTH: f64 = 232.0;
static NATIVE_TRAY_MENU: Mutex<Option<Menu<tauri::Wry>>> = parking_lot::const_mutex(None);
static TRAY_MENU_GATE: Mutex<tray_menu_gate::Gate> = parking_lot::const_mutex(tray_menu_gate::Gate::new());

#[derive(Clone, serde::Serialize)]
struct TrayMenuOpen {
    seq: u64,
    problems: usize,
}

fn open_tray_menu(app: &AppHandle, anchor: tauri::PhysicalPosition<f64>) {
    let app = app.clone();
    let ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(seq) = TRAY_MENU_GATE.lock().begin((anchor.x, anchor.y)) else {
            return; // Windows owns the menu for the rest of this process.
        };
        hide_flyout_window(&ui);
        let _ = ui.emit_to(
            "traymenu", "traymenu://open",
            TrayMenuOpen { seq, problems: audio_doctor::PROBLEM_COUNT.load(Ordering::Relaxed) },
        );
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
            let app = ui.clone();
            let _ = ui.run_on_main_thread(move || {
                if !TRAY_MENU_GATE.lock().expire(seq) { return; }
                tracing::warn!("tray menu window did not answer; using Windows menu until restart");
                hide_tray_menu_window(&app);
                let menu = NATIVE_TRAY_MENU.lock().clone();
                if let Some(menu) = menu {
                    if let Some(tray) = app.tray_by_id("flowmix-tray") {
                        let _ = tray.set_menu(Some(menu.clone()));
                    }
                    if let Some(win) = app.get_webview_window("main") {
                        let _ = win.popup_menu(&menu);
                    }
                }
            });
        });
    });
}

fn hide_tray_menu_window(app: &AppHandle) {
    TRAY_MENU_GATE.lock().hide_visible();
    if let Some(win) = app.get_webview_window("traymenu") {
        let _ = win.hide();
    }
}

/// Places the menu (`height` in logical px, as rendered) next to the tray click and shows it.
fn show_tray_menu_window(app: &AppHandle, anchor: Option<(f64, f64)>, height: f64) {
    let Some(win) = app.get_webview_window("traymenu") else {
        return;
    };
    let monitor = anchor
        .and_then(|(x, y)| app.monitor_from_point(x, y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor().max(0.5);
        let pos = monitor.position();
        let size = monitor.size();
        let mon_rect = (pos.x, pos.y, pos.x + size.width as i32, pos.y + size.height as i32);
        let wa = monitor.work_area();
        let work_rect = (
            wa.position.x,
            wa.position.y,
            wa.position.x + wa.size.width as i32,
            wa.position.y + wa.size.height as i32,
        );
        let max_h = (wa.size.height as f64 / scale - 16.0).max(120.0);
        let px = (
            (TRAY_MENU_WIDTH * scale).round() as i32,
            (height.clamp(60.0, max_h) * scale).round() as i32,
        );
        let anchor_px = anchor.map(|(x, y)| (x.round() as i32, y.round() as i32));
        let margin = (8.0 * scale).round() as i32;
        let (x, y) = flyout_origin(mon_rect, work_rect, anchor_px, px, margin);
        let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
        let _ = win.set_size(tauri::PhysicalSize::new(px.0 as u32, px.1 as u32));
    }
    let _ = win.show();
    let _ = win.set_focus();
}

/// The menu window rendered its content for seq. Resize only the current menu.
#[tauri::command]
fn tray_menu_ready(app: AppHandle, seq: u64, height: f64) {
    let ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        let anchor = TRAY_MENU_GATE.lock().acknowledge(seq);
        if let Some(anchor) = anchor {
            show_tray_menu_window(&ui, Some(anchor), height);
        }
    });
}

/// A click must belong to the currently visible menu, not a stale React response.
#[tauri::command]
fn tray_menu_action(app: AppHandle, seq: u64, id: String) {
    let ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        if !TRAY_MENU_GATE.lock().dismiss(seq) { return; }
        hide_tray_menu_window(&ui);
        if id != "close" { handle_tray_menu_id(&ui, &id); }
    });
}

/// Changes the Mini-HUD config from outside the UI (tray), applies it and keeps every view in sync.
async fn update_hud_config(app: &AppHandle, change: impl FnOnce(&mut HudConfig)) {
    let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) else {
        return;
    };
    let next_hud = {
        let mut store = st.store.lock();
        let mut next = store.config.hud.clone();
        change(&mut next);
        if let Err(err) = store.set_hud(next) {
            tracing::warn!("saving Mini-HUD config failed: {err}");
        }
        store.config.hud.clone()
    };
    apply_hud_window_state(app, &next_hud);
    let cfg = st.sync_shared_config();
    if let Ok(snap) = st.audio.get_snapshot().await {
        rebuild_tray_menu(app, &cfg, &snap.outputs);
    }
    let _ = app.emit("config://updated", &cfg);
}

/// Monitors were added/removed/rearranged: re-validate the Mini-HUD position.
pub(crate) fn on_display_change(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Let Windows finish rearranging the desktop first.
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) else {
            return;
        };
        let hud = st.store.lock().config.hud.clone();
        if hud.enabled {
            apply_hud_window_state(&app, &hud);
        }
    });
}

static HUD_MOVE_SEQ: AtomicU64 = AtomicU64::new(0);
/// Where apply_hud_window_state last put the HUD. A move to exactly there is ours, not the
/// user's: saving it would forget the real position (e.g. a monitor unplugged for a moment).
static HUD_PLACED_AT: Mutex<Option<(i32, i32)>> = parking_lot::const_mutex(None);

/// The HUD window moved (dragged by its grip, or placed by us): remember where, once it has
/// stopped for a moment. `startDragging` returns before the drag ends, so this is what keeps
/// the position from snapping back on the next config change.
fn on_hud_moved(app: &AppHandle, pos: tauri::PhysicalPosition<i32>) {
    let seq = HUD_MOVE_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        if HUD_MOVE_SEQ.load(Ordering::Acquire) != seq {
            return;
        }
        let visible = app
            .get_webview_window("hud")
            .and_then(|w| w.is_visible().ok())
            .unwrap_or(false);
        let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) else {
            return;
        };
        if !visible || shutdown_started() || *HUD_PLACED_AT.lock() == Some((pos.x, pos.y)) {
            return;
        }
        {
            let mut store = st.store.lock();
            if store.config.hud.x == Some(pos.x) && store.config.hud.y == Some(pos.y) {
                return;
            }
            let mut next = store.config.hud.clone();
            next.x = Some(pos.x);
            next.y = Some(pos.y);
            if let Err(err) = store.set_hud(next) {
                tracing::warn!("saving Mini-HUD position failed: {err}");
                return;
            }
        }
        let cfg = st.sync_shared_config();
        let _ = app.emit("config://updated", &cfg);
    });
}

/// HUD is shown and lets the mouse through: the Ctrl watcher is active.
static HUD_CLICK_THROUGH: AtomicBool = AtomicBool::new(false);

/// A click-through HUD ignores the mouse, so its own buttons (the lock toggle included) cannot
/// be clicked. Holding Ctrl with the cursor over it makes it clickable until Ctrl is released.
/// Polls two cheap Win32 calls every 100 ms, and only while click-through is on.
fn spawn_hud_ctrl_watcher(app: AppHandle) {
    std::thread::Builder::new()
        .name("hud-ctrl".into())
        .spawn(move || {
            use windows::Win32::Foundation::POINT;
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
            use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
            let mut unlocked = false;
            loop {
                if shutdown_started() {
                    return;
                }
                if !HUD_CLICK_THROUGH.load(Ordering::Acquire) {
                    unlocked = false;
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    continue;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
                let Some(win) = app.get_webview_window("hud") else {
                    continue;
                };
                let ctrl = unsafe { (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
                let over = || -> bool {
                    let mut pt = POINT::default();
                    if unsafe { GetCursorPos(&mut pt) }.is_err() {
                        return false;
                    }
                    match (win.outer_position(), win.outer_size()) {
                        (Ok(p), Ok(s)) => {
                            pt.x >= p.x
                                && pt.y >= p.y
                                && pt.x < p.x + s.width as i32
                                && pt.y < p.y + s.height as i32
                        }
                        _ => false,
                    }
                };
                // Stay unlocked while Ctrl is held, even if a drag moves the cursor off the HUD.
                let want = ctrl && (unlocked || over());
                if want != unlocked {
                    // The config may have changed in the meantime: re-check before unlocking.
                    if want && !HUD_CLICK_THROUGH.load(Ordering::Acquire) {
                        continue;
                    }
                    unlocked = want;
                    let _ = win.set_ignore_cursor_events(!want);
                    let _ = app.emit_to("hud", "hud://ctrl-unlock", want);
                }
            }
        })
        .ok();
}

pub(crate) fn apply_hud_window_state(app: &AppHandle, hud: &HudConfig) {
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        st.audio.set_hud_visible(hud.enabled);
    }
    HUD_CLICK_THROUGH.store(hud.enabled && hud.click_through, Ordering::Release);
    let Some(win) = app.get_webview_window("hud") else {
        return;
    };
    if !hud.enabled {
        let _ = win.set_ignore_cursor_events(false);
        let _ = win.hide();
        return;
    }

    let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
    let (hud_w, hud_h) = win
        .outer_size()
        .map(|s| (s.width as i32, s.height as i32))
        .unwrap_or_else(|_| ((360.0 * scale).round() as i32, (42.0 * scale).round() as i32));

    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        };
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(640);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(360);
        let primary_w = GetSystemMetrics(SM_CXSCREEN).max(640);

        let default_pos = (
            ((primary_w - hud_w) / 2).max(12),
            (14.0 * scale).round() as i32,
        );
        let (target_x, target_y) = match (hud.x, hud.y) {
            (Some(x), Some(y)) => {
                let min_x = vx - hud_w + 64;
                let max_x = vx + vw - 64;
                let min_y = vy;
                let max_y = vy + vh - hud_h.max(24);
                let pos = (x.clamp(min_x, max_x.max(min_x)), y.clamp(min_y, max_y.max(min_y)));
                // The virtual-screen rectangle has holes (L-shaped layouts, unplugged monitor):
                // the drag grip must sit on a real monitor or the HUD is unreachable.
                use windows::Win32::Foundation::POINT;
                use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
                let grip = POINT {
                    x: pos.0 + (10.0 * scale).round() as i32,
                    y: pos.1 + hud_h / 2,
                };
                if MonitorFromPoint(grip, MONITOR_DEFAULTTONULL).is_invalid() {
                    tracing::info!("Mini-HUD position {pos:?} is off-screen; moving to primary");
                    default_pos
                } else {
                    pos
                }
            }
            _ => default_pos,
        };
        *HUD_PLACED_AT.lock() = Some((target_x, target_y));
        let _ = win.set_position(tauri::PhysicalPosition::new(target_x, target_y));
    }

    let _ = win.set_ignore_cursor_events(hud.click_through);
    let _ = win.show();
    let _ = win.set_always_on_top(true);
}

pub(crate) fn show_main_window(app: &AppHandle) {
    hide_flyout_window(app);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        st.audio.set_main_window_visible(true);
    }
}

pub(crate) fn hide_flyout_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("flyout") {
        let _ = win.hide();
    }
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        st.audio.set_flyout_visible(false);
        st.flyout_last_hidden_ms
            .store(now_epoch_ms(), std::sync::atomic::Ordering::Release);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskbarEdge {
    Bottom,
    Top,
    Left,
    Right,
}

/// Physical-pixel rectangle as (left, top, right, bottom).
type PxRect = (i32, i32, i32, i32);

/// Which screen edge the taskbar sits on: the side where the work area is cut from the monitor.
/// With an auto-hiding taskbar (work area = monitor) the edge nearest to the tray click wins.
fn taskbar_edge(monitor: PxRect, work: PxRect, anchor: Option<(i32, i32)>) -> TaskbarEdge {
    let (ml, mt, mr, mb) = monitor;
    let (wl, wt, wr, wb) = work;
    if wb < mb {
        return TaskbarEdge::Bottom;
    }
    if wt > mt {
        return TaskbarEdge::Top;
    }
    if wl > ml {
        return TaskbarEdge::Left;
    }
    if wr < mr {
        return TaskbarEdge::Right;
    }
    let Some((ax, ay)) = anchor else {
        return TaskbarEdge::Bottom;
    };
    [
        (mb - ay, TaskbarEdge::Bottom),
        (ay - mt, TaskbarEdge::Top),
        (ax - ml, TaskbarEdge::Left),
        (mr - ax, TaskbarEdge::Right),
    ]
    .into_iter()
    .min_by_key(|(dist, _)| *dist)
    .map(|(_, edge)| edge)
    .unwrap_or(TaskbarEdge::Bottom)
}

/// Top-left corner for a `size` window popping out of the taskbar next to the tray icon,
/// kept fully inside the work area.
fn flyout_origin(
    monitor: PxRect,
    work: PxRect,
    anchor: Option<(i32, i32)>,
    size: (i32, i32),
    margin: i32,
) -> (i32, i32) {
    let (wl, wt, wr, wb) = work;
    let (w, h) = size;
    let (ax, ay) = anchor.unwrap_or((wr, wb));
    let (x, y) = match taskbar_edge(monitor, work, anchor) {
        TaskbarEdge::Bottom => (ax - w / 2, wb - h - margin),
        TaskbarEdge::Top => (ax - w / 2, wt + margin),
        TaskbarEdge::Left => (wl + margin, ay - h / 2),
        TaskbarEdge::Right => (wr - w - margin, ay - h / 2),
    };
    let max_x = (wr - w - margin).max(wl + margin);
    let max_y = (wb - h - margin).max(wt + margin);
    (x.clamp(wl + margin, max_x), y.clamp(wt + margin, max_y))
}

/// Shows the quick mixer next to the tray icon (`anchor` = click position, physical px) on the
/// monitor that holds the taskbar; without an anchor it opens above the primary taskbar.
pub(crate) fn show_flyout_window(app: &AppHandle, anchor: Option<tauri::PhysicalPosition<f64>>) {
    let Some(win) = app.get_webview_window("flyout") else {
        return;
    };
    let cur_scale = win.scale_factor().unwrap_or(1.0).max(0.5);
    let logical = win
        .outer_size()
        .map(|s| (s.width as f64 / cur_scale, s.height as f64 / cur_scale))
        .unwrap_or((376.0, 430.0));
    let monitor = anchor
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());

    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor().max(0.5);
        let pos = monitor.position();
        let size = monitor.size();
        let mon_rect = (
            pos.x,
            pos.y,
            pos.x + size.width as i32,
            pos.y + size.height as i32,
        );
        let wa = monitor.work_area();
        let work_rect = (
            wa.position.x,
            wa.position.y,
            wa.position.x + wa.size.width as i32,
            wa.position.y + wa.size.height as i32,
        );
        let anchor_px = anchor.map(|p| (p.x.round() as i32, p.y.round() as i32));
        let margin = (10.0 * scale).round() as i32;
        let place = |fly: (i32, i32)| {
            let (x, y) = flyout_origin(mon_rect, work_rect, anchor_px, fly, margin);
            let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
        };
        let expected = (
            (logical.0 * scale).round() as i32,
            (logical.1 * scale).round() as i32,
        );
        place(expected);
        // Moving to a monitor with another DPI resizes the window: place it again at its real size.
        if let Ok(actual) = win.outer_size() {
            let actual = (actual.width as i32, actual.height as i32);
            if actual != expected {
                place(actual);
            }
        }
    }

    let _ = win.show();
    let _ = win.set_always_on_top(true);
    let _ = win.set_focus();
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        st.audio.set_flyout_visible(true);
    }
}

fn build_flowmix_tray_icon(mic_muted: bool) -> tauri::image::Image<'static> {
    // Render at 64x64 and 2x2 SSAA downsample to 32x32 for crisp HiDPI edges.
    const SS: usize = 64;
    const W: usize = 32;
    let mut hi = vec![[0f32; 4]; SS * SS];

    let blend = |buf: &mut [[f32; 4]], x: usize, y: usize, color: [f32; 4]| {
        if x < SS && y < SS {
            let dst = &mut buf[y * SS + x];
            let a = color[3];
            let inv = 1.0 - a;
            dst[0] = color[0] * a + dst[0] * inv;
            dst[1] = color[1] * a + dst[1] * inv;
            dst[2] = color[2] * a + dst[2] * inv;
            dst[3] = (a + dst[3] * inv).min(1.0);
        }
    };

    // Rounded square studio badge (6px corner radius on 64x64 grid)
    let r = 8.0f32;
    let min_c = 2.0f32;
    let max_c = 61.0f32;
    for y in 0..SS {
        for x in 0..SS {
            let fx = x as f32;
            let fy = y as f32;
            let cx = fx.clamp(min_c + r, max_c - r);
            let cy = fy.clamp(min_c + r, max_c - r);
            let dx = (fx - cx).abs();
            let dy = (fy - cy).abs();
            let in_box = fx >= min_c && fx <= max_c && fy >= min_c && fy <= max_c;
            if !in_box {
                continue;
            }
            let corner_zone = (fx < min_c + r || fx > max_c - r) && (fy < min_c + r || fy > max_c - r);
            let dist = if corner_zone {
                (dx * dx + dy * dy).sqrt()
            } else {
                0.0
            };
            if corner_zone && dist > r {
                continue;
            }
            let is_border = (corner_zone && dist >= r - 2.2)
                || fx < min_c + 2.0
                || fx > max_c - 2.0
                || fy < min_c + 2.0
                || fy > max_c - 2.0;

            let col = if is_border {
                if mic_muted {
                    [239.0 / 255.0, 68.0 / 255.0, 68.0 / 255.0, 1.0]
                } else {
                    [56.0 / 255.0, 70.0 / 255.0, 88.0 / 255.0, 1.0]
                }
            } else {
                [11.0 / 255.0, 13.0 / 255.0, 16.0 / 255.0, 1.0]
            };
            hi[y * SS + x] = col;
        }
    }

    let bar_col = if mic_muted {
        [100.0 / 255.0, 116.0 / 255.0, 139.0 / 255.0, 1.0]
    } else {
        [56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0, 1.0]
    };
    let track_col = [38.0 / 255.0, 48.0 / 255.0, 62.0 / 255.0, 1.0];
    let cap_col = [241.0 / 255.0, 245.0 / 255.0, 249.0 / 255.0, 1.0];

    let track_xs = [16usize, 30, 44];
    let cap_ys = [20usize, 32, 24];
    for i in 0..3 {
        let tx = track_xs[i];
        let cy = cap_ys[i];
        for y in 12..52 {
            for dx in 0..4 {
                blend(&mut hi, tx + dx, y, track_col);
            }
        }
        for y in cy..52 {
            for dx in 0..4 {
                blend(&mut hi, tx + dx, y, bar_col);
            }
        }
        for y in (cy - 2)..(cy + 4) {
            for x in (tx - 2)..=(tx + 5) {
                blend(&mut hi, x, y, cap_col);
            }
        }
    }

    // Top-right circular status LED
    let led_col = if mic_muted {
        [239.0 / 255.0, 68.0 / 255.0, 68.0 / 255.0, 1.0]
    } else {
        [34.0 / 255.0, 197.0 / 255.0, 94.0 / 255.0, 1.0]
    };
    for y in 8..22 {
        for x in 42..56 {
            let ddx = (x as f32) - 49.0;
            let ddy = (y as f32) - 15.0;
            if ddx * ddx + ddy * ddy <= 24.0 {
                blend(&mut hi, x, y, led_col);
            }
        }
    }

    if mic_muted {
        let slash = [239.0 / 255.0, 68.0 / 255.0, 68.0 / 255.0, 1.0];
        for y in 10..54 {
            for x in 10..54 {
                if (x as isize - y as isize).abs() <= 2 {
                    blend(&mut hi, x, y, slash);
                }
            }
        }
    }

    let mut rgba = vec![0u8; W * W * 4];
    for ty in 0..W {
        for tx in 0..W {
            let mut sum = [0f32; 4];
            for sy in 0..2 {
                for sx in 0..2 {
                    let p = hi[(ty * 2 + sy) * SS + (tx * 2 + sx)];
                    sum[0] += p[0];
                    sum[1] += p[1];
                    sum[2] += p[2];
                    sum[3] += p[3];
                }
            }
            let out_idx = (ty * W + tx) * 4;
            rgba[out_idx] = ((sum[0] * 0.25).clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[out_idx + 1] = ((sum[1] * 0.25).clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[out_idx + 2] = ((sum[2] * 0.25).clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[out_idx + 3] = ((sum[3] * 0.25).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    tauri::image::Image::new_owned(rgba, W as u32, W as u32)
}

fn format_tray_tooltip(cfg: &AppConfig, master_pct: u32, mic_muted: bool) -> String {
    let scene_name = cfg
        .active_profile_id
        .as_ref()
        .and_then(|aid| cfg.profiles.iter().find(|p| &p.id == aid))
        .map(|p| p.name.as_str())
        .unwrap_or("Manual");
    let mic_label = if mic_muted { "MIC MUTED" } else { "MIC LIVE" };
    format!("FlowMix — {scene_name} · Master {master_pct}% · {mic_label}")
}

pub(crate) fn sync_tray_tooltip(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("flowmix-tray") else {
        return;
    };
    let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) else {
        return;
    };
    let cfg = st.shared_config.lock().clone();
    let master_pct = st.last_tray_master_pct.load(Ordering::Acquire);
    let mic_muted = st.last_tray_mic_muted.load(Ordering::Acquire);
    let tooltip = format_tray_tooltip(&cfg, master_pct, mic_muted);
    let _ = tray.set_tooltip(Some(tooltip));
}

pub(crate) fn update_tray_mic_indicator(app: &AppHandle, muted: bool) {
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        st.last_tray_mic_muted.store(muted, Ordering::Release);
        st.sidetone.set_mic_muted(muted);
    }
    if let Some(tray) = app.tray_by_id("flowmix-tray") {
        let _ = tray.set_icon(Some(build_flowmix_tray_icon(muted)));
    }
    sync_tray_tooltip(app);
}

struct SingleInstanceGuard(windows::Win32::Foundation::HANDLE);
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

/// `scene_waiting`: a `.flowmix` file was staged, so the running instance should offer its import.
fn acquire_single_instance_or_focus_existing(scene_waiting: bool) -> Option<SingleInstanceGuard> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, PostMessageW, HWND_MESSAGE};

    let handle = unsafe {
        CreateMutexW(None, false, w!("Local\\FlowMixSingleInstanceMutex"))
    };
    match handle {
        Ok(h) => {
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = windows::Win32::Foundation::CloseHandle(h);
                    if let Ok(hwnd) = FindWindowExW(
                        Some(HWND_MESSAGE),
                        None,
                        w!("FlowMixHotkeyWindow"),
                        PCWSTR::null(),
                    ) {
                        let _ = PostMessageW(
                            Some(hwnd),
                            hotkeys::WM_APP_SHOW_MAIN,
                            WPARAM(usize::from(scene_waiting)),
                            LPARAM(0),
                        );
                    }
                }
                return None;
            }
            Some(SingleInstanceGuard(h))
        }
        Err(_) => None,
    }
}

static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);

/// True once `graceful_shutdown` has run (the audio engine is stopped).
pub(crate) fn shutdown_started() -> bool {
    SHUTDOWN_STARTED.load(Ordering::Acquire)
}

/// Stops every subsystem and puts app volumes back (ducking / peak guard / solo), then flushes
/// the crash journal. Idempotent and callable from any non-async thread: tray Quit,
/// `RunEvent::Exit`, and Windows logoff / shutdown (`WM_ENDSESSION`).
pub(crate) fn graceful_shutdown(app: &AppHandle, reason: &str) {
    if SHUTDOWN_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    tracing::info!("graceful shutdown: {reason}");
    let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) else {
        return;
    };
    // Persist live pinned-app levels; skip if the engine is gone so the saved list survives.
    match tauri::async_runtime::block_on(st.audio.get_pinned_apps()) {
        Ok(pinned) => {
            if let Err(err) = st.store.lock().set_pinned_apps(pinned) {
                tracing::warn!("saving pinned apps on exit failed: {err}");
            }
        }
        Err(err) => tracing::warn!("pinned apps not saved on exit: {err}"),
    }
    st.auto_scenes.shutdown();
    // Only confirmed local ownership can restore a temporary scene/route.
    // If a concurrent profile command holds the lock, do not deadlock the UI.
    if let Err(e) = tauri::async_runtime::block_on(profile_switch::graceful_restore(app, &st)) {
        tracing::warn!("Shutdown profile/route restoration unconfirmed: {e}");
    }
    st.midi.shutdown();
    st.remote.shutdown();
    st.mirror.shutdown();
    st.sidetone.shutdown();
    // The APO config outlives the process. End a temporary A/B comparison before
    // stopping COM. Startup also replays the saved state after an abnormal exit.
    tauri::async_runtime::block_on(async {
        let comparing = st.eq.lock().await.before_for.is_some();
        if comparing {
            if let Err(e) = eq_sync::run(app, &st, EqChange::ResetComparison).await {
                tracing::warn!("Could not restore headphone EQ on exit: {e}");
            }
        }
    });
    st.audio.shutdown_blocking();
    st.hotkeys.shutdown();
    tracing::info!("graceful shutdown complete");
}

/// Panic hook entry point used by `main.rs`.
pub fn handle_panic(info: &std::panic::PanicHookInfo<'_>) {
    logging::handle_panic(info);
}

pub fn write_crash_log_and_alert(msg: &str) {
    tracing::error!("{msg}");
    let path = logging::append_crash_log(msg);
    logging::show_error_box(
        "FlowMix Startup Error",
        &format!("{msg}\n\nCrash log: {}", path.display()),
    );
}

#[tauri::command]
async fn open_logs_folder() -> Result<(), String> {
    let dir = logging::log_dir();
    let _ = std::fs::create_dir_all(&dir);
    tokio::task::spawn_blocking(move || {
        eq_apo::shell_execute("open", &dir.to_string_lossy(), None, None)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Only FlowMix's channel/repository and specific public attribution and import pages.
const HELP_LINK_PREFIXES: [&str; 2] = ["https://t.me/FlowM1x", "https://github.com/rextan181-prog/FlowMix"];

fn is_allowed_help_link(url: &str) -> bool {
    if matches!(url, "https://github.com/opra-project/OPRA" | "https://creativecommons.org/licenses/by-sa/4.0/" | "https://autoeq.app/") {
        return true;
    }
    !url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"')
        && HELP_LINK_PREFIXES
            .iter()
            .any(|p| url == *p || url.starts_with(&format!("{p}/")))
}

#[tauri::command]
async fn open_help_link(url: String) -> Result<(), String> {
    if !is_allowed_help_link(&url) {
        return Err("This link cannot be opened from FlowMix".to_string());
    }
    tokio::task::spawn_blocking(move || eq_apo::shell_execute("open", &url, None, None))
        .await
        .map_err(|e| e.to_string())?
}

/// Plain-text diagnostics report that beta testers can paste into a bug report.
#[tauri::command]
async fn get_diagnostics(state: State<'_, AppState>) -> Result<String, String> {
    use std::fmt::Write as _;
    let st = state.ready().await?;
    let cfg = st.shared_config.lock().clone();
    let snap = st.audio.get_snapshot().await;
    let active_out = snap.as_ref().ok().and_then(|s| s.default_output_id.clone());
    let eq = tokio::task::spawn_blocking(move || {
        eq_apo::probe_eq_apo_dir_for_device(&eq_apo::default_eq_apo_dir(), active_out.as_deref())
    })
    .await
    .ok();

    let mut out = String::new();
    let _ = writeln!(out, "FlowMix {} diagnostics", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "OS: {}", logging::windows_version_label());
    let _ = writeln!(out, "Logs: {}", logging::log_dir().display());
    match &snap {
        Ok(s) => {
            let _ = writeln!(out, "COM: {} · per-app routing: {}", s.com_apartment, s.per_app_routing_supported);
            let _ = writeln!(out, "Master: {:.0}% muted={} · mic muted={}", s.master_volume * 100.0, s.master_muted, s.default_input_muted);
            for (label, list) in [("Output", &s.outputs), ("Input", &s.inputs)] {
                for d in list.iter() {
                    let _ = writeln!(
                        out,
                        "{label}{} {} · {} Hz {}-bit{} {}ch · vol {:.0}%{}",
                        if d.is_default { " [default]" } else { "" },
                        d.name,
                        d.sample_rate_hz,
                        d.bits_per_sample,
                        if d.is_float { " float" } else { "" },
                        d.channels,
                        d.volume * 100.0,
                        if d.muted { " MUTED" } else { "" }
                    );
                }
            }
            let _ = writeln!(out, "Audio apps: {}", s.groups.len());
            for g in &s.groups {
                let _ = writeln!(
                    out,
                    "  {} ({}) · {:.0}%{}{}{} · sessions {}",
                    g.app_name,
                    g.app_key,
                    g.volume * 100.0,
                    if g.is_muted { " muted" } else { "" },
                    if g.is_ducked { " ducked" } else { "" },
                    if g.peak_guard_active { " guarded" } else { "" },
                    g.sessions.len()
                );
            }
        }
        Err(err) => {
            let _ = writeln!(out, "Audio engine error: {err}");
        }
    }
    let _ = writeln!(
        out,
        "Ducking: enabled={} mode={} trigger={} targets={} level={:.2}",
        cfg.ducking.enabled,
        cfg.ducking.duck_mode,
        cfg.ducking.trigger_app_key,
        cfg.ducking.target_app_keys.len(),
        cfg.ducking.duck_level
    );
    let _ = writeln!(
        out,
        "Peak Guard: enabled={} apps={} · Safe ceiling: {:?} · Auto-restore output: {}",
        cfg.peak_guard.enabled,
        cfg.peak_guard.app_keys.len(),
        cfg.safe_new_app_ceiling,
        cfg.auto_restore_output
    );
    let _ = writeln!(
        out,
        "HUD: enabled={} click_through={} · Remote: enabled={} · Sidetone: {} · Mirror: {}",
        cfg.hud.enabled, cfg.hud.click_through, cfg.remote.enabled, cfg.sidetone.enabled, cfg.mirror.enabled
    );
    if let Some(eq) = eq {
        let _ = writeln!(
            out,
            "EQ APO: enabled={} installed={} writable={} device_attached={:?} path={} error={:?}",
            cfg.eq_apo_enabled, eq.installed, eq.writable, eq.active_device_apo_enabled, eq.config_path, eq.error
        );
    }
    let _ = writeln!(
        out,
        "Windows communications ducking: {}",
        windows_audio_settings::communications_ducking().as_str()
    );
    Ok(out)
}

/// Text of a `.flowmix` file opened from Explorer, offered once for import.
#[tauri::command]
async fn take_incoming_scene() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(scene_share::take_incoming)
        .await
        .map_err(|e| e.to_string())
}

/// Windows' own "reduce other sounds during calls" setting: "mute", "reduce80", "reduce50" or "off".
#[tauri::command]
async fn get_windows_ducking() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| windows_audio_settings::communications_ducking().as_str())
        .await
        .map(str::to_string)
        .map_err(|e| e.to_string())
}

/// Turns Windows' communications ducking off ("Do nothing") so it stops fighting Auto-Ducking.
#[tauri::command]
async fn disable_windows_ducking() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(windows_audio_settings::disable_communications_ducking)
        .await
        .map_err(|e| e.to_string())?
        .map(|state| state.as_str().to_string())
}

/// Sent by the audio engine when Auto-Ducking starts a new conversation.
#[derive(Debug, serde::Deserialize)]
struct DuckHint {
    app_name: String,
    more: usize,
    db: f32,
    trigger_kind: String,
    trigger_name: String,
}

/// "Spotify −24 dB: voice in Discord" — answers "what just turned my music down?".
fn duck_hint_text(hint: &DuckHint, ru: bool) -> String {
    let apps = if hint.more > 0 {
        format!("{} +{}", hint.app_name, hint.more)
    } else {
        hint.app_name.clone()
    };
    let db = format!("−{:.0}", hint.db.abs());
    let reason = match (hint.trigger_kind.as_str(), ru) {
        ("mic", true) => "вы говорите".to_string(),
        ("mic", false) => "you're talking".to_string(),
        ("device", true) => format!("звук в {}", hint.trigger_name),
        ("device", false) => format!("sound on {}", hint.trigger_name),
        (_, true) => format!("говорят в {}", hint.trigger_name),
        (_, false) => format!("voice in {}", hint.trigger_name),
    };
    if ru {
        format!("{apps} {db} дБ: {reason}")
    } else {
        format!("{apps} {db} dB: {reason}")
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct DoctorReport {
    findings: Vec<audio_doctor::DoctorFinding>,
    problems: usize,
    ignored_apps: usize,
}

/// Runs every Audio Doctor check against fresh state; updates the tray label and tells the UI.
async fn refresh_doctor(app: &AppHandle, st: &InnerAppState) -> Result<DoctorReport, String> {
    let snap = st.audio.get_snapshot().await?;
    let communications_input = st.audio.communications_input().await?;
    let cfg = st.store.lock().config.clone();
    let eq_enabled = cfg.eq_apo_enabled;
    let active_out = snap.default_output_id.clone();
    let (win_ducking, eq_attached) = tokio::task::spawn_blocking(move || {
        let ducking = windows_audio_settings::communications_ducking().as_str();
        let attached = if eq_enabled {
            let dir = eq_apo::default_eq_apo_dir();
            eq_apo::probe_eq_apo_dir_for_device(&dir, active_out.as_deref()).active_device_apo_enabled
        } else {
            None
        };
        (ducking, attached)
    })
    .await
    .map_err(|e| e.to_string())?;

    let findings = audio_doctor::run_checks(&audio_doctor::DoctorInputs {
        snapshot: &snap,
        communications_input_id: communications_input.as_deref(),
        aliases: &cfg.device_aliases,
        ignored_apps: &cfg.doctor_ignored_apps,
        windows_ducking: win_ducking,
        flowmix_ducking_enabled: cfg.ducking.enabled,
        eq_enabled,
        eq_device_attached: eq_attached,
    });
    let problems = audio_doctor::problem_count(&findings);
    let previous = audio_doctor::PROBLEM_COUNT.swap(problems, Ordering::Relaxed);
    if previous != problems {
        rebuild_tray_menu(app, &cfg, &snap.outputs);
    }
    let report = DoctorReport {
        findings,
        problems,
        ignored_apps: cfg.doctor_ignored_apps.len(),
    };
    let _ = app.emit("doctor://findings", &report);
    Ok(report)
}

#[tauri::command]
async fn run_audio_doctor(app: AppHandle, state: State<'_, AppState>) -> Result<DoctorReport, String> {
    let st = state.ready().await?;
    refresh_doctor(&app, st).await
}

/// Applies one fix, but only if a fresh check still offers it: a stale card (the user already
/// fixed it in Windows, the device was unplugged) must not act on old ids.
#[tauri::command]
async fn apply_doctor_fix(
    app: AppHandle,
    state: State<'_, AppState>,
    fix: audio_doctor::DoctorFix,
) -> Result<DoctorReport, String> {
    use audio_doctor::DoctorFix;
    let st = state.ready().await?;
    let current = refresh_doctor(&app, st).await?;
    if !current.findings.iter().any(|f| f.fix.as_ref() == Some(&fix)) {
        return Ok(current);
    }
    tracing::info!("audio doctor fix: {fix:?}");
    match &fix {
        DoctorFix::DisableWindowsDucking => {
            tokio::task::spawn_blocking(windows_audio_settings::disable_communications_ducking)
                .await
                .map_err(|e| e.to_string())??;
        }
        DoctorFix::SetCommunicationsInput { expected_id, device_id } => {
            st.audio.set_communications_input(expected_id.clone(), device_id.clone()).await?;
        }
        DoctorFix::RestoreAppVolume { app_key } => {
            let snap = st.audio.get_snapshot().await?;
            if let Some(g) = snap.groups.iter().find(|g| &g.app_key == app_key) {
                if g.is_muted {
                    st.audio.set_app_mute(app_key.clone(), false).await?;
                }
                if g.volume <= 0.10 {
                    st.audio.set_app_volume(app_key.clone(), 1.0).await?;
                }
            }
        }
        DoctorFix::RaiseMaster => {
            let snap = st.audio.get_snapshot().await?;
            if snap.master_muted {
                st.audio.set_master_mute(false).await?;
            }
            if snap.master_volume < 0.30 {
                st.audio.set_master_volume(0.30).await?;
                st.last_tray_master_pct.store(30, Ordering::Release);
                sync_tray_tooltip(&app);
            }
        }
        DoctorFix::OpenEqApoConfigurator => {
            tokio::task::spawn_blocking(eq_apo::open_equalizer_apo_configurator)
                .await
                .map_err(|e| e.to_string())??;
        }
    }
    if let Ok(snap) = st.audio.get_snapshot().await {
        let _ = app.emit("audio://sessions", &snap);
    }
    refresh_doctor(&app, st).await
}

/// Manual "Check for updates": `None` means FlowMix is up to date.
#[tauri::command]
async fn check_for_update(app: AppHandle) -> Result<Option<updater::UpdateInfo>, String> {
    updater::check(&app).await
}

/// "Update now": downloads, verifies and runs the installer; FlowMix exits and the installer
/// starts the new version.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    updater::install(app).await
}

#[tauri::command]
async fn set_check_updates(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    st.store.lock().set_check_updates(enabled)?;
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

/// Background check, if the user keeps it on: 30 s after start, then once a day (FlowMix often
/// runs in the tray for weeks). A found update is announced once per version.
fn spawn_update_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        use std::time::Duration;
        tokio::time::sleep(Duration::from_secs(30)).await;
        let mut announced: Option<String> = None;
        loop {
            let enabled = match app.try_state::<AppState>().and_then(|s| s.try_get()) {
                Some(st) => st.store.lock().config.check_updates,
                None => false,
            };
            if enabled {
                match updater::check(&app).await {
                    Ok(Some(info)) if announced.as_deref() != Some(info.version.as_str()) => {
                        tracing::info!("update available: {}", info.version);
                        announced = Some(info.version.clone());
                        let _ = app.emit("update://available", &info);
                    }
                    Ok(_) => {}
                    Err(err) => tracing::info!("update check skipped: {err}"),
                }
            }
            tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        }
    });
}

/// "Don't remind me" for an app kept quiet on purpose; `None` clears the whole list.
#[tauri::command]
async fn set_doctor_app_ignored(
    app: AppHandle,
    state: State<'_, AppState>,
    app_key: Option<String>,
) -> Result<DoctorReport, String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        let mut list = store.config.doctor_ignored_apps.clone();
        match app_key {
            Some(key) if !list.contains(&key) => list.push(key),
            Some(_) => {}
            None => list.clear(),
        }
        store.set_doctor_ignored_apps(list)?;
    }
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    refresh_doctor(&app, st).await
}

/// Re-checks when devices change (plug, Bluetooth profile switch, new default) and every two
/// minutes for things Windows does not announce (its ducking setting, Equalizer APO).
fn spawn_doctor_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        use std::time::{Duration, Instant};
        tokio::time::sleep(Duration::from_secs(4)).await;
        let mut last_sig = 0u64;
        let mut last_run: Option<Instant> = None;
        loop {
            let sig = audio_engine::DEVICE_SIGNATURE.load(Ordering::Relaxed);
            let periodic = last_run.is_none_or(|t| t.elapsed() >= Duration::from_secs(120));
            if sig != last_sig || periodic {
                if sig != last_sig && last_run.is_some() {
                    // A Bluetooth switch arrives as several steps; check once it settled.
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                }
                last_sig = audio_engine::DEVICE_SIGNATURE.load(Ordering::Relaxed);
                last_run = Some(Instant::now());
                if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
                    if let Err(err) = refresh_doctor(&app, &st).await {
                        tracing::debug!("audio doctor check failed: {err}");
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    logging::init();
    let scene_waiting = scene_share::stage_from_args(std::env::args());
    let Some(_instance_guard) = acquire_single_instance_or_focus_existing(scene_waiting) else {
        tracing::info!("another FlowMix instance is running; asked it to show its window");
        return;
    };
    // We are the only FlowMix now, so any WebView2 still using our folder is a leftover of the
    // previous one (killed by the installer, or exiting after an update). Our windows must not
    // attach to it: they go black when it finally dies.
    webview_guard::clear_stale_webview();

    let result = tauri::Builder::default()
        .manage(AppState::new())
        .manage(updater::UpdateState::default())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("FlowMix"));
            let mut store = ProfileStore::load_or_default(app_data_dir);
            if store.config.temporary_profile_recovery.is_some() {
                let warning = if store.config.language == "ru" {
                    "Предыдущее автопереключение завершилось без подтверждённого восстановления. Автоматика приостановлена; проверьте маршруты Windows и явно выберите нужный профиль."
                } else {
                    "A previous automatic profile ended without confirmed restoration. Automation is paused; check Windows app routes and explicitly choose a profile."
                };
                store.notice = Some(match store.notice.take() {
                    Some(old) => format!("{old}\n{warning}"),
                    None => warning.to_owned(),
                });
            }
            if store.config.remote.enabled && store.config.remote.pin.trim().chars().count() < 4 {
                // Older configs could expose remote control without a PIN.
                let remote = store.config.remote.clone();
                if let Err(err) = store.set_remote_config(remote) {
                    tracing::warn!("could not persist generated remote PIN: {err}");
                }
            }
            let initial_cfg = store.config.clone();

            let hidden_keys: Vec<String> = initial_cfg
                .hidden_apps
                .iter()
                .map(|h| h.app_key.clone())
                .collect();

            let active_profile_keys: Vec<String> = initial_cfg
                .active_profile_id
                .as_ref()
                .and_then(|aid| initial_cfg.profiles.iter().find(|p| &p.id == aid))
                .map(|p| p.app_settings.iter().map(|s| s.app_key.clone()).collect())
                .unwrap_or_default();

            let audio = spawn_audio_engine(
                Some(app.handle().clone()),
                initial_cfg.pinned_apps.clone(),
                initial_cfg.ducking.clone(),
                initial_cfg.active_profile_id.clone(),
                initial_cfg.hide_system_apps,
                hidden_keys,
                initial_cfg.locked_apps.clone(),
                initial_cfg.channel_order.clone(),
                initial_cfg.dca_groups.clone(),
                initial_cfg.peak_guard.clone(),
                initial_cfg.auto_restore_output,
                initial_cfg.safe_new_app_ceiling,
                active_profile_keys,
            )
            .map_err(std::io::Error::other)?;

            let shared_config = Arc::new(Mutex::new(initial_cfg.clone()));
            let store_arc = Arc::new(Mutex::new(store));
            let osd_seq = Arc::new(AtomicU64::new(0));
            let flyout_last_hidden_ms = Arc::new(AtomicU64::new(0));

            let hotkeys = spawn_hotkey_manager(
                app.handle().clone(),
                audio.clone(),
                Arc::clone(&store_arc),
                Arc::clone(&shared_config),
            )
            .map_err(std::io::Error::other)?;

            let auto_scenes = spawn_auto_scene_watcher(
                app.handle().clone(),
                audio.clone(),
                Arc::clone(&store_arc),
                Arc::clone(&shared_config),
                Arc::clone(&osd_seq),
            )
            .map_err(std::io::Error::other)?;

            let midi = spawn_midi_engine(
                app.handle().clone(),
                audio.clone(),
                Arc::clone(&store_arc),
                Arc::clone(&shared_config),
                Arc::clone(&osd_seq),
            )
            .map_err(std::io::Error::other)?;

            let remote = spawn_remote_server(
                app.handle().clone(),
                audio.clone(),
                Arc::clone(&store_arc),
                initial_cfg.remote.clone(),
            )
            .map_err(std::io::Error::other)?;

            let mirror = spawn_audio_mirror(initial_cfg.mirror.clone())
                .map_err(std::io::Error::other)?;

            let sidetone = spawn_sidetone_engine(initial_cfg.sidetone.clone(), false)
                .map_err(std::io::Error::other)?;

            let inner_state = InnerAppState {
                audio: audio.clone(),
                hotkeys,
                auto_scenes,
                midi,
                remote,
                mirror,
                sidetone: sidetone.clone(),
                store: Arc::clone(&store_arc),
                eq: Default::default(),
                profile_switch: profile_switch::Coordinator::new(initial_cfg.temporary_profile_recovery.is_some()),
                shared_config: Arc::clone(&shared_config),
                osd_seq,
                flyout_last_hidden_ms: Arc::clone(&flyout_last_hidden_ms),
                normal_window_size: Mutex::new(None),
                last_tray_master_pct: AtomicU32::new(100),
                last_tray_mic_muted: AtomicBool::new(false),
            };
            let synced_cfg = inner_state.sync_shared_config();
            app.state::<AppState>().init(inner_state);
            // Restore only explicitly remembered per-app routes (not a default
            // device or arbitrary inferred mixer state) on a fresh startup.
            let route_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Some(st) = route_app.try_state::<AppState>().and_then(|s| s.try_get()) {
                    let _guard = st.profile_switch.serial.lock().await;
                    if st.profile_switch.recovery_pending() { return; }
                    if let Err(e) = profile_switch::refresh_routes_locked(&st, audio_engine::ProfileRouteMode::Permanent).await {
                        tracing::warn!("Initial profile routes could not be restored: {e}");
                    }
                }
            });

            if let Some(osd) = app.get_webview_window("osd") {
                let _ = osd.set_ignore_cursor_events(true);
            }

            {
                use tauri::Listener;
                let app_for_mic = app.handle().clone();
                app.handle().listen("audio://mic-mute", move |event| {
                    if let Ok(muted) = serde_json::from_str::<bool>(event.payload()) {
                        update_tray_mic_indicator(&app_for_mic, muted);
                    }
                });
                // Ear Guard explains itself: a short OSD when it pulls a loud app down.
                let app_for_guard = app.handle().clone();
                app.handle().listen("audio://ear-guard", move |event| {
                    #[derive(serde::Deserialize)]
                    struct Notice {
                        app_name: String,
                        gain: f32,
                    }
                    let Ok(notice) = serde_json::from_str::<Notice>(event.payload()) else {
                        return;
                    };
                    let app = app_for_guard.clone();
                    tauri::async_runtime::spawn(async move {
                        let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) else {
                            return;
                        };
                        let ru = st.shared_config.lock().language == "ru";
                        let db = 20.0 * notice.gain.clamp(0.0001, 1.0).log10();
                        let payload = OsdPayload {
                            title: notice.app_name,
                            subtitle: if ru {
                                format!("Защита ушей: громкий пик приглушён ({db:.0} дБ)")
                            } else {
                                format!("Ear Guard: loud peak tamed ({db:.0} dB)")
                            },
                            volume: notice.gain,
                            muted: false,
                            show_bar: false,
                            icon_base64: None,
                            kind: "guard".to_string(),
                            timestamp_ms: now_epoch_ms(),
                        };
                        show_osd_overlay(&app, &st.osd_seq, payload).await;
                    });
                });
            }

            {
                use tauri::Listener;
                let app_for_duck = app.handle().clone();
                app.handle().listen("audio://duck-hint", move |event| {
                    let Ok(hint) = serde_json::from_str::<DuckHint>(event.payload()) else {
                        return;
                    };
                    let app = app_for_duck.clone();
                    tauri::async_runtime::spawn(async move {
                        let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) else {
                            return;
                        };
                        let ru = st.shared_config.lock().language == "ru";
                        let payload = OsdPayload {
                            title: if ru { "Авто-приглушение" } else { "Auto-Ducking" }.to_string(),
                            subtitle: duck_hint_text(&hint, ru),
                            volume: 0.0,
                            muted: false,
                            show_bar: false,
                            icon_base64: None,
                            kind: "duck".to_string(),
                            timestamp_ms: now_epoch_ms(),
                        };
                        show_osd_overlay(&app, &st.osd_seq, payload).await;
                    });
                });
            }

            let initial_snap = tauri::async_runtime::block_on(audio.get_snapshot()).ok();
            eq_sync::output_changed(app.handle());
            let initial_outputs = initial_snap
                .as_ref()
                .map(|s| s.outputs.clone())
                .unwrap_or_default();
            let initial_mic_muted = initial_snap
                .as_ref()
                .map(|s| s.default_input_muted)
                .unwrap_or(false);
            let initial_master_pct = initial_snap
                .as_ref()
                .map(|s| (s.master_volume.clamp(0.0, 1.0) * 100.0).round() as u32)
                .unwrap_or(100);
            if let Some(st) = app.handle().try_state::<AppState>().and_then(|s| s.try_get()) {
                st.last_tray_master_pct
                    .store(initial_master_pct, Ordering::Release);
                st.last_tray_mic_muted
                    .store(initial_mic_muted, Ordering::Release);
                st.sidetone.set_mic_muted(initial_mic_muted);
            }
            let menu = build_tray_menu(app.handle(), &synced_cfg, &initial_outputs)?;

            let tray_tooltip = format_tray_tooltip(&synced_cfg, initial_master_pct, initial_mic_muted);

            // Not attached: right-click opens FlowMix's own menu window (see open_tray_menu).
            *NATIVE_TRAY_MENU.lock() = Some(menu);

            let tray_builder = TrayIconBuilder::with_id("flowmix-tray")
                .icon(build_flowmix_tray_icon(initial_mic_muted))
                .tooltip(tray_tooltip)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    let app = tray.app_handle();
                    match event {
                        TrayIconEvent::DoubleClick {
                            button: MouseButton::Left,
                            ..
                        } => {
                            // The first click already opened the quick mixer; a double click
                            // trades it for the full console (show_main_window hides the flyout,
                            // which also swallows the click-up that follows).
                            show_main_window(app);
                        }
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            position,
                            ..
                        } => {
                            let is_open = app
                                .get_webview_window("flyout")
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false);
                            let just_hidden = app
                                .try_state::<AppState>()
                                .and_then(|s| s.try_get())
                                .map(|st| {
                                    let prev = st
                                        .flyout_last_hidden_ms
                                        .load(std::sync::atomic::Ordering::Acquire);
                                    now_epoch_ms().saturating_sub(prev) < 350
                                })
                                .unwrap_or(false);
                            if is_open || just_hidden {
                                hide_flyout_window(app);
                                return;
                            }
                            // Open at once: no waiting to rule out a double click.
                            show_flyout_window(app, Some(position));
                        }
                        TrayIconEvent::Click {
                            button: MouseButton::Right,
                            button_state: MouseButtonState::Up,
                            position,
                            ..
                        } => {
                            open_tray_menu(app, position);
                        }
                        TrayIconEvent::Click {
                            button: MouseButton::Middle,
                            button_state: MouseButtonState::Up,
                            ..
                        } => {
                            let app_handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                if let Some(st) =
                                    app_handle.try_state::<AppState>().and_then(|s| s.try_get())
                                {
                                    if let Ok(payload) = st.audio.hotkey_toggle_mic_mute().await {
                                        update_tray_mic_indicator(&app_handle, payload.muted);
                                        if let Ok(snap) = st.audio.get_snapshot().await {
                                            let _ = app_handle.emit("audio://sessions", &snap);
                                        }
                                        show_osd_overlay(&app_handle, &st.osd_seq, payload).await;
                                    }
                                }
                            });
                        }
                        _ => {}
                    }
                })
                .on_menu_event(|app, event| handle_tray_menu_id(app, event.id().as_ref()));

            tray_builder.build(app)?;

            let _ = app.emit("config://updated", &synced_cfg);
            if let Some(ref snap) = initial_snap {
                let _ = app.emit("audio://sessions", snap);
            }

            apply_hud_window_state(app.handle(), &synced_cfg.hud);
            spawn_doctor_watcher(app.handle().clone());
            spawn_update_watcher(app.handle().clone());
            spawn_hud_ctrl_watcher(app.handle().clone());

            // Opening a .flowmix file always shows the window: the import asks for confirmation.
            let start_minimized = !scene_waiting
                && (initial_cfg.start_minimized || std::env::args().any(|a| a == "--minimized"));
            if start_minimized {
                if let Some(st) = app.handle().try_state::<AppState>().and_then(|s| s.try_get()) {
                    st.audio.set_main_window_visible(false);
                }
            } else {
                show_main_window(app.handle());
            }

            logging::mark_startup_complete();
            tracing::info!(
                "startup complete · outputs={} · minimized={}",
                initial_outputs.len(),
                start_minimized
            );
            Ok(())
        })
        .on_window_event(|window, event| match (window.label(), event) {
            ("main", WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                let _ = window.hide();
                if let Some(st) = window
                    .app_handle()
                    .try_state::<AppState>()
                    .and_then(|s| s.try_get())
                {
                    st.audio.set_main_window_visible(false);
                }
            }
            ("flyout", WindowEvent::Focused(false)) => {
                hide_flyout_window(window.app_handle());
            }
            ("traymenu", WindowEvent::Focused(false)) => {
                hide_tray_menu_window(window.app_handle());
            }
            ("traymenu", WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                hide_tray_menu_window(window.app_handle());
            }
            ("flyout", WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                hide_flyout_window(window.app_handle());
            }
            ("hud", WindowEvent::Moved(pos)) => {
                on_hud_moved(window.app_handle(), *pos);
            }
            ("hud", WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                let app_handle = window.app_handle();
                if let Some(st) = app_handle.try_state::<AppState>().and_then(|s| s.try_get()) {
                    let mut store = st.store.lock();
                    let mut next = store.config.hud.clone();
                    next.enabled = false;
                    let _ = store.set_hud(next);
                    drop(store);
                    let cfg = st.sync_shared_config();
                    apply_hud_window_state(app_handle, &cfg.hud);
                    let _ = app_handle.emit("config://updated", &cfg);
                } else {
                    let _ = window.hide();
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            ping_com_mta,
            get_audio_snapshot,
            get_app_config,
            take_config_notice,
            get_windows_ducking,
            take_incoming_scene,
            disable_windows_ducking,
            open_logs_folder,
            open_help_link,
            check_for_update,
            install_update,
            set_check_updates,
            get_diagnostics,
            set_default_device,
            set_app_output_device,
            set_master_volume,
            set_master_mute,
            set_input_mute,
            set_app_volume,
            set_session_volume,
            set_app_mute,
            set_session_mute,
            set_app_solo,
            set_app_balance,
            toggle_output_pair_now,
            set_sleep_fade,
            set_device_volume,
            set_device_mute,
            unmute_all_apps,
            toggle_pin_app,
            set_hide_system_apps,
            hide_app,
            unhide_app,
            toggle_lock_app,
            set_channel_order,
            set_app_dca_group,
            set_peak_guard_config,
            toggle_peak_guard_app,
            get_remote_status,
            set_remote_config,
            set_auto_restore_output,
            get_mirror_status,
            set_mirror_config,
            get_sidetone_status,
            set_sidetone_config,
            get_eq_apo_status,
            autoeq::autoeq_search,
            autoeq::autoeq_suggest,
            autoeq::online::autoeq_online_sources,
            autoeq::online::autoeq_fetch_preset,
            autoeq::import_parametric_eq_file,
            set_headphone_eq,
            install_eq_apo,
            open_eq_apo_configurator,
            run_audio_doctor,
            apply_doctor_fix,
            set_doctor_app_ignored,
            set_eq_apo_enabled,
            set_profile_eq_preset,
            set_profile_eq_bands,
            set_safe_new_app_ceiling,
            set_hud_config,
            toggle_hud_window,
            save_hud_position,
            set_hold_duck,
            set_manual_duck_hold,
            set_schedule_config,
            complete_onboarding,
            set_ducking_config,
            set_isolated_app_meter,
            set_hotkeys,
            set_toggle_devices,
            apply_profile,
            create_profile,
            save_active_profile,
            delete_profile,
            export_single_profile,
            save_text_file,
            import_single_profile,
            set_auto_scenes,
            get_game_mode_status,
            get_profile_route_status,
            dismiss_game_candidate,
            set_profile_app_route,
            set_profile_fallback_output,
            list_running_processes,
            set_compact_mode,
            show_full_view,
            hide_flyout,
            tray_menu_ready,
            tray_menu_action,
            test_osd,
            get_autostart_status,
            set_autostart,
            set_preferences,
            get_midi_devices,
            set_midi_config,
            set_midi_learn,
            simulate_midi_message,
            export_config_json,
            import_config_json,
        ])
        .build(tauri::generate_context!());

    match result {
        Ok(app) => app.run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event {
                graceful_shutdown(app_handle, "app exit");
            }
        }),
        Err(err) => write_crash_log_and_alert(&format!("FlowMix failed to start: {err}")),
    }
}

#[cfg(test)]
mod help_link_tests {
    use super::is_allowed_help_link;

    #[test]
    fn only_flowmix_pages_open() {
        assert!(is_allowed_help_link("https://t.me/FlowM1x"));
        assert!(is_allowed_help_link("https://github.com/rextan181-prog/FlowMix/issues"));
        assert!(is_allowed_help_link("https://github.com/rextan181-prog/FlowMix/blob/main/docs/guide.ru.md"));
        assert!(!is_allowed_help_link("https://github.com/rextan181-prog/FlowMixEvil"));
        assert!(!is_allowed_help_link("https://t.me/FlowM1xx"));
        assert!(!is_allowed_help_link("https://example.com/https://t.me/FlowM1x"));
        assert!(!is_allowed_help_link("C:\\Windows\\System32\\calc.exe"));
        assert!(!is_allowed_help_link("https://t.me/FlowM1x/ \"--x\""));
    }
}

#[cfg(test)]
mod duck_hint_tests {
    use super::{duck_hint_text, DuckHint};

    fn hint(kind: &str, name: &str, more: usize) -> DuckHint {
        DuckHint {
            app_name: "Spotify".into(),
            more,
            db: -24.2,
            trigger_kind: kind.into(),
            trigger_name: name.into(),
        }
    }

    #[test]
    fn reads_like_a_sentence() {
        assert_eq!(duck_hint_text(&hint("app", "Discord", 0), true), "Spotify −24 дБ: говорят в Discord");
        assert_eq!(duck_hint_text(&hint("mic", "", 2), false), "Spotify +2 −24 dB: you're talking");
        assert_eq!(duck_hint_text(&hint("device", "Speakers", 0), false), "Spotify −24 dB: sound on Speakers");
    }
}

#[cfg(test)]
mod flyout_placement_tests {
    use super::{flyout_origin, taskbar_edge, TaskbarEdge};

    const MON: (i32, i32, i32, i32) = (0, 0, 1920, 1080);
    const FLY: (i32, i32) = (470, 538);

    #[test]
    fn bottom_taskbar_opens_above_the_tray_inside_the_work_area() {
        let work = (0, 0, 1920, 1032);
        assert_eq!(taskbar_edge(MON, work, Some((1800, 1060))), TaskbarEdge::Bottom);
        assert_eq!(flyout_origin(MON, work, Some((1800, 1060)), FLY, 12), (1438, 482));
        // Icon in the middle of the taskbar: centred on it.
        assert_eq!(flyout_origin(MON, work, Some((900, 1060)), FLY, 12), (665, 482));
    }

    #[test]
    fn top_and_side_taskbars_open_from_their_edge() {
        let top = (0, 48, 1920, 1080);
        assert_eq!(flyout_origin(MON, top, Some((1800, 20)), FLY, 12), (1438, 60));
        let left = (48, 0, 1920, 1080);
        assert_eq!(flyout_origin(MON, left, Some((20, 1000)), FLY, 12), (60, 530));
        let right = (0, 0, 1872, 1080);
        assert_eq!(flyout_origin(MON, right, Some((1900, 100)), FLY, 12), (1390, 12));
    }

    #[test]
    fn auto_hidden_taskbar_uses_the_edge_nearest_to_the_click() {
        assert_eq!(taskbar_edge(MON, MON, Some((1700, 1075))), TaskbarEdge::Bottom);
        assert_eq!(taskbar_edge(MON, MON, Some((5, 500))), TaskbarEdge::Left);
        assert_eq!(taskbar_edge(MON, MON, None), TaskbarEdge::Bottom);
    }

    #[test]
    fn secondary_monitor_left_of_primary_keeps_negative_coordinates() {
        let mon = (-1920, 0, 0, 1080);
        let work = (-1920, 0, 0, 1040);
        assert_eq!(flyout_origin(mon, work, Some((-100, 1060)), FLY, 12), (-482, 490));
    }
}
