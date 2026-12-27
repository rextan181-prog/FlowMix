#[cfg(feature="local-control-v1")]
mod local_control;
mod audio_doctor;
mod audio_extra_settings;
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
mod output_eq;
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
mod webview_health;
mod window_lifecycle;
mod hud_ctrl_poll;
mod volume_journal;
#[cfg(feature = "recovery-v2-native")]
mod recovery_observer;
#[cfg(feature = "recovery-v2-native")]
mod recovery_native_identity;
#[cfg(feature = "recovery-v2-native")]
mod recovery_registry;
#[cfg(feature = "recovery-v2-native")]
mod recovery_runtime;
mod windows_audio_settings;

use audio_engine::{spawn_audio_engine, AudioHandle, AudioProbeReport, ComHealthReport};
use audio_mirror::{spawn_audio_mirror, AudioMirrorHandle};
use auto_scenes::{list_user_processes, spawn_auto_scene_watcher, AutoSceneHandle};
use eq_sync::Change as EqChange;
use hotkeys::{show_osd_overlay, spawn_hotkey_manager, HotkeyHandle};
use midi_engine::{list_midi_input_devices, spawn_midi_engine, MidiHandle};
use models::{
    AppConfig, AudioDevice, AudioMirrorStatus, AudioProfile, AudioSnapshot,
    AutoSceneConfig, DeviceFlow, DuckingConfig, EqApoStatus, EqBandConfig, HoldDuckShortcut,
    HotkeyBinding, HudConfig, MidiConfig, MidiDeviceInfo, MidiKind, OsdPayload, PeakGuardConfig,
    RemoteServerConfig, RemoteStatus, RunningProcessInfo, ScheduleConfig,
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
    config_publication_seq: AtomicU64,
    osd_seq: Arc<AtomicU64>,
    flyout_last_hidden_ms: Arc<AtomicU64>,
    normal_window_size: Mutex<Option<(f64, f64)>>,
    last_tray_master_pct: AtomicU32,
    last_tray_mic_muted: AtomicBool,
}

/// Serialize publication with store mutation: a publisher cannot take an old
/// snapshot, drop the store lock, and overwrite a concurrently published
/// newer configuration. Lock order is store -> snapshot read-only auxiliaries
/// -> shared_config. No asynchronous work is done while these guards are held.
fn publish_config_snapshot<S, T: Clone>(
    store: &Mutex<S>,
    shared_config: &Mutex<T>,
    snapshot: impl FnOnce(&S) -> T,
) -> T {
    let source = store.lock();
    let value = snapshot(&source);
    *shared_config.lock() = value.clone();
    drop(source);
    value
}

impl InnerAppState {
    fn sync_shared_config(&self) -> AppConfig {
        publish_config_snapshot(&self.store, &self.shared_config, |store| {
            let mut cfg = store.config.clone();
            cfg.app_meter_config_generation = self.audio.app_meter_config_generation(&cfg.ducking);
            // Assigned while holding the same store lock as the snapshot. An
            // event emitted after an await can never masquerade as newer.
            let revision = self.config_publication_seq.fetch_add(1, Ordering::Relaxed) + 1;
            cfg.runtime_config_revision = Some(revision.to_string());
            cfg.mirror_config_generation = Some(self.mirror.generation().to_string());
            cfg.sidetone_config_generation = Some(self.sidetone.generation().to_string());
            // The registration status mutex is released before shared_config is locked.
            let errors = self.hotkeys.get_registration_errors(&cfg.hotkeys);
            for hk in &mut cfg.hotkeys {
                hk.registration_error = errors.get(&hk.id).cloned().flatten();
            }
            cfg
        })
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

/// Read actual hotkey registration status without publishing any shared
/// configuration. Status polling must not mutate the worker's input.
#[tauri::command]
async fn get_hotkey_registration(state: State<'_, AppState>) -> Result<Vec<HotkeyBinding>, String> {
    let st = state.ready().await?;
    let store = st.store.lock();
    let mut bindings = store.config.hotkeys.clone();
    let errors = st.hotkeys.get_registration_errors(&bindings);
    for binding in &mut bindings {
        binding.registration_error = errors.get(&binding.id).cloned().flatten();
    }
    Ok(bindings)
}

/// Cached, read-only recovery status. Default build has no v2 activation.
#[tauri::command]
async fn get_recovery_review(state: State<'_,AppState>)->Result<Option<serde_json::Value>,String>{
    #[cfg(feature="recovery-v2-native")]
    {
        let st=state.ready().await?;
        Ok(Some(st.audio.recovery_review()))
    }
    #[cfg(not(feature="recovery-v2-native"))]
    {
        let _=state;
        Ok(None)
    }
}

/// Explicit user read-only sample; unlike cached status, this checks current
/// exact native scopes on the MTA and never changes Windows audio.
#[tauri::command]
async fn refresh_recovery_review(state:State<'_,AppState>)->Result<serde_json::Value,String>{
    #[cfg(feature="recovery-v2-native")]
    {let st=state.ready().await?;st.audio.refresh_recovery_review().await}
    #[cfg(not(feature="recovery-v2-native"))]
    {let _=state;Err("recovery v2 is not enabled".into())}
}
/// User selects an exact verified unresolved v2 row, not a native value.
#[tauri::command]
async fn prepare_recovery_review(window:tauri::WebviewWindow,state:State<'_,AppState>,row_id:String,candidate_id:Option<String>,expected_revision:String)->Result<serde_json::Value,String>{
    #[cfg(feature="recovery-v2-native")]
    {
        if window.label()!="main"||!window.is_visible().unwrap_or(false)||!window.is_focused().unwrap_or(false){return Err("explicit review requires focused visible main window".into());}
        let st=state.ready().await?;
        st.audio.prepare_recovery_review(row_id,candidate_id,expected_revision).await
    }
    #[cfg(not(feature="recovery-v2-native"))]
    {let _=(window,state,row_id,candidate_id,expected_revision);Err("recovery v2 is not enabled".into())}
}
/// Only an opaque backend ticket can authorize exactly one explicit setter.
#[tauri::command]
async fn confirm_recovery_review(window:tauri::WebviewWindow,state:State<'_,AppState>,ticket_id:String)->Result<serde_json::Value,String>{
    #[cfg(feature="recovery-v2-native")]
    {
        if window.label()!="main"||!window.is_visible().unwrap_or(false)||!window.is_focused().unwrap_or(false){return Err("explicit confirmation requires focused visible main window".into());}
        let st=state.ready().await?;
        st.audio.confirm_recovery_review(ticket_id).await
    }
    #[cfg(not(feature="recovery-v2-native"))]
    {let _=(window,state,ticket_id);Err("recovery v2 is not enabled".into())}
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
    let cfg = st.sync_shared_config();
    let hide_system = cfg.hide_system_apps;
    let hidden_keys: Vec<String> = cfg.hidden_apps.iter().map(|h| h.app_key.clone()).collect();
    let locked_keys = cfg.locked_apps.clone();
    let order = cfg.channel_order.clone();
    let dca_groups = cfg.dca_groups.clone();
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
async fn patch_mirror_config(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: audio_extra_settings::MirrorPatch,
    expected_generation:String,
    expected_profile_id:Option<String>,
) -> Result<(AppConfig, AudioMirrorStatus), String> {
    let st=state.ready().await?;
    let _guard=st.profile_switch.serial.lock().await;
    if shutdown_started() {return Err("FlowMix is closing".into());}
    let snapshot=if patch.needs_snapshot() {Some(st.audio.get_snapshot().await?)}else{None};
    {
        let mut store=st.store.lock();
        audio_extra_settings::check_context(&expected_generation,st.mirror.generation(),expected_profile_id.as_deref(),
            store.config.active_profile_id.as_deref(),st.mirror.desired_matches(&store.config.mirror))?;
        let next=patch.merge(&store.config.mirror,snapshot.as_ref())?;
        if next!=store.config.mirror {
            store.set_mirror(next.clone())?;
            // Store and one-slot desired mailbox are updated in the same serialized order.
            st.mirror.reload(next);
        }
    }
    let cfg=st.sync_shared_config();
    let status=st.mirror.status(); // pending is not proof of audible activation
    let _=app.emit("config://updated",&cfg);
    Ok((cfg,status))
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
async fn set_manual_duck_hold(window: tauri::WebviewWindow, state: State<'_, AppState>, hold: bool) -> Result<(), String> {
    let st = state.ready().await?;
    let source = match window.label() {
        "main" => ducking_engine::UiDuckHoldSource::Main,
        "hud" => ducking_engine::UiDuckHoldSource::Hud,
        _ => return Err("Manual ducking is available in the main mixer and HUD only".into()),
    };
    // A hidden window cannot sustain a UI hold if its renderer continues to tick.
    let visible_hold = hold && window.is_visible().unwrap_or(false);
    st.audio.set_ui_manual_duck_hold(source,visible_hold)
}

#[tauri::command]
async fn get_sidetone_status(state: State<'_, AppState>) -> Result<SidetoneStatus, String> {
    let st = state.ready().await?;
    Ok(st.sidetone.status())
}

#[tauri::command]
async fn patch_sidetone_config(
    app: AppHandle,
    state: State<'_, AppState>,
    patch: audio_extra_settings::SidetonePatch,
    expected_generation:String,
    expected_profile_id:Option<String>,
) -> Result<(AppConfig, SidetoneStatus), String> {
    let st=state.ready().await?;
    let _guard=st.profile_switch.serial.lock().await;
    if shutdown_started() {return Err("FlowMix is closing".into());}
    let snapshot=if patch.needs_snapshot() {Some(st.audio.get_snapshot().await?)}else{None};
    {
        let mut store=st.store.lock();
        audio_extra_settings::check_context(&expected_generation,st.sidetone.generation(),expected_profile_id.as_deref(),
            store.config.active_profile_id.as_deref(),st.sidetone.desired_matches(&store.config.sidetone))?;
        let next=patch.merge(&store.config.sidetone,snapshot.as_ref())?;
        if next!=store.config.sidetone {
            store.set_sidetone(next.clone())?;
            // Store and one-slot desired mailbox are updated in the same serialized order.
            st.sidetone.reload(next);
        }
    }
    let cfg=st.sync_shared_config();
    let status=st.sidetone.status(); // pending is not proof of audible activation
    let _=app.emit("config://updated",&cfg);
    Ok((cfg,status))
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
async fn get_output_eq_status(
    app: AppHandle,
    state: State<'_, AppState>,
    resync: Option<bool>,
) -> Result<eq_sync::OutputEqStatus, String> {
    let st = state.ready().await?;
    eq_sync::output_status(&app, st, resync == Some(true)).await
}

#[tauri::command]
async fn set_output_eq_scope(
    app: AppHandle,
    state: State<'_, AppState>,
    scope: output_eq::EqScope,
    migration: Option<output_eq::OutputEqMigration>,
    expected_revision: u64,
) -> Result<(AppConfig, eq_sync::OutputEqStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit_independent(&app, st, eq_sync::IndependentMutation::Scope {
        scope, migration: migration.unwrap_or_default(), expected_revision,
    }).await
}

#[tauri::command]
async fn set_output_eq_manual(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    device_id: String,
    value: output_eq::OutputEq,
    expected_revision: u64,
) -> Result<(AppConfig, eq_sync::OutputEqStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit_independent(&app, st, eq_sync::IndependentMutation::Manual {
        profile_id, device_id, value, expected_revision,
    }).await
}

#[tauri::command]
async fn set_output_eq_correction(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    device_id: String,
    action: eq_sync::HeadphoneAction,
    expected_revision: u64,
) -> Result<(AppConfig, eq_sync::OutputEqStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit_independent(&app, st, eq_sync::IndependentMutation::Correction {
        profile_id, device_id, action, expected_revision,
    }).await
}

#[tauri::command]
async fn set_output_eq_master(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
    enabled: bool,
    expected_revision: u64,
) -> Result<(AppConfig, eq_sync::OutputEqStatus), String> {
    let st = state.ready().await?;
    eq_sync::edit_independent(&app, st, eq_sync::IndependentMutation::Master {
        profile_id, enabled, expected_revision,
    }).await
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
    app: AppHandle,
    state: State<'_, AppState>,
    hide: bool,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = state.ready().await?;
    {
        let mut store = st.store.lock();
        store.set_hide_system_apps(hide)?;
    }
    let (snap, _) = push_display_prefs(st).await?;
    let cfg = st.sync_shared_config();
    let _ = app.emit("audio://sessions", &snap);
    let _ = app.emit("config://updated", &cfg);
    Ok((snap, cfg))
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
    let ui = app.clone();
    app.run_on_main_thread(move || show_main_window(&ui)).map_err(|err| err.to_string())
}

#[tauri::command]
async fn hide_flyout(app: AppHandle) -> Result<(), String> {
    hide_flyout_window(&app);
    Ok(())
}

/// Publish actual persisted state after a failed engine operation. A failed
/// rollback must not be reported as a successful config write; engine context
/// is invalidated independently when its command acknowledgement fails.
fn rollback_ducking_and_publish(app:&AppHandle,st:&InnerAppState,previous:DuckingConfig,error:String)->String {
    let restored=st.store.lock().set_ducking(previous);
    let cfg=st.sync_shared_config();
    let _=app.emit("config://updated",&cfg);
    ducking_rollback_error(error,restored)
}
fn ducking_rollback_error(error:String,restored:Result<(),String>)->String {
    match restored {
        Ok(())=>format!("{error}; previous settings restored on disk, but audio state was not confirmed. Restart FlowMix before further edits."),
        Err(rollback)=>format!("{error}; settings rollback failed: {rollback}. Settings and audio state may differ; restart FlowMix and verify the settings."),
    }
}

#[tauri::command]
async fn set_ducking_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mut config: DuckingConfig,
    expected: Option<DuckingParameterContext>,
) -> Result<AppConfig, String> {
    let st = state.ready().await?;
    // Serialize with profile activation and tray edits. Persist opt-in
    // before ever starting the selected application measurement.
    let _serial = st.profile_switch.serial.lock().await;
    let force_context_epoch=expected.is_none();
    let previous = {
        let store=st.store.lock();
        let previous=store.config.ducking.clone();
        if let Some(expected)=expected {
            if shutdown_started() || !expected.matches(&store.config,st.audio.app_meter_config_generation(&previous)) {
                return Err("The ducking source or profile changed; try again".into());
            }
            // Context-bound source/target edits never overwrite a newer numeric
            // write which finished while this request was waiting for the lock.
            config.threshold=previous.threshold;
            config.duck_level=previous.duck_level;
            config.release_hold_ms=previous.release_hold_ms;
            config.fade_ms=previous.fade_ms;
        }
        previous
    };
    config.restrict_consent(&previous);
    st.store.lock().set_ducking(config.clone())?;
    let applied=if force_context_epoch {
        st.audio.replace_ducking_config(config).await
    } else { st.audio.set_ducking_config(config).await };
    if let Err(err)=applied {
        return Err(rollback_ducking_and_publish(&app,st,previous,err));
    }
    let cfg = st.sync_shared_config();
    if let Ok(snap) = st.audio.get_snapshot().await {
        rebuild_tray_menu(&app, &cfg, &snap.outputs);
    }
    let _ = app.emit("config://updated", &cfg);
    Ok(cfg)
}

/// Curve updates are intentionally numeric-only and context-bound.  A wheel/drag
/// request cannot overwrite a source, grant consent, or edit another scene.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DuckingParameterContext {
    active_profile_id: Option<String>,
    meter_generation: Option<String>,
    enabled: bool,
    trigger_app_key: String,
    isolated_app_meter: bool,
    duck_mode: String,
    target_app_keys: Vec<String>,
    whitelist_app_keys: Vec<String>,
}
impl DuckingParameterContext {
    fn matches(&self, cfg: &AppConfig, generation: Option<String>) -> bool {
        let d = &cfg.ducking;
        self.active_profile_id == cfg.active_profile_id
            && self.meter_generation == generation
            && self.enabled == d.enabled
            && self.trigger_app_key == d.trigger_app_key
            && self.isolated_app_meter == d.isolated_app_meter
            && self.duck_mode == d.duck_mode
            && self.target_app_keys == d.target_app_keys
            && self.whitelist_app_keys == d.whitelist_app_keys
    }
}
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DuckingParameterPatch {
    threshold: Option<f32>,
    duck_level: Option<f32>,
    release_hold_ms: Option<u64>,
    fade_ms: Option<u64>,
}
impl DuckingParameterPatch {
    fn apply(self, previous: &DuckingConfig) -> Result<DuckingConfig,String> {
        let mut next=previous.clone();
        if let Some(v)=self.threshold { if !v.is_finite() || !(0.01..=0.5).contains(&v) {return Err("Invalid threshold".into())} next.threshold=v; }
        if let Some(v)=self.duck_level { if !v.is_finite() || !(0.0..=0.8).contains(&v) {return Err("Invalid duck level".into())} next.duck_level=v; }
        if let Some(v)=self.release_hold_ms { if !(200..=5000).contains(&v) {return Err("Invalid release hold".into())} next.release_hold_ms=v; }
        if let Some(v)=self.fade_ms { if !(50..=1000).contains(&v) {return Err("Invalid fade".into())} next.fade_ms=v; }
        Ok(next)
    }
}
#[tauri::command]
async fn set_ducking_parameters(
    app: AppHandle,
    state: State<'_,AppState>,
    expected: DuckingParameterContext,
    patch: DuckingParameterPatch,
) -> Result<AppConfig,String> {
    let st=state.ready().await?;
    let _serial=st.profile_switch.serial.lock().await;
    let (previous,next)={
        let mut store=st.store.lock();
        let previous=store.config.ducking.clone();
        if shutdown_started() || !expected.matches(&store.config,st.audio.app_meter_config_generation(&previous)) {
            return Err("The ducking source or profile changed; try again".into());
        }
        let next=patch.apply(&previous)?;
        // Persist before applying, retaining the existing rollback guarantee.
        store.set_ducking(next.clone())?;
        (previous,next)
    };
    if let Err(err)=st.audio.set_ducking_config(next).await {
        return Err(rollback_ducking_and_publish(&app,st,previous,err));
    }
    let cfg=st.sync_shared_config();
    // No tray menu rebuild: the changed parameters do not affect its checked
    // labels. Other windows see the authoritative snapshot on a distinct event;
    // main settles the single in-flight command from its direct reply only.
    let _=app.emit("ducking://parameters_updated",&cfg);
    Ok(cfg)
}

#[cfg(test)]
mod ducking_parameter_tests {
    use super::*;
    #[test]
    fn failed_audio_ack_reports_rollback_outcome_without_claiming_live_success() {
        let restored=ducking_rollback_error("audio closed".into(),Ok(()));
        assert!(restored.contains("restored on disk")&&restored.contains("audio state was not confirmed"));
        let failed=ducking_rollback_error("audio closed".into(),Err("disk full".into()));
        assert!(failed.contains("audio closed")&&failed.contains("rollback failed: disk full")&&!failed.contains("restored on disk"));
    }

    #[test]
    fn numeric_patch_preserves_source_and_permission_and_checks_range() {
        let previous=DuckingConfig{enabled:true,trigger_app_key:"discord.exe".into(),isolated_app_meter:true,
            target_app_keys:vec!["music.exe".into()],..DuckingConfig::default()};
        let patch: DuckingParameterPatch=serde_json::from_str(r#"{"threshold":0.2,"release_hold_ms":3000}"#).unwrap();
        let next=patch.apply(&previous).unwrap();
        assert_eq!(next.threshold,0.2);assert_eq!(next.release_hold_ms,3000);
        assert!(next.enabled&&next.isolated_app_meter);assert_eq!(next.trigger_app_key,previous.trigger_app_key);
        assert_eq!(next.target_app_keys,previous.target_app_keys);assert_eq!(next.duck_level,previous.duck_level);
        assert!(serde_json::from_str::<DuckingParameterPatch>(r#"{"isolated_app_meter":true}"#).is_err());
        assert!(serde_json::from_str::<DuckingParameterPatch>(r#"{"threshold":1.0}"#).unwrap().apply(&previous).is_err());
    }
    #[test]
    fn numeric_context_refuses_profile_source_consent_and_targets_changes() {
        let mut cfg=AppConfig::default();
        let context=DuckingParameterContext{active_profile_id:None,meter_generation:Some("1".into()),enabled:false,
            trigger_app_key:"__mic__".into(),isolated_app_meter:false,duck_mode:"targets".into(),target_app_keys:vec![],whitelist_app_keys:vec![]};
        cfg.active_profile_id=None;
        assert!(context.matches(&cfg,Some("1".into())));
        assert!(!context.matches(&cfg,Some("2".into())));
        cfg.active_profile_id=Some("other".into());assert!(!context.matches(&cfg,Some("1".into())));
        cfg.active_profile_id=None;cfg.ducking.target_app_keys.push("new.exe".into());
        assert!(!context.matches(&cfg,Some("1".into())));
        cfg.ducking.target_app_keys.clear();cfg.ducking.trigger_app_key="new.exe".into();
        assert!(!context.matches(&cfg,Some("1".into())));
        cfg.ducking.trigger_app_key="__mic__".into();cfg.ducking.isolated_app_meter=true;
        assert!(!context.matches(&cfg,Some("1".into())));
    }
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
    let generation=if enabled { st.audio.app_meter_config_generation(&previous) }
        else { st.audio.app_meter_selection_generation_for_revoke(&previous) };
    if shutdown_started() || previous.trigger_app_key != expected_app_key
        || generation.as_deref() != Some(expected_config_generation.as_str())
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
        return Err(rollback_ducking_and_publish(&app,st,previous,err));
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
    let generation = st.hotkeys.reload();
    st.hotkeys.wait_for_registration(generation).await;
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
    // The coordinator lock covers both the live identity read and the
    // persisted deletion; scheduled/manual switches cannot race this check.
    st.store.lock().delete_profile(&profile_id, snap.active_profile_id.as_deref())?;
    // Deletion of an inactive profile changes no live sound or ownership.
    // In particular, never relabel the engine or reapply EQ/routes here.
    st.auto_scenes.wake();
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
async fn midi_surface_state(state: State<'_, AppState>, enumerate: bool)->Result<serde_json::Value,String>{
    #[cfg(feature="midi-surface-v2")] {
        let st=state.ready().await?;
        Ok(serde_json::json!({"available":true,"status":st.midi.surface.status(),"ports":enumerate.then(midi_engine::surface::ports)}))
    }
    #[cfg(not(feature="midi-surface-v2"))] {let _=(state,enumerate); Ok(serde_json::json!({"available":false}))}
}

#[tauri::command]
async fn midi_surface_configure(state: State<'_, AppState>, options: Option<serde_json::Value>)->Result<serde_json::Value,String>{
    #[cfg(feature="midi-surface-v2")] {
        let st=state.ready().await?;
        if options.is_some() && !st.shared_config.lock().midi.enabled {return Err("Enable MIDI first".into());}
        let options=options.map(serde_json::from_value::<midi_engine::surface::Options>).transpose().map_err(|e|e.to_string())?;
        let status=st.midi.surface.configure(options)?;
        serde_json::to_value(status).map_err(|e|e.to_string())
    }
    #[cfg(not(feature="midi-surface-v2"))] {let _=(state,options);Err("MIDI Surface v2 was not compiled in".into())}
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
    let next_cfg = eq_sync::import_config(&app, st, raw_json).await?;
    {
        let store=st.store.lock();
        st.mirror.reload(store.config.mirror.clone());
        st.sidetone.reload(store.config.sidetone.clone());
    }
    st.auto_scenes.notify_manual_profile_switch();
    st.auto_scenes.emit_game_status(&app);
    let hidden_keys: Vec<String> = next_cfg
        .hidden_apps
        .iter()
        .map(|h| h.app_key.clone())
        .collect();
    // Import replaces the ducking intent, so an older queued slider edit must
    // not apply to the imported settings even when selection is unchanged.
    if let Err(error)=st.audio.replace_ducking_config(next_cfg.ducking.clone()).await {
        let cfg=st.sync_shared_config();
        let _=app.emit("config://updated",&cfg);
        // The EQ-aware import has already committed the new settings. Do not
        // claim success (or pretend its durable effects can be rolled back here).
        return Err(format!("Settings imported on disk, but audio configuration could not be applied: {error}. Restart FlowMix to load the imported settings."));
    }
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
                    if let Err(error)=st.audio.set_ducking_config(next).await {
                        let message=rollback_ducking_and_publish(&app_handle,&st,previous,error);
                        tracing::error!("Tray ducking toggle failed: {message}");
                        let _=app_handle.emit("ducking://save_error",&message);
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
        let fallback = TRAY_MENU_GATE.lock().fallback();
        if fallback {
            if let Some(tray) = app.tray_by_id("flowmix-tray") {
                if tray.set_menu(Some(menu)).is_ok() {
                    TRAY_MENU_GATE.lock().force_native();
                } else {
                    TRAY_MENU_GATE.lock().native_attach_failed();
                }
            } else {
                TRAY_MENU_GATE.lock().native_attach_failed();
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

/// Called on the UI thread, outside WebView2's COM callback. A confirmed browser
/// process exit has closed the controls; attach the native menu immediately
/// rather than waiting on a dead custom tray WebView. The menu remains sticky
/// and Quit still uses the existing graceful shutdown path. Never auto-restart.
pub(crate) fn ensure_native_tray_for_browser_exit(app: &AppHandle) -> bool {
    if shutdown_started() || !webview_health::browser_exit_confirmed(app) {
        return false;
    }
    set_main_meter_visibility(app, false);
    // Browser exit affects every webview. Hide dead overlays regardless of
    // whether native tray attachment succeeded, without changing preferences.
    disable_dead_overlays_on_ui(app);
    if TRAY_MENU_GATE.lock().native_attached() {
        // A prior successful native attachment remains valid after browser death.
        sync_tray_tooltip(app);
        return true;
    }
    // A prior custom-menu timeout may have selected native mode without
    // successfully attaching a menu. Retry exactly once for this opportunity.
    if attach_native_tray_menu(app).is_none() {
        sync_tray_tooltip(app);
        return false;
    }
    hide_tray_menu_window(app);
    sync_tray_tooltip(app);
    tracing::warn!("Native tray recovery menu attached after confirmed WebView2 browser exit");
    true
}

/// Try a single native attachment; no popup, wait, or retry loop. Selecting the
/// fallback mode invalidates old custom-window acknowledgements even if the
/// Windows menu attachment then fails. Only success marks it attached.
fn attach_native_tray_menu(app: &AppHandle) -> Option<Menu<tauri::Wry>> {
    TRAY_MENU_GATE.lock().request_native();
    let menu = NATIVE_TRAY_MENU.lock().clone()?;
    let tray = app.tray_by_id("flowmix-tray")?;
    if tray.set_menu(Some(menu.clone())).is_err() {
        TRAY_MENU_GATE.lock().native_attach_failed();
        tracing::warn!("Native tray menu attach failed; remains retryable on right click");
        return None;
    }
    TRAY_MENU_GATE.lock().force_native();
    Some(menu)
}

/// On a normal custom-tray timeout or explicit retry, the native menu can be
/// displayed immediately. Never invoke a popup through a failed browser.
fn popup_attached_tray_menu(app: &AppHandle, menu: &Menu<tauri::Wry>) {
    if !webview_health::browser_exit_confirmed(app) {
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.popup_menu(menu);
        }
    }
}

fn open_tray_menu(app: &AppHandle, anchor: tauri::PhysicalPosition<f64>) {
    let app = app.clone();
    let ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        if webview_health::browser_exit_confirmed(&ui) {
            // Normally already attached by the crash callback. Retry attachment
            // only on explicit right click if the tray was unavailable earlier.
            ensure_native_tray_for_browser_exit(&ui);
            return;
        }
        let (fallback, native_attached) = {
            let gate = TRAY_MENU_GATE.lock();
            (gate.fallback(), gate.native_attached())
        };
        if fallback {
            // The previous timeout's native attach may have failed. A user
            // right click gets one retry, while an attached menu is owned by Windows.
            if !native_attached {
                if let Some(menu) = attach_native_tray_menu(&ui) {
                    popup_attached_tray_menu(&ui, &menu);
                }
            }
            return;
        }
        let Some(seq) = TRAY_MENU_GATE.lock().begin((anchor.x, anchor.y)) else {
            return;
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
                // A custom-menu deadline already queued at browser death must
                // not try to pop up a menu through a now-closed main WebView.
                if webview_health::browser_exit_confirmed(&app) {
                    ensure_native_tray_for_browser_exit(&app);
                    return;
                }
                if !TRAY_MENU_GATE.lock().expire(seq) { return; }
                tracing::warn!("tray menu window did not answer; using Windows menu until restart");
                hide_tray_menu_window(&app);
                if let Some(menu) = attach_native_tray_menu(&app) {
                    popup_attached_tray_menu(&app, &menu);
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

/// Only the UI thread changes the native mouse mode. The sleeping watcher may
/// have observed a now-obsolete configuration; a queued tick rechecks it on UI.
static HUD_CTRL_POLL: Mutex<hud_ctrl_poll::Poll> = parking_lot::const_mutex(hud_ctrl_poll::Poll::new());
static HUD_MOUSE_GATE: Mutex<window_lifecycle::HudMouseGate> =
    parking_lot::const_mutex(window_lifecycle::HudMouseGate::new());

fn apply_hud_mouse_mode(app: &AppHandle, win: &tauri::WebviewWindow, mode: window_lifecycle::HudMouseMode) -> bool {
    match win.set_ignore_cursor_events(mode.ignore_cursor) {
        Ok(()) => {
            let _ = app.emit_to("hud", "hud://ctrl-unlock", mode.ctrl_unlocked);
            true
        }
        Err(err) => {
            tracing::warn!("Mini-HUD mouse mode could not be applied: {err}");
            false
        }
    }
}

/// Invoked on the UI thread, not from stale watcher state across a sleep.
fn disable_dead_overlays_on_ui(app: &AppHandle) {
    hide_flyout_window(app);
    set_hud_ctrl_polling(app, false);
    let mode = HUD_MOUSE_GATE.lock().configure(false, false);
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        st.audio.set_hud_visible(false);
    }
    if let Some(win) = app.get_webview_window("hud") {
        apply_hud_mouse_mode(app, &win, mode);
        let _ = win.hide();
    }
}

fn update_hud_ctrl_on_ui(app: &AppHandle) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    if shutdown_started() || webview_health::browser_exit_confirmed(app)
        || !HUD_CTRL_POLL.lock().active() {
        return;
    }
    let Some(win) = app.get_webview_window("hud") else { return; };
    let ctrl = unsafe { (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
    let mut pt = POINT::default();
    let over = unsafe { GetCursorPos(&mut pt) }.is_ok()
        && match (win.outer_position(), win.outer_size()) {
            (Ok(p), Ok(s)) => pt.x >= p.x && pt.y >= p.y
                && pt.x < p.x + s.width as i32 && pt.y < p.y + s.height as i32,
            _ => false,
        };
    // Never hold the gate lock during native calls. Only this thread writes it;
    // commit a pointer transition only if its native update succeeded.
    let mut next = *HUD_MOUSE_GATE.lock();
    if let Some(mode) = next.observe(ctrl, over) {
        if apply_hud_mouse_mode(app, &win, mode) {
            *HUD_MOUSE_GATE.lock() = next;
        }
    }
}

/// Only schedule a timer for a visible, click-through HUD. Disabling while a
/// tick is asleep spends at most that last tick; no dedicated OS thread or
/// idle polling loop survives. The native Ctrl/cursor read stays on the UI thread.
fn set_hud_ctrl_polling(app: &AppHandle, enabled: bool) {
    let start = HUD_CTRL_POLL.lock().configure(enabled && !shutdown_started());
    if !start { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let tick = HUD_CTRL_POLL.lock().tick(shutdown_started());
            let token = match tick {
                hud_ctrl_poll::Tick::Stop => return,
                hud_ctrl_poll::Tick::Wait => continue,
                hud_ctrl_poll::Tick::Dispatch(t) => t,
            };
            let ui = app.clone();
            if app.run_on_main_thread(move || {
                let current = HUD_CTRL_POLL.lock().take_dispatch(token);
                if current { update_hud_ctrl_on_ui(&ui); }
            }).is_err() {
                HUD_CTRL_POLL.lock().take_dispatch(token);
            }
        }
    });
}

pub(crate) fn apply_hud_window_state(app: &AppHandle, hud: &HudConfig) {
    let ui = app.clone();
    let requested = hud.clone();
    if let Err(err) = app.run_on_main_thread(move || {
        if shutdown_started() { return; }
        // Read at dispatch time, so an older asynchronous config publication
        // cannot overwrite a more recent tray/settings action.
        let requested_active = requested.enabled && requested.click_through;
        let latest = ui.try_state::<AppState>().and_then(|s| s.try_get())
            .map(|st| {
                let store = st.store.lock();
                store.config.hud.clone()
            }).unwrap_or(requested);
        // If off/on was coalesced before this dispatch, the latest settings
        // still win but the old Ctrl gesture must not survive the transition.
        let coalesced_transition = requested_active != (latest.enabled && latest.click_through);
        apply_hud_window_state_on_ui(&ui, &latest, coalesced_transition);
    }) {
        tracing::warn!("Mini-HUD window state could not be dispatched: {err}");
    }
}

fn apply_hud_window_state_on_ui(app: &AppHandle, hud: &HudConfig, coalesced_transition: bool) {
    let enabled = hud.enabled && !webview_health::browser_exit_confirmed(app);
    if !enabled || !hud.click_through { set_hud_ctrl_polling(app, false); }
    let mode = HUD_MOUSE_GATE.lock().configure_after_transition(enabled, hud.click_through, coalesced_transition);
    let Some(win) = app.get_webview_window("hud") else {
        if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
            st.audio.set_hud_visible(false);
        }
        set_hud_ctrl_polling(app, false);
        return;
    };
    if !enabled {
        apply_hud_mouse_mode(app, &win, mode);
        let _ = win.hide();
        if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
            st.audio.set_hud_visible(false);
        }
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

    apply_hud_mouse_mode(app, &win, mode);
    if let Err(err) = win.show() {
        tracing::warn!("Mini-HUD could not be shown: {err}");
    }
    let _ = win.set_always_on_top(true);
    let visible = win.is_visible().unwrap_or(false);
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        st.audio.set_hud_visible(visible);
    }
    set_hud_ctrl_polling(app, visible && hud.click_through);
    if !visible {
        HUD_MOUSE_GATE.lock().configure(false, false);
    }
}

/// Keep the audio engine's expensive meter cadence tied to actual native
/// visibility. Main may still be visible on a second monitor when unfocused.
static MAIN_METER_VISIBLE: AtomicBool = AtomicBool::new(true);

fn set_main_meter_visibility(app: &AppHandle, visible: bool) {
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        if MAIN_METER_VISIBLE.swap(visible, Ordering::AcqRel) != visible {
            st.audio.set_main_window_visible(visible);
        }
    }
}

fn refresh_main_meter_visibility(app: &AppHandle) {
    let visible = app.get_webview_window("main").is_some_and(|win|
        window_lifecycle::meter_visible(
            webview_health::browser_exit_confirmed(app),
            win.is_visible().ok(), win.is_minimized().ok(),
        ));
    set_main_meter_visibility(app, visible);
}

pub(crate) fn show_main_window(app: &AppHandle) {
    hide_flyout_window(app);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        webview_health::main_shown(app);
    }
    refresh_main_meter_visibility(app);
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
    let tooltip = if webview_health::browser_exit_confirmed(app) {
        if cfg.language == "ru" {
            "FlowMix: сбой интерфейса. ПКМ - выход и повторный запуск.".to_string()
        } else {
            "FlowMix: interface crashed. Right-click Quit, then reopen.".to_string()
        }
    } else {
        format_tray_tooltip(&cfg, master_pct, mic_muted)
    };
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
        let comparing = st.eq.lock().await.has_comparison();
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
async fn install_update(app: AppHandle, expected_version: String) -> Result<(), String> {
    updater::install(app, expected_version).await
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
/// runs in the tray for weeks). Every check refreshes the available release.
fn spawn_update_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        use std::time::Duration;
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            let enabled = match app.try_state::<AppState>().and_then(|s| s.try_get()) {
                Some(st) => st.store.lock().config.check_updates,
                None => false,
            };
            if enabled {
                match updater::check(&app).await {
                    Ok(Some(info)) => tracing::info!("update available: {}", info.version),
                    Ok(None) => {}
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
        .manage(webview_health::WebviewHealth::default())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            webview_health::attach_observer(app.handle());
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
            webview_health::set_language(app.handle(), &initial_cfg.language);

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
                config_publication_seq: AtomicU64::new(0),
                osd_seq,
                flyout_last_hidden_ms: Arc::clone(&flyout_last_hidden_ms),
                normal_window_size: Mutex::new(None),
                last_tray_master_pct: AtomicU32::new(100),
                last_tray_mic_muted: AtomicBool::new(false),
            };
            let synced_cfg = inner_state.sync_shared_config();
            app.state::<AppState>().init(inner_state);
            #[cfg(feature="local-control-v1")]
            local_control::start(app.handle().clone());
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
                            // A browser-process death closed every WebView. Do not
                            // attempt to open a dead flyout; native right-click
                            // remains available, and double-click still shows main.
                            if webview_health::browser_exit_confirmed(app) { return; }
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
            // A browser failure may have arrived before the tray was constructed.
            ensure_native_tray_for_browser_exit(app.handle());

            let _ = app.emit("config://updated", &synced_cfg);
            if let Some(ref snap) = initial_snap {
                let _ = app.emit("audio://sessions", snap);
            }

            apply_hud_window_state(app.handle(), &synced_cfg.hud);
            spawn_doctor_watcher(app.handle().clone());
            spawn_update_watcher(app.handle().clone());

            // Opening a .flowmix file always shows the window: the import asks for confirmation.
            let start_minimized = !scene_waiting
                && (initial_cfg.start_minimized || std::env::args().any(|a| a == "--minimized"));
            if start_minimized {
                set_main_meter_visibility(app.handle(), false);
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
            ("main", WindowEvent::Focused(true)) => {
                // A backgrounded WebView can throttle animation frames. A new
                // foreground opportunity gets its full bounded readiness window.
                webview_health::main_hidden(window.app_handle());
                webview_health::main_shown(window.app_handle());
                refresh_main_meter_visibility(window.app_handle());
            }
            ("main", WindowEvent::Focused(false)) => {
                webview_health::main_hidden(window.app_handle());
                refresh_main_meter_visibility(window.app_handle());
            }
            ("main", WindowEvent::Resized(_)) => {
                refresh_main_meter_visibility(window.app_handle());
            }
            ("main", WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                let _ = window.hide();
                webview_health::main_hidden(window.app_handle());
                set_main_meter_visibility(window.app_handle(), false);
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
            webview_health::report_main_frontend_ready,
            webview_health::report_main_mixer_data_ready,
            ping_com_mta,
            get_audio_snapshot,
            get_app_config,
            get_hotkey_registration,
            take_config_notice,
            get_recovery_review,
            refresh_recovery_review,
            prepare_recovery_review,
            confirm_recovery_review,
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
            patch_mirror_config,
            get_sidetone_status,
            patch_sidetone_config,
            get_eq_apo_status,
            get_output_eq_status,
            set_output_eq_scope,
            set_output_eq_manual,
            set_output_eq_correction,
            set_output_eq_master,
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
            set_ducking_parameters,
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
            midi_surface_state,
            midi_surface_configure,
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
mod config_publication_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn runtime_revision_is_not_learned_from_persisted_configuration() {
        let cfg=AppConfig::default();
        let encoded=serde_json::to_value(&cfg).unwrap();
        assert!(encoded.get("runtime_config_revision").is_none());
        let imported:AppConfig=serde_json::from_value(serde_json::json!({"runtime_config_revision":"999"})).unwrap();
        assert!(imported.runtime_config_revision.is_none());
        let mut dto=cfg;
        dto.runtime_config_revision=Some("5".into());
        assert_eq!(serde_json::to_value(dto).unwrap()["runtime_config_revision"],"5");
    }

    #[test]
    fn old_snapshot_cannot_publish_after_a_newer_store_mutation() {
        let store = Mutex::new(1u32);
        let shared = Mutex::new(0u32);
        let (snapshot_tx, snapshot_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (writer_tx, writer_rx) = mpsc::channel();

        std::thread::scope(|scope| {
            let store_ref = &store;
            let shared_ref = &shared;
            let reader = scope.spawn(move || {
                publish_config_snapshot(store_ref, shared_ref, |value| {
                    let captured = *value;
                    snapshot_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    captured
                })
            });
            snapshot_rx.recv().unwrap();
            let writer = scope.spawn(move || {
                writer_tx.send(()).unwrap();
                *store_ref.lock() = 2;
                publish_config_snapshot(store_ref, shared_ref, |v| *v)
            });
            writer_rx.recv().unwrap();
            // The older snapshot remains in-flight. Its store guard must
            // keep any real mutation from acquiring the store at this point.
            let mutation_blocked = store.try_lock().is_none();
            release_tx.send(()).unwrap();
            assert_eq!(reader.join().unwrap(), 1);
            assert_eq!(writer.join().unwrap(), 2);
            assert!(mutation_blocked);
            assert_eq!(*shared.lock(), 2);
        });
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
