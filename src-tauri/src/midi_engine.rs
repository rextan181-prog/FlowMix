#[cfg(feature="midi-surface-v2")]
#[path="midi_surface.rs"]
pub(crate) mod surface;
use crate::audio_engine::AudioHandle;
use crate::hotkeys::show_osd_overlay;
use crate::models::{
    AppConfig, MidiAction, MidiActivityEvent, MidiDeviceInfo, MidiKind, OsdPayload,
};
use crate::profiles::ProfileStore;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use windows::Win32::Media::Audio::{
    midiInClose, midiInGetDevCapsW, midiInGetNumDevs, midiInOpen, midiInReset, midiInStart,
    midiInStop, CALLBACK_FUNCTION, HMIDIIN, MIDIINCAPSW,
};
use windows::Win32::Media::MM_MIM_DATA;
#[cfg(feature="midi-surface-v2")]
use windows::Win32::Media::MM_MIM_CLOSE;

#[derive(Debug, Clone)]
pub struct DecodedMidi {
    pub device_name: String,
    pub channel: u8,
    pub kind: MidiKind,
    pub number: u8,
    pub value: u8,
}

#[derive(Debug, Clone)]
struct RawMidiMsg {
    #[cfg(feature="midi-surface-v2")]
    received_at: Instant,
    device_name: String,
    packed: usize,
}

pub fn decode_midi_short_msg(device_name: String, packed: usize) -> Option<DecodedMidi> {
    let status = (packed & 0xFF) as u8;
    if status >= 0xF0 {
        // Ignore MIDI clock / active sensing / sysex realtime status bytes
        return None;
    }
    let data1 = ((packed >> 8) & 0x7F) as u8;
    let data2 = ((packed >> 16) & 0x7F) as u8;
    let msg_type = status & 0xF0;
    let channel = (status & 0x0F) + 1;

    match msg_type {
        0xB0 => Some(DecodedMidi {
            device_name,
            channel,
            kind: MidiKind::Cc,
            number: data1,
            value: data2,
        }),
        0x90 => Some(DecodedMidi {
            device_name,
            channel,
            kind: MidiKind::Note,
            number: data1,
            value: data2,
        }),
        0x80 => Some(DecodedMidi {
            device_name,
            channel,
            kind: MidiKind::Note,
            number: data1,
            value: 0,
        }),
        _ => None,
    }
}

pub fn midi_cc_to_unit_volume(value: u8) -> f32 {
    (value.min(127) as f32) / 127.0
}

pub fn list_midi_input_devices() -> Vec<MidiDeviceInfo> {
    let count = unsafe { midiInGetNumDevs() };
    let mut devices = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let mut caps = MIDIINCAPSW::default();
        let res = unsafe {
            midiInGetDevCapsW(
                idx as usize,
                &mut caps,
                std::mem::size_of::<MIDIINCAPSW>() as u32,
            )
        };
        if res == 0 {
            let pname = caps.szPname;
            let len = pname
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(pname.len());
            let name = String::from_utf16_lossy(&pname[..len])
                .trim()
                .to_string();
            devices.push(MidiDeviceInfo {
                id: idx,
                name: if name.is_empty() {
                    format!("MIDI Input #{idx}")
                } else {
                    name
                },
            });
        }
    }
    devices
}

struct MidiCallbackCtx {
    #[cfg(feature="midi-surface-v2")]
    closed: Arc<AtomicBool>,
    tx: SyncSender<RawMidiMsg>,
    device_name: String,
}

struct OpenMidiDevice {
    #[cfg(feature="midi-surface-v2")]
    closed: Arc<AtomicBool>,
    handle: HMIDIIN,
    ctx_ptr: *mut MidiCallbackCtx,
}

impl OpenMidiDevice {
    fn open(dev: &MidiDeviceInfo, tx: &SyncSender<RawMidiMsg>) -> Option<Self> {
        #[cfg(feature="midi-surface-v2")]
        let closed=Arc::new(AtomicBool::new(false));
        let ctx = Box::new(MidiCallbackCtx {
            #[cfg(feature="midi-surface-v2")]
            closed: closed.clone(),
            tx: tx.clone(),
            device_name: dev.name.clone(),
        });
        let ctx_ptr = Box::into_raw(ctx);
        let mut handle = HMIDIIN::default();

        let open_res = unsafe {
            midiInOpen(
                &mut handle,
                dev.id,
                Some(midi_in_proc as *const () as usize),
                Some(ctx_ptr as usize),
                CALLBACK_FUNCTION,
            )
        };
        if open_res != 0 || handle.is_invalid() {
            unsafe {
                drop(Box::from_raw(ctx_ptr));
            }
            return None;
        }

        if unsafe { midiInStart(handle) } != 0 {
            unsafe {
                let _ = midiInReset(handle);
                // A failed close may still own the callback context. Do not free it early.
                if midiInClose(handle)==0 {drop(Box::from_raw(ctx_ptr));}
            }
            return None;
        }

        Some(Self { handle, ctx_ptr,
            #[cfg(feature="midi-surface-v2")]
            closed,
        })
    }
}

impl Drop for OpenMidiDevice {
    fn drop(&mut self) {
        unsafe {
            let _ = midiInStop(self.handle);
            let _ = midiInReset(self.handle);
            if midiInClose(self.handle)==0 && !self.ctx_ptr.is_null() {
                drop(Box::from_raw(self.ctx_ptr));
            }
        }
    }
}

/// Strictly non-blocking OS callback: forwards raw 3-byte MIDI word into bounded mpsc channel.
unsafe extern "system" fn midi_in_proc(
    _hmi: HMIDIIN,
    w_msg: u32,
    dw_instance: usize,
    dw_param1: usize,
    _dw_param2: usize,
) {
    if dw_instance==0 {return;}
    let ctx = &*(dw_instance as *const MidiCallbackCtx);
    #[cfg(feature="midi-surface-v2")]
    if w_msg==MM_MIM_CLOSE {ctx.closed.store(true,Ordering::Release);return;}
    if w_msg!=MM_MIM_DATA {return;}
    let _ = ctx.tx.try_send(RawMidiMsg {
        #[cfg(feature="midi-surface-v2")]
        received_at: Instant::now(),
        device_name: ctx.device_name.clone(),
        packed: dw_param1,
    });
}

#[derive(Clone)]
pub struct MidiHandle {
    #[cfg(feature="midi-surface-v2")]
    pub(crate) surface:surface::Control,
    stop_flag: Arc<AtomicBool>,
    learn_active: Arc<AtomicBool>,
    reload_flag: Arc<AtomicBool>,
    sim_tx: SyncSender<RawMidiMsg>,
    thread: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl MidiHandle {
    pub fn reload_devices(&self) {
        self.reload_flag.store(true, Ordering::Release);
    }

    pub fn set_learn_mode(&self, active: bool) {
        self.learn_active.store(active, Ordering::Release);
    }

    pub fn simulate_message(&self, kind: MidiKind, channel: u8, number: u8, value: u8) {
        let status_prefix: usize = match kind {
            MidiKind::Cc => 0xB0,
            MidiKind::Note => 0x90,
        };
        let ch = (channel.clamp(1, 16) - 1) as usize;
        let status = status_prefix | ch;
        let d1 = (number.min(127) as usize) << 8;
        let d2 = (value.min(127) as usize) << 16;
        let _ = self.sim_tx.try_send(RawMidiMsg {
            #[cfg(feature="midi-surface-v2")]
            received_at: Instant::now(),
            device_name: "Virtual MIDI Controller".to_string(),
            packed: status | d1 | d2,
        });
    }

    pub fn shutdown(&self) {
        #[cfg(feature="midi-surface-v2")]
        let _=self.surface.configure(None);
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.thread.lock().take() {
            let _ = handle.join();
        }
    }
}

pub fn spawn_midi_engine(
    app: AppHandle,
    audio: AudioHandle,
    store: Arc<Mutex<ProfileStore>>,
    shared_config: Arc<Mutex<AppConfig>>,
    osd_seq: Arc<AtomicU64>,
) -> Result<MidiHandle, String> {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let learn_active = Arc::new(AtomicBool::new(false));
    let reload_flag = Arc::new(AtomicBool::new(true));
    let (raw_tx, raw_rx) = mpsc::sync_channel::<RawMidiMsg>(256);

    #[cfg(feature="midi-surface-v2")]
    let surface_control=surface::Control::default();
    #[cfg(feature="midi-surface-v2")]
    let worker_control=surface_control.clone();
    let handle_tx = raw_tx.clone();
    let stop_clone = Arc::clone(&stop_flag);
    let learn_clone = Arc::clone(&learn_active);
    let reload_clone = Arc::clone(&reload_flag);

    let join = thread::Builder::new()
        .name("flowmix-midi".to_string())
        .spawn(move || {
            let mut open_devices: Vec<OpenMidiDevice> = Vec::new();
            let mut last_dev_sig = String::new();
            let mut last_scan = Instant::now() - Duration::from_secs(10);
            let mut button_latches: HashMap<(String, u8, MidiKind, u8), bool> = HashMap::new();
            let mut last_ui_emit = Instant::now() - Duration::from_secs(1);

            #[cfg(feature="midi-surface-v2")]
            let mut runner=surface::Runner::new(worker_control);
            while !stop_clone.load(Ordering::Acquire) {
                let midi_enabled = shared_config.lock().midi.enabled;

                #[cfg(feature="midi-surface-v2")]
                if runner.selected() {
                    open_devices.clear();last_dev_sig.clear();button_latches.clear();
                    while raw_rx.try_recv().is_ok() {}
                    learn_clone.store(false,Ordering::Release);
                    runner.step(&audio,midi_enabled);
                    reload_clone.store(true,Ordering::Release);
                    continue;
                } else if runner.release() {
                    while raw_rx.try_recv().is_ok() {}
                }
                if !midi_enabled {
                    if !open_devices.is_empty() {
                        open_devices.clear();
                        last_dev_sig.clear();
                    }
                } else if reload_clone.swap(false, Ordering::AcqRel)
                    || last_scan.elapsed() >= Duration::from_secs(2)
                {
                    last_scan = Instant::now();
                    let list = list_midi_input_devices();
                    let sig: String = list.iter().map(|d| format!("{}:{}|", d.id, d.name)).collect();
                    if sig != last_dev_sig {
                        open_devices.clear();
                        button_latches.clear();
                        for dev in &list {
                            if let Some(opened) = OpenMidiDevice::open(dev, &raw_tx) {
                                open_devices.push(opened);
                            }
                        }
                        last_dev_sig = sig;
                        let _ = app.emit("midi://devices", &list);
                    }
                }

                // Drain queue cleanly, keeping only the latest CC value per (device, ch, cc)
                let mut pending_cc: HashMap<(String, u8, u8), DecodedMidi> = HashMap::new();
                let mut ordered_events: Vec<DecodedMidi> = Vec::new();

                if let Ok(first) = raw_rx.recv_timeout(Duration::from_millis(20)) {
                    if let Some(decoded) = decode_midi_short_msg(first.device_name, first.packed) {
                        match decoded.kind {
                            MidiKind::Cc => {
                                pending_cc.insert(
                                    (decoded.device_name.clone(), decoded.channel, decoded.number),
                                    decoded,
                                );
                            }
                            MidiKind::Note => ordered_events.push(decoded),
                        }
                    }
                    while let Ok(more) = raw_rx.try_recv() {
                        if let Some(decoded) = decode_midi_short_msg(more.device_name, more.packed) {
                            match decoded.kind {
                                MidiKind::Cc => {
                                    pending_cc.insert(
                                        (decoded.device_name.clone(), decoded.channel, decoded.number),
                                        decoded,
                                    );
                                }
                                MidiKind::Note => ordered_events.push(decoded),
                            }
                        }
                    }
                }

                for (_, cc_ev) in pending_cc {
                    ordered_events.push(cc_ev);
                }

                if ordered_events.is_empty() {
                    continue;
                }

                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);

                let mut learned_in_this_batch=false;
                for ev in ordered_events {
                    if learned_in_this_batch {continue;}
                    #[cfg(feature="midi-surface-v2")]
                    if runner.selected() { break; }
                    let activity = MidiActivityEvent {
                        device_name: ev.device_name.clone(),
                        channel: ev.channel,
                        kind: ev.kind,
                        number: ev.number,
                        value: ev.value,
                        timestamp_ms: now_ms,
                    };

                    if learn_clone.load(Ordering::Acquire) {
                        let should_capture = match ev.kind {
                            MidiKind::Cc => true,
                            MidiKind::Note => ev.value > 0,
                        };
                        if should_capture {
                            learn_clone.store(false, Ordering::Release);
                            learned_in_this_batch=true;
                            // Repeated Note On while a learned pad is held is not a new press.
                            if ev.kind==MidiKind::Note && ev.value>0 {button_latches.insert((ev.device_name.clone(),ev.channel,ev.kind,ev.number),true);}
                            let _ = app.emit("midi://learned", &activity);
                        }
                        // Learn is a capture operation, never an action on an existing binding.
                        continue;
                    }

                    if ev.kind == MidiKind::Note || last_ui_emit.elapsed() >= Duration::from_millis(28) {
                        last_ui_emit = Instant::now();
                        let _ = app.emit("midi://activity", &activity);
                    }

                    let cfg_snapshot = shared_config.lock().midi.clone();
                    if !cfg_snapshot.enabled {
                        continue;
                    }

                    for binding in cfg_snapshot.bindings.into_iter().filter(|b| b.enabled) {
                        if let Some(ref dev_filter) = binding.device_name {
                            if !dev_filter.is_empty()
                                && ev.device_name != *dev_filter
                                && ev.device_name != "Virtual MIDI Controller"
                            {
                                continue;
                            }
                        }
                        if binding.channel != 0 && binding.channel != ev.channel {
                            continue;
                        }
                        if binding.kind != ev.kind || binding.number != ev.number {
                            continue;
                        }

                        dispatch_midi_binding(
                            &app,
                            &audio,
                            &store,
                            &shared_config,
                            &osd_seq,
                            &mut button_latches,
                            &ev,
                            binding.action,
                        );
                    }
                }
            }
        })
        .map_err(|e| format!("Failed to spawn MIDI thread: {e}"))?;

    Ok(MidiHandle {
        #[cfg(feature="midi-surface-v2")]
        surface:surface_control,
        stop_flag,
        learn_active,
        reload_flag,
        sim_tx: handle_tx,
        thread: Arc::new(Mutex::new(Some(join))),
    })
}

#[allow(clippy::too_many_arguments)]
fn dispatch_midi_binding(
    app: &AppHandle,
    audio: &AudioHandle,
    _store: &Arc<Mutex<ProfileStore>>,
    _shared_config: &Arc<Mutex<AppConfig>>,
    osd_seq: &Arc<AtomicU64>,
    latches: &mut HashMap<(String, u8, MidiKind, u8), bool>,
    ev: &DecodedMidi,
    action: MidiAction,
) {
    let unit_vol = midi_cc_to_unit_volume(ev.value);
    let latch_key = (ev.device_name.clone(), ev.channel, ev.kind, ev.number);
    let is_pressed = match ev.kind {MidiKind::Note=>ev.value>0,MidiKind::Cc=>ev.value>=64};
    let was_pressed = latches.get(&latch_key).copied().unwrap_or(false);

    match action {
        MidiAction::MasterVolume => {
            let a = audio.clone();
            tauri::async_runtime::spawn(async move {
                let _ = a.set_master_volume(unit_vol).await;
            });
        }
        MidiAction::AppVolume { app_key, .. } => {
            let a = audio.clone();
            tauri::async_runtime::spawn(async move {
                let _ = a.set_app_volume(app_key, unit_vol).await;
            });
        }
        MidiAction::ActiveWindowVolume => {
            let a = audio.clone();
            tauri::async_runtime::spawn(async move {
                let _ = a.set_active_window_volume(unit_vol).await;
            });
        }
        MidiAction::MuteApp { app_key, .. } => {
            latches.insert(latch_key, is_pressed);
            if is_pressed && !was_pressed {
                let app_c = app.clone();
                let a = audio.clone();
                let seq = Arc::clone(osd_seq);
                tauri::async_runtime::spawn(async move {
                    if let Ok(payload) = a.hotkey_mute_app(app_key).await {
                        show_osd_overlay(&app_c, &seq, payload).await;
                    }
                });
            }
        }
        MidiAction::ToggleMicMute => {
            latches.insert(latch_key, is_pressed);
            if is_pressed && !was_pressed {
                let app_c = app.clone();
                let a = audio.clone();
                let seq = Arc::clone(osd_seq);
                tauri::async_runtime::spawn(async move {
                    if let Ok(payload) = a.hotkey_toggle_mic_mute().await {
                        show_osd_overlay(&app_c, &seq, payload).await;
                    }
                });
            }
        }
        MidiAction::ApplyProfile { profile_id } => {
            latches.insert(latch_key, is_pressed);
            if is_pressed && !was_pressed {
                let app_c = app.clone();
                let seq = Arc::clone(osd_seq);
                tauri::async_runtime::spawn(async move {
                    match crate::profile_switch::manual_from_app(&app_c, &profile_id).await {
                        Ok((snap, cfg)) => {
                            let name = cfg.profiles.iter().find(|p| p.id == profile_id)
                                .map(|p| p.name.as_str()).unwrap_or(profile_id.as_str());
                            let osd = OsdPayload {
                                title: format!("MIDI Profile: {name}"),
                                subtitle: format!("MASTER {}%", (snap.master_volume * 100.0).round() as i32),
                                volume: snap.master_volume, muted: snap.master_muted,
                                show_bar: false, icon_base64: None, kind: "profile".to_string(),
                                timestamp_ms: SystemTime::now().duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_millis() as u64).unwrap_or(0),
                            };
                            show_osd_overlay(&app_c, &seq, osd).await;
                        }
                        Err(e) => tracing::warn!("MIDI profile switch failed: {e}"),
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_midi_cc_and_note_short_messages() {
        // Channel 2 (0xB1), CC #7, Value 100
        let cc_word: usize = 0xB1 | (7 << 8) | (100 << 16);
        let decoded = decode_midi_short_msg("nanoKONTROL2".to_string(), cc_word).expect("cc");
        assert_eq!(decoded.channel, 2);
        assert_eq!(decoded.kind, MidiKind::Cc);
        assert_eq!(decoded.number, 7);
        assert_eq!(decoded.value, 100);

        // Channel 1 Note On (0x90), Note #36, Velocity 127
        let note_word: usize = 0x90 | (36 << 8) | (127 << 16);
        let note = decode_midi_short_msg("LPD8".to_string(), note_word).expect("note");
        assert_eq!(note.channel, 1);
        assert_eq!(note.kind, MidiKind::Note);
        assert_eq!(note.number, 36);
        assert_eq!(note.value, 127);

        // Timing clock realtime byte ignored
        assert!(decode_midi_short_msg("Dev".to_string(), 0xF8).is_none());
    }

    #[test]
    fn midi_cc_volume_scaling_maps_0_and_127_bounds() {
        assert_eq!(midi_cc_to_unit_volume(0), 0.0);
        assert_eq!(midi_cc_to_unit_volume(127), 1.0);
        assert!((midi_cc_to_unit_volume(64) - 0.5039).abs() < 0.01);
    }
}
