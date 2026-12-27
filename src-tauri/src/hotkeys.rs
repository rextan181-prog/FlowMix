use crate::audio_engine::AudioHandle;
use crate::models::{AppConfig, HoldDuckShortcut, HotkeyAction, HotkeyBinding, OsdPayload};
use crate::profiles::ProfileStore;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetMessageW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetTimer, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, HWND_MESSAGE,
    KBDLLHOOKSTRUCT, MSG, MSGFLT_ALLOW, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_DISPLAYCHANGE, WM_ENDSESSION, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_QUERYENDSESSION,
    WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};

static HOLD_AUDIO: OnceLock<AudioHandle> = OnceLock::new();
static HOLD_ENABLED: AtomicBool = AtomicBool::new(false);
static HOLD_MODS: AtomicU32 = AtomicU32::new(0);
static HOLD_VK: AtomicU32 = AtomicU32::new(0);
static HOLD_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Message-only hotkey window; the hold-duck watchdog timer is attached to it.
static HOTKEY_HWND: AtomicIsize = AtomicIsize::new(0);
/// App handle for the hidden top-level window that sees Windows logoff / shutdown.
static SESSION_APP: OnceLock<AppHandle> = OnceLock::new();

const HOLD_WATCHDOG_TIMER: usize = 0x4D58;

fn is_key_down(vk: u32) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn start_hold_watchdog() {
    let raw = HOTKEY_HWND.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            SetTimer(Some(HWND(raw as *mut _)), HOLD_WATCHDOG_TIMER, 120, None);
        }
    }
}

fn stop_hold_watchdog() {
    let raw = HOTKEY_HWND.load(Ordering::Acquire);
    if raw != 0 {
        unsafe {
            let _ = KillTimer(Some(HWND(raw as *mut _)), HOLD_WATCHDOG_TIMER);
        }
    }
}

/// The key-up can be lost (secure desktop / Win+L / UAC, focus on an elevated window), which
/// would leave everything ducked forever. Poll the physical key while the hold is active.
fn hold_watchdog_tick() {
    if !HOLD_ACTIVE.load(Ordering::Acquire) {
        stop_hold_watchdog();
        return;
    }
    let vk = HOLD_VK.load(Ordering::Acquire);
    if vk == 0 || !is_key_down(vk) {
        if HOLD_ACTIVE.swap(false, Ordering::AcqRel) {
            tracing::info!("hold-to-duck released by watchdog (key-up was not delivered)");
            if let Some(audio) = HOLD_AUDIO.get() {
                audio.set_manual_duck_hold(false);
            }
        }
        stop_hold_watchdog();
    }
}

fn current_modifier_mask_async() -> u32 {
    unsafe {
        let mut mask = 0u32;
        if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
            mask |= 1;
        }
        if (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
            mask |= 2;
        }
        if (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
            mask |= 4;
        }
        if ((GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0)
            || ((GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0)
        {
            mask |= 8;
        }
        mask
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && HOLD_ENABLED.load(Ordering::Acquire) {
        let target_vk = HOLD_VK.load(Ordering::Acquire);
        if target_vk != 0 && lparam.0 != 0 {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if kb.vkCode == target_vk {
                let msg = wparam.0 as u32;
                if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                    let req_mods = HOLD_MODS.load(Ordering::Acquire);
                    if (current_modifier_mask_async() & req_mods) == req_mods
                        && !HOLD_ACTIVE.swap(true, Ordering::AcqRel) {
                            if let Some(audio) = HOLD_AUDIO.get() {
                                audio.set_manual_duck_hold(true);
                            }
                            start_hold_watchdog();
                        }
                } else if (msg == WM_KEYUP || msg == WM_SYSKEYUP)
                    && HOLD_ACTIVE.swap(false, Ordering::AcqRel) {
                        if let Some(audio) = HOLD_AUDIO.get() {
                            audio.set_manual_duck_hold(false);
                        }
                        stop_hold_watchdog();
                    }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn sync_hold_hook(hook: &mut Option<HHOOK>, spec: &HoldDuckShortcut) {
    let want = spec.enabled && spec.vk != 0;
    HOLD_ENABLED.store(want, Ordering::Release);
    HOLD_MODS.store(spec.modifiers, Ordering::Release);
    HOLD_VK.store(spec.vk, Ordering::Release);

    if !want {
        if HOLD_ACTIVE.swap(false, Ordering::AcqRel) {
            if let Some(audio) = HOLD_AUDIO.get() {
                audio.set_manual_duck_hold(false);
            }
        }
        if let Some(h) = hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
        return;
    }

    if hook.is_none() {
        if let Ok(h) = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0) } {
            *hook = Some(h);
        }
    }
}

const WM_APP_RELOAD_HOTKEYS: u32 = WM_APP + 1;
const WM_APP_SHUTDOWN: u32 = WM_APP + 2;
pub const WM_APP_SHOW_MAIN: u32 = WM_APP + 3;

// Distinguish an unconfirmed registration from an OS rejection. The error
// field is already used by the UI and remains backward-compatible.
pub const REGISTRATION_PENDING: &str = "Registration pending";

type RegistrationErrors = HashMap<String, Option<String>>;

#[derive(Default)]
struct RegistrationReport {
    generation: u64,
    bindings: Vec<HotkeyBinding>,
    errors: RegistrationErrors,
}

fn same_registration(a: &HotkeyBinding, b: &HotkeyBinding) -> bool {
    a.id == b.id && a.modifiers == b.modifiers && a.vk == b.vk &&
        a.enabled == b.enabled && a.action == b.action
}

impl RegistrationReport {
    fn errors_for(&self, generation: u64, bindings: &[HotkeyBinding]) -> RegistrationErrors {
        let confirmed = self.generation == generation &&
            self.bindings.len() == bindings.len() &&
            self.bindings.iter().zip(bindings).all(|(a, b)| same_registration(a, b));
        bindings.iter().map(|binding| {
            let error = if !binding.enabled || binding.vk == 0 {
                None
            } else if confirmed {
                self.errors.get(&binding.id).cloned().unwrap_or_else(|| Some(REGISTRATION_PENDING.to_string()))
            } else {
                Some(REGISTRATION_PENDING.to_string())
            };
            (binding.id.clone(), error)
        }).collect()
    }
}

#[derive(Clone)]
pub struct HotkeyHandle {
    hwnd_raw: Arc<AtomicIsize>,
    requested_generation: Arc<AtomicU64>,
    statuses: Arc<Mutex<RegistrationReport>>,
}

impl HotkeyHandle {
    pub fn reload(&self) -> u64 {
        let generation = self.requested_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let raw = self.hwnd_raw.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    WM_APP_RELOAD_HOTKEYS,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        generation
    }

    pub fn get_registration_errors(&self, bindings: &[HotkeyBinding]) -> HashMap<String, Option<String>> {
        let generation = self.requested_generation.load(Ordering::Acquire);
        self.statuses.lock().errors_for(generation, bindings)
    }

    // Only wait briefly for real worker acknowledgement, never assume that a
    // fixed delay implies that RegisterHotKey succeeded.
    pub async fn wait_for_registration(&self, generation: u64) {
        for _ in 0..20 {
            if self.statuses.lock().generation >= generation { return; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    pub fn shutdown(&self) {
        let raw = self.hwnd_raw.swap(0, Ordering::AcqRel);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut _)),
                    WM_APP_SHUTDOWN,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

pub fn spawn_hotkey_manager(
    app: AppHandle,
    audio: AudioHandle,
    store: Arc<Mutex<ProfileStore>>,
    shared_config: Arc<Mutex<AppConfig>>,
) -> Result<HotkeyHandle, String> {
    let hwnd_raw = Arc::new(AtomicIsize::new(0));
    let requested_generation = Arc::new(AtomicU64::new(0));
    let statuses = Arc::new(Mutex::new(RegistrationReport::default()));
    let osd_seq = Arc::new(AtomicU64::new(0));

    let hwnd_thread = Arc::clone(&hwnd_raw);
    let statuses_thread = Arc::clone(&statuses);
    let generation_thread = Arc::clone(&requested_generation);
    let cfg_thread = Arc::clone(&shared_config);
    let store_thread = Arc::clone(&store);
    let _ = HOLD_AUDIO.set(audio.clone());
    let _ = SESSION_APP.set(app.clone());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    std::thread::Builder::new()
        .name("flowmix-hotkeys".to_string())
        .spawn(move || {
            let class_name = w!("FlowMixHotkeyWindow");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(hotkey_wnd_proc),
                lpszClassName: class_name,
                ..Default::default()
            };
            unsafe { RegisterClassExW(&wc) };

            let hwnd = match unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    PCWSTR::null(),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            } {
                Ok(h) => h,
                Err(err) => {
                    let _ = ready_tx.send(Err(format!("CreateWindowExW failed: {err}")));
                    return;
                }
            };

            hwnd_thread.store(hwnd.0 as isize, Ordering::Release);
            HOTKEY_HWND.store(hwnd.0 as isize, Ordering::Release);
            unsafe {
                let _ = ChangeWindowMessageFilterEx(hwnd, WM_APP_SHOW_MAIN, MSGFLT_ALLOW, None);
            }
            let session_hwnd = create_session_watch_window();
            let mut active_ids: HashMap<i32, HotkeyBinding> = HashMap::new();
            let mut hold_hook: Option<HHOOK> = None;
            {
                let guard = cfg_thread.lock();
                register_all(hwnd, &guard.hotkeys, &mut active_ids, &statuses_thread, 0);
                sync_hold_hook(&mut hold_hook, &guard.hold_duck);
            }
            let _ = ready_tx.send(Ok(()));

            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                match msg.message {
                    WM_APP_RELOAD_HOTKEYS => {
                        let generation = generation_thread.load(Ordering::Acquire);
                        let (bindings, hold_spec) = {
                            let guard = cfg_thread.lock();
                            (guard.hotkeys.clone(), guard.hold_duck.clone())
                        };
                        register_all(hwnd, &bindings, &mut active_ids, &statuses_thread, generation);
                        sync_hold_hook(&mut hold_hook, &hold_spec);
                        let _ = app.emit("hotkeys://registered", ());
                    }
                    WM_APP_SHOW_MAIN => {
                        let app_handle = app.clone();
                        // wParam = 1: a second launch staged a .flowmix file to import.
                        let scene_waiting = msg.wParam.0 == 1;
                        let _ = app.run_on_main_thread(move || {
                            crate::show_main_window(&app_handle);
                            if scene_waiting {
                                let _ = app_handle.emit("scene://incoming", ());
                            }
                        });
                    }
                    WM_APP_SHUTDOWN => {
                        sync_hold_hook(&mut hold_hook, &HoldDuckShortcut::default());
                        unregister_all(hwnd, &mut active_ids);
                        stop_hold_watchdog();
                        HOTKEY_HWND.store(0, Ordering::Release);
                        unsafe {
                            if let Some(sh) = session_hwnd {
                                let _ = DestroyWindow(sh);
                            }
                            let _ = DestroyWindow(hwnd);
                            PostQuitMessage(0);
                        }
                        break;
                    }
                    WM_TIMER if msg.wParam.0 == HOLD_WATCHDOG_TIMER => {
                        hold_watchdog_tick();
                    }
                    WM_HOTKEY => {
                        let id = msg.wParam.0 as i32;
                        if let Some(binding) = active_ids.get(&id).cloned() {
                            dispatch_hotkey_action(
                                &app,
                                &audio,
                                &store_thread,
                                &cfg_thread,
                                &osd_seq,
                                binding.action,
                            );
                        }
                    }
                    _ => unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    },
                }
            }

            sync_hold_hook(&mut hold_hook, &HoldDuckShortcut::default());
            unregister_all(hwnd, &mut active_ids);
            hwnd_thread.store(0, Ordering::Release);
            *statuses_thread.lock() = RegistrationReport::default();
            let _ = app.emit("hotkeys://registered", ());
        })
        .map_err(|e| format!("Failed to spawn hotkey thread: {e}"))?;

    ready_rx
        .recv()
        .map_err(|_| "Hotkey thread exited before ready".to_string())??;

    Ok(HotkeyHandle {
        hwnd_raw,
        requested_generation,
        statuses,
    })
}

unsafe extern "system" fn hotkey_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Message-only windows never receive `WM_QUERYENDSESSION` / `WM_ENDSESSION` (they are sent to
/// top-level windows only), so logoff / shutdown / installer restarts are watched by a hidden,
/// never-shown top-level window on the same thread.
fn create_session_watch_window() -> Option<HWND> {
    let class_name = w!("FlowMixSessionWatchWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(session_wnd_proc),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) };
    match unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name,
            w!("FlowMix session watcher"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
    } {
        Ok(h) => Some(h),
        Err(err) => {
            tracing::warn!("session watch window unavailable: {err}");
            None
        }
    }
}

unsafe extern "system" fn session_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_QUERYENDSESSION => LRESULT(1),
        WM_DISPLAYCHANGE => {
            if let Some(app) = SESSION_APP.get() {
                crate::on_display_change(app);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                // Windows is about to terminate us: put ducked / soloed apps back now, because
                // Windows persists per-app volume and mute across restarts.
                if let Some(app) = SESSION_APP.get() {
                    crate::graceful_shutdown(app, "Windows session ending");
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn unregister_all(hwnd: HWND, active_ids: &mut HashMap<i32, HotkeyBinding>) {
    for id in active_ids.keys() {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), *id);
        }
    }
    active_ids.clear();
}

fn register_all(
    hwnd: HWND,
    bindings: &[HotkeyBinding],
    active_ids: &mut HashMap<i32, HotkeyBinding>,
    statuses: &Mutex<RegistrationReport>,
    generation: u64,
) {
    unregister_all(hwnd, active_ids);
    let mut err_map = HashMap::new();

    for (idx, binding) in bindings.iter().enumerate() {
        if !binding.enabled || binding.vk == 0 {
            err_map.insert(binding.id.clone(), None);
            continue;
        }
        let hotkey_id = (idx as i32) + 1;
        let allow_repeat = matches!(binding.action, HotkeyAction::ActiveWindowVolumeDelta { .. });
        let mods = build_win32_modifiers(binding.modifiers, !allow_repeat);

        match unsafe { RegisterHotKey(Some(hwnd), hotkey_id, mods, binding.vk) } {
            Ok(()) => {
                active_ids.insert(hotkey_id, binding.clone());
                err_map.insert(binding.id.clone(), None);
            }
            Err(err) => {
                err_map.insert(
                    binding.id.clone(),
                    Some(format!("Conflict or OS rejected shortcut ({err})")),
                );
            }
        }
    }

    *statuses.lock() = RegistrationReport { generation, bindings: bindings.to_vec(), errors: err_map };
}

pub fn build_win32_modifiers(mask: u32, no_repeat: bool) -> HOT_KEY_MODIFIERS {
    let mut mods = HOT_KEY_MODIFIERS(0);
    if (mask & 1) != 0 {
        mods |= MOD_ALT;
    }
    if (mask & 2) != 0 {
        mods |= MOD_CONTROL;
    }
    if (mask & 4) != 0 {
        mods |= MOD_SHIFT;
    }
    if (mask & 8) != 0 {
        mods |= MOD_WIN;
    }
    if no_repeat {
        mods |= MOD_NOREPEAT;
    }
    mods
}

fn dispatch_hotkey_action(
    app: &AppHandle,
    audio: &AudioHandle,
    _store: &Arc<Mutex<ProfileStore>>,
    shared_config: &Arc<Mutex<AppConfig>>,
    osd_seq: &Arc<AtomicU64>,
    action: HotkeyAction,
) {
    let app = app.clone();
    let audio = audio.clone();
    let cfg = Arc::clone(shared_config);
    let seq = Arc::clone(osd_seq);

    let active_window_action = matches!(
        action,
        HotkeyAction::ActiveWindowMute | HotkeyAction::ActiveWindowVolumeDelta { .. }
    );
    let action_label = format!("{action:?}");

    tauri::async_runtime::spawn(async move {
        let osd_result: Result<OsdPayload, String> = match action {
            HotkeyAction::MuteApp { app_key, .. } => audio.hotkey_mute_app(app_key).await,
            HotkeyAction::ActiveWindowMute => audio.hotkey_active_window_mute().await,
            HotkeyAction::ActiveWindowVolumeDelta { delta } => {
                let step = (delta as f32) / 100.0;
                audio.hotkey_active_window_volume_delta(step).await
            }
            HotkeyAction::ToggleOutputDevice => {
                let toggle = cfg.lock().toggle_devices.clone();
                audio
                    .hotkey_toggle_output_device(toggle.device_a_id, toggle.device_b_id)
                    .await
            }
            HotkeyAction::ToggleMicMute => audio.hotkey_toggle_mic_mute().await,
            HotkeyAction::ApplyProfile { profile_id } => {
                match crate::profile_switch::manual_from_app(&app, &profile_id).await {
                    Ok((snap, cfg)) => {
                        let name = cfg.profiles.iter().find(|p| p.id == profile_id)
                            .map(|p| p.name.as_str()).unwrap_or(profile_id.as_str());
                        Ok(OsdPayload {
                            title: format!("Profile: {name}"),
                            subtitle: format!("MASTER {}%", (snap.master_volume * 100.0).round() as i32),
                            volume: snap.master_volume, muted: snap.master_muted,
                            show_bar: false, icon_base64: None, kind: "profile".to_string(),
                            timestamp_ms: SystemTime::now().duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64).unwrap_or(0),
                        })
                    }
                    Err(e) => Err(e),
                }
            }
        };

        match osd_result {
            Ok(payload) => show_osd_overlay(&app, &seq, payload).await,
            Err(err) => {
                tracing::info!("hotkey {action_label} not applied: {err}");
                if active_window_action && err == crate::audio_engine::NO_FOREGROUND_SESSION {
                    // Say why nothing happened instead of failing silently.
                    let ru = cfg.lock().language == "ru";
                    let payload = OsdPayload {
                        title: if ru { "Активное окно" } else { "Active window" }.to_string(),
                        subtitle: if ru {
                            "Нет звука: громкость не изменена"
                        } else {
                            "No audio: volume unchanged"
                        }
                        .to_string(),
                        volume: 0.0,
                        muted: false,
                        show_bar: false,
                        icon_base64: None,
                        kind: "info".to_string(),
                        timestamp_ms: SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0),
                    };
                    show_osd_overlay(&app, &seq, payload).await;
                }
            }
        }
    });
}

pub async fn show_osd_overlay(app: &AppHandle, osd_seq: &Arc<AtomicU64>, payload: OsdPayload) {
    let ticket = osd_seq.fetch_add(1, Ordering::AcqRel) + 1;
    if let Some(osd) = app.get_webview_window("osd") {
        let _ = osd.set_ignore_cursor_events(true);
        let _ = osd.set_always_on_top(true);
        let _ = app.emit_to("osd", "osd://update", &payload);
        if !osd.is_visible().unwrap_or(false) {
            let _ = osd.show();
        }
        let seq_clone = Arc::clone(osd_seq);
        let osd_clone = osd.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            if seq_clone.load(Ordering::Acquire) == ticket {
                let _ = osd_clone.hide();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_binding() -> HotkeyBinding {
        HotkeyBinding {
            id: "synthetic".into(), modifiers: 1, vk: 65, shortcut_label: "Alt+A".into(),
            action: HotkeyAction::ToggleMicMute, enabled: true, registration_error: None,
        }
    }

    #[test]
    fn registration_requires_matching_generation_and_definition() {
        let binding = synthetic_binding();
        let report = RegistrationReport {
            generation: 4, bindings: vec![binding.clone()],
            errors: HashMap::from([(binding.id.clone(), None)]),
        };
        let pending = Some(REGISTRATION_PENDING.to_string());
        assert_eq!(report.errors_for(5, std::slice::from_ref(&binding))[&binding.id], pending);
        let mut edited = binding.clone();
        edited.vk += 1;
        assert_eq!(report.errors_for(4, &[edited])[&binding.id], pending);
        let mut changed_action = binding.clone();
        changed_action.action = HotkeyAction::ActiveWindowMute;
        assert_eq!(report.errors_for(4, &[changed_action])[&binding.id], pending);
        assert_eq!(report.errors_for(4, std::slice::from_ref(&binding))[&binding.id], None);
    }

    #[test]
    fn missing_ack_is_pending_but_actual_os_rejection_is_preserved() {
        let binding = synthetic_binding();
        let mut report = RegistrationReport {
            generation: 2, bindings: vec![binding.clone()], errors: HashMap::new(),
        };
        assert_eq!(report.errors_for(2, std::slice::from_ref(&binding))[&binding.id], Some(REGISTRATION_PENDING.to_string()));
        report.errors.insert(binding.id.clone(), Some("OS rejection".into()));
        assert_eq!(report.errors_for(2, std::slice::from_ref(&binding))[&binding.id].as_deref(), Some("OS rejection"));
        let mut disabled = binding;
        disabled.enabled = false;
        assert_eq!(report.errors_for(3, std::slice::from_ref(&disabled))[&disabled.id], None);
    }

    #[test]
    fn win32_modifier_mask_builds_correctly() {
        let mods = build_win32_modifiers(1 | 2, true);
        assert_eq!(mods.0, MOD_ALT.0 | MOD_CONTROL.0 | MOD_NOREPEAT.0);

        let repeat_mods = build_win32_modifiers(4 | 8, false);
        assert_eq!(repeat_mods.0, MOD_SHIFT.0 | MOD_WIN.0);
    }
}
