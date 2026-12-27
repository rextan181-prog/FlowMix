mod session_meter;
mod attenuation_recovery;
mod process_peak;
mod profile_routes;
mod profile_route_io;
mod output_restore;
mod default_role_tx;
mod snapshot_state;
#[cfg(feature="midi-surface-v2")]
mod surface_io;
pub use profile_route_io::{ProfileRouteMode, ProfileRouteStatus};
use session_meter::{session_pid, ProcessSource, SessionMeter, SessionPeaks};
use crate::ducking_engine::{DuckingEngine, UiDuckHoldSource};
use crate::icon_extractor::{
    build_pid_exe_map, canonical_app_identity, extract_exe_from_session_instance,
    get_process_image_path, is_background_service_exe, IconCache,
};
use crate::models::{
    AppChannelGroup, AppMeterState, AppMeterStatus, AudioDevice, AudioProfile, AudioSessionItem, AudioSnapshot, DeviceFlow,
    DuckingConfig, MeterFrame, OsdPayload, PeakGuardConfig, PinnedAppConfig,
};
use crate::peak_guard::PeakGuardEngine;
use crate::volume_journal::{JournalWriter, VolumeJournal};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::Emitter;
use tokio::sync::{mpsc, oneshot};
use windows::core::{implement, Interface, BOOL, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, PKEY_AudioEngine_DeviceFormat,
    AudioSessionStateActive,
    AudioSessionStateExpired, AudioSessionStateInactive, EDataFlow, ERole, IAudioClient,
    IAudioSessionControl2, IAudioSessionManager2, IChannelAudioVolume, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, ISimpleAudioVolume,
    MMDeviceEnumerator, DEVICE_STATE, DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::{
    RoGetActivationFactory, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetForegroundWindow, GetWindowThreadProcessId,
};

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const CLSID_POLICY_CONFIG_VISTA_CLIENT: GUID =
    GUID::from_u128(0x294935ce_f637_4e7c_a41b_ab255460b862);
const DEVINTERFACE_AUDIO_RENDER_GUID: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";
/// Error returned by the active-window hotkeys when the foreground app plays no audio.
/// Hash of the device list, formats and default/communications ids; changes on plug/unplug,
/// Bluetooth profile switches and default-device changes. Read by Audio Doctor's watcher.
pub static DEVICE_SIGNATURE: AtomicU64 = AtomicU64::new(0);

pub const NO_FOREGROUND_SESSION: &str = "Foreground window has no audio session";
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// Perceptual volume curve (`scalar = ui^2`) giving fine resolution in the `0–30%` range
/// for linear `ISimpleAudioVolume` controls.
#[inline]
pub fn ui_to_linear(ui: f32) -> f32 {
    let c = ui.clamp(0.0, 1.0);
    c * c
}

#[inline]
pub fn linear_to_ui(lin: f32) -> f32 {
    lin.clamp(0.0, 1.0).sqrt()
}

/// Converts normalized stereo balance (`-1.0` full Left, `0.0` Center, `+1.0` full Right)
/// into per-channel `[left, right]` WASAPI linear multipliers in `0.0..=1.0`.
#[inline]
pub fn balance_to_stereo_gains(balance: f32) -> [f32; 2] {
    let b = balance.clamp(-1.0, 1.0);
    if b.abs() < 0.035 {
        [1.0, 1.0]
    } else if b < 0.0 {
        [1.0, (1.0 + b).clamp(0.0, 1.0)]
    } else {
        [(1.0 - b).clamp(0.0, 1.0), 1.0]
    }
}

/// Inverse of `balance_to_stereo_gains` for reading or verifying stereo balance.
#[cfg(test)]
#[inline]
pub fn stereo_gains_to_balance(left: f32, right: f32) -> f32 {
    let l = left.clamp(0.0, 1.0);
    let r = right.clamp(0.0, 1.0);
    let peak = l.max(r);
    if peak <= 1e-4 {
        return 0.0;
    }
    let val = ((r / peak) - (l / peak)).clamp(-1.0, 1.0);
    if val.abs() < 0.035 {
        0.0
    } else {
        val
    }
}

/// Computes new target volumes for unlocked peers in the same DCA/VCA link group.
pub fn compute_dca_peer_volumes(
    prev_leader_vol: f32,
    new_leader_vol: f32,
    peers: &[(String, f32)],
) -> Vec<(String, f32)> {
    let delta = new_leader_vol.clamp(0.0, 1.0) - prev_leader_vol.clamp(0.0, 1.0);
    peers
        .iter()
        .map(|(k, v)| (k.clone(), (*v + delta).clamp(0.0, 1.0)))
        .collect()
}

fn apply_balance_to_iface(iface: &IChannelAudioVolume, balance: f32) -> Result<(), String> {
    let count = unsafe { iface.GetChannelCount() }.unwrap_or(0) as usize;
    if count < 2 {
        return Ok(());
    }
    let [left, right] = balance_to_stereo_gains(balance);
    let mut gains = vec![1.0f32; count];
    gains[0] = left;
    gains[1] = right;
    if count == 4 {
        gains[2] = left;
        gains[3] = right;
    } else if count >= 6 {
        gains[4] = left;
        gains[5] = right;
        if count >= 8 {
            gains[6] = left;
            gains[7] = right;
        }
    }
    unsafe { iface.SetAllVolumes(&gains, std::ptr::null()) }
        .map_err(|e| format!("IChannelAudioVolume::SetAllVolumes failed: {e}"))
}

#[derive(Debug, Clone)]
pub struct SleepFadeState {
    pub wait_duration: Duration,
    pub fade_duration: Duration,
    pub elapsed: Duration,
    pub fading_started: bool,
    pub start_master: f32,
}

impl SleepFadeState {
    pub fn new(delay_seconds: u32, start_master: f32) -> Self {
        Self {
            wait_duration: Duration::from_secs(delay_seconds as u64),
            fade_duration: Duration::from_secs(8),
            elapsed: Duration::ZERO,
            fading_started: delay_seconds == 0,
            start_master: start_master.clamp(0.0, 1.0),
        }
    }

    pub fn remaining_seconds(&self) -> u32 {
        let total = self.wait_duration + self.fade_duration;
        total
            .saturating_sub(self.elapsed)
            .as_secs_f32()
            .ceil()
            .max(0.0) as u32
    }

    /// Advances timer by `dt`; returns `Some((target_master_vol, mute_when_done))` when inside ramp.
    pub fn advance(&mut self, dt: Duration, current_master: f32) -> Option<(f32, bool)> {
        self.elapsed += dt;
        if self.elapsed < self.wait_duration {
            return None;
        }
        if !self.fading_started {
            self.fading_started = true;
            self.start_master = current_master.clamp(0.0, 1.0);
        }
        let fade_elapsed = self.elapsed - self.wait_duration;
        let t = if self.fade_duration.is_zero() {
            1.0
        } else {
            (fade_elapsed.as_secs_f32() / self.fade_duration.as_secs_f32()).clamp(0.0, 1.0)
        };
        let smooth = t * t * (3.0 - 2.0 * t);
        let next_vol = self.start_master * (1.0 - smooth);
        Some((next_vol.clamp(0.0, 1.0), t >= 1.0))
    }
}

mod policy_com {
    #![allow(non_snake_case)]
    use std::ffi::c_void;
    use windows::core::{interface, HRESULT, HSTRING, PCWSTR};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{EDataFlow, ERole};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

    /// Undocumented Windows `IPolicyConfig` COM interface (`{f8679f50-850a-41cf-9c72-430f290290c8}`).
    /// All 10 methods preceding `SetDefaultEndpoint` are declared in exact vtable order so
    /// `SetDefaultEndpoint` occupies slot 11 after `IUnknown`.
    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn GetMixFormat(&self, psz_device_name: PCWSTR, pp_format: *mut *mut c_void) -> HRESULT;
        fn GetDeviceFormat(
            &self,
            psz_device_name: PCWSTR,
            b_default: i32,
            pp_format: *mut *mut c_void,
        ) -> HRESULT;
        fn ResetDeviceFormat(&self, psz_device_name: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(
            &self,
            psz_device_name: PCWSTR,
            p_endpoint_format: *mut c_void,
            mix_format: *mut c_void,
        ) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            psz_device_name: PCWSTR,
            b_default: i32,
            pmft_default_period: *mut i64,
            pmft_minimum_period: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, psz_device_name: PCWSTR, pmft_period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, psz_device_name: PCWSTR, p_mode: *mut c_void) -> HRESULT;
        fn SetShareMode(&self, psz_device_name: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            psz_device_name: PCWSTR,
            b_fx_store: i32,
            key: *const PROPERTYKEY,
            pv: *mut PROPVARIANT,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            psz_device_name: PCWSTR,
            b_fx_store: i32,
            key: *const PROPERTYKEY,
            pv: *mut PROPVARIANT,
        ) -> HRESULT;
        fn SetDefaultEndpoint(&self, wsz_device_id: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, psz_device_name: PCWSTR, b_visible: i32) -> HRESULT;
    }

    #[interface("568b9108-44bf-40b4-9006-86afe5b5a620")]
    pub unsafe trait IPolicyConfigVista: windows::core::IUnknown {
        fn GetMixFormat(&self, psz_device_name: PCWSTR, pp_format: *mut *mut c_void) -> HRESULT;
        fn GetDeviceFormat(
            &self,
            psz_device_name: PCWSTR,
            b_default: i32,
            pp_format: *mut *mut c_void,
        ) -> HRESULT;
        fn SetDeviceFormat(
            &self,
            psz_device_name: PCWSTR,
            p_endpoint_format: *mut c_void,
            mix_format: *mut c_void,
        ) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            psz_device_name: PCWSTR,
            b_default: i32,
            pmft_default_period: *mut i64,
            pmft_minimum_period: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, psz_device_name: PCWSTR, pmft_period: *mut i64) -> HRESULT;
        fn GetShareMode(&self, psz_device_name: PCWSTR, p_mode: *mut c_void) -> HRESULT;
        fn SetShareMode(&self, psz_device_name: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            psz_device_name: PCWSTR,
            b_fx_store: i32,
            key: *const PROPERTYKEY,
            pv: *mut PROPVARIANT,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            psz_device_name: PCWSTR,
            b_fx_store: i32,
            key: *const PROPERTYKEY,
            pv: *mut PROPVARIANT,
        ) -> HRESULT;
        fn SetDefaultEndpoint(&self, wsz_device_id: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, psz_device_name: PCWSTR, b_visible: i32) -> HRESULT;
    }

    #[interface("ab3d4648-e242-459f-b02f-541c70306324")]
    pub unsafe trait IAudioPolicyConfigFactory21H2: windows::core::IUnknown {
        fn GetIids(&self, iid_count: *mut u32, iids: *mut *mut windows::core::GUID) -> HRESULT;
        fn GetRuntimeClassName(&self, class_name: *mut HSTRING) -> HRESULT;
        fn GetTrustLevel(&self, trust_level: *mut i32) -> HRESULT;
        fn __incomplete_01(&self) -> HRESULT;
        fn __incomplete_02(&self) -> HRESULT;
        fn __incomplete_03(&self) -> HRESULT;
        fn __incomplete_04(&self) -> HRESULT;
        fn __incomplete_05(&self) -> HRESULT;
        fn __incomplete_06(&self) -> HRESULT;
        fn __incomplete_07(&self) -> HRESULT;
        fn __incomplete_08(&self) -> HRESULT;
        fn __incomplete_09(&self) -> HRESULT;
        fn __incomplete_10(&self) -> HRESULT;
        fn __incomplete_11(&self) -> HRESULT;
        fn __incomplete_12(&self) -> HRESULT;
        fn __incomplete_13(&self) -> HRESULT;
        fn __incomplete_14(&self) -> HRESULT;
        fn __incomplete_15(&self) -> HRESULT;
        fn __incomplete_16(&self) -> HRESULT;
        fn __incomplete_17(&self) -> HRESULT;
        fn __incomplete_18(&self) -> HRESULT;
        fn __incomplete_19(&self) -> HRESULT;
        fn SetPersistedDefaultAudioEndpoint(
            &self,
            process_id: u32,
            flow: EDataFlow,
            role: ERole,
            device_id: *mut c_void,
        ) -> HRESULT;
        fn GetPersistedDefaultAudioEndpoint(
            &self,
            process_id: u32,
            flow: EDataFlow,
            role: ERole,
            device_id: *mut HSTRING,
        ) -> HRESULT;
        fn ClearAllPersistedApplicationDefaultEndpoints(&self) -> HRESULT;
    }

    pub fn set_default_endpoint(pcwstr: PCWSTR, role: ERole) -> Result<(), String> {
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
        if let Ok(policy) = unsafe {
            CoCreateInstance::<_, IPolicyConfig>(&super::CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
        } {
            let hr = unsafe { policy.SetDefaultEndpoint(pcwstr, role) };
            return hr
                .ok()
                .map_err(|e| format!("IPolicyConfig::SetDefaultEndpoint failed: {e}"));
        }

        let policy_vista = unsafe {
            CoCreateInstance::<_, IPolicyConfigVista>(
                &super::CLSID_POLICY_CONFIG_VISTA_CLIENT,
                None,
                CLSCTX_ALL,
            )
        }
        .map_err(|e| format!("Failed to instantiate IPolicyConfig/IPolicyConfigVista: {e}"))?;

        let hr = unsafe { policy_vista.SetDefaultEndpoint(pcwstr, role) };
        hr.ok()
            .map_err(|e| format!("IPolicyConfigVista::SetDefaultEndpoint failed: {e}"))
    }

    pub fn set_persisted_endpoint(
        factory: &IAudioPolicyConfigFactory21H2,
        process_id: u32,
        flow: EDataFlow,
        role: ERole,
        packed_device_id: Option<&str>,
    ) -> Result<(), String> {
        let hs = match packed_device_id {
            Some(s) if !s.is_empty() => HSTRING::from(s),
            _ => HSTRING::new(),
        };
        let raw_hs: *mut c_void = unsafe { *(&hs as *const HSTRING as *const *mut c_void) };
        let hr = unsafe { factory.SetPersistedDefaultAudioEndpoint(process_id, flow, role, raw_hs) };
        drop(hs);
        hr.ok()
            .map_err(|e| format!("SetPersistedDefaultAudioEndpoint failed: {e}"))
    }

    pub fn get_persisted_endpoint(
        factory: &IAudioPolicyConfigFactory21H2,
        process_id: u32,
        flow: EDataFlow,
        role: ERole,
    ) -> Result<Option<String>, String> {
        let mut out = HSTRING::new();
        let hr =
            unsafe { factory.GetPersistedDefaultAudioEndpoint(process_id, flow, role, &mut out) };
        hr.ok().map_err(|e| format!("GetPersistedDefaultAudioEndpoint failed: {e}"))?;
        Ok((!out.is_empty()).then(|| out.to_string_lossy()))
    }
}

use policy_com::IAudioPolicyConfigFactory21H2;

struct AudioPolicyRouter {
    factory: Option<IAudioPolicyConfigFactory21H2>,
}

impl AudioPolicyRouter {
    fn try_init() -> Self {
        let class_id = HSTRING::from("Windows.Media.Internal.AudioPolicyConfig");
        let factory = unsafe {
            RoGetActivationFactory::<windows::core::IInspectable>(&class_id)
                .ok()
                .and_then(|insp| insp.cast::<IAudioPolicyConfigFactory21H2>().ok())
        };
        Self { factory }
    }

    fn is_supported(&self) -> bool {
        self.factory.is_some()
    }

    fn get_app_render_endpoint(&self, pid: u32) -> Option<String> {
        let factory = self.factory.as_ref()?;
        let raw = policy_com::get_persisted_endpoint(factory, pid, eRender, eConsole).ok()??;
        extract_mmdevice_id(&raw)
    }
}

fn extract_mmdevice_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_prefix) = trimmed.split("SWD#MMDEVAPI#").nth(1) {
        let id = after_prefix.split('#').next().unwrap_or("").trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    if trimmed.starts_with('{') {
        return Some(trimmed.to_string());
    }
    None
}

#[implement(IMMNotificationClient)]
struct EndpointNotifier {
    dirty: Arc<AtomicBool>,
    worker_thread: Thread,
}

impl IMMNotificationClient_Impl for EndpointNotifier_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        self.worker_thread.unpark();
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        self.worker_thread.unpark();
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        self.worker_thread.unpark();
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        _flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        self.worker_thread.unpark();
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        // Bluetooth / USB endpoints fire property changes constantly (battery, jack info, ...).
        // Only a format or name change affects what FlowMix shows; anything else would force a
        // full endpoint reconnect several times a second.
        let same = |k: &PROPERTYKEY| k.fmtid == key.fmtid && k.pid == key.pid;
        if same(&PKEY_AudioEngine_DeviceFormat) || same(&PKEY_Device_FriendlyName) {
            self.dirty.store(true, Ordering::Release);
            self.worker_thread.unpark();
        }
        Ok(())
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ComHealthReport {
    pub thread_name: String,
    pub thread_id: u32,
    pub apartment: String,
    pub enumerator_ready: bool,
    pub default_render_found: bool,
    pub per_app_routing_supported: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioProbeReport {
    pub health: ComHealthReport,
    pub snapshot: AudioSnapshot,
    pub sample_meters: MeterFrame,
}

pub enum AudioCommand {
    #[cfg(feature="local-control-v1")]
    LocalAppWrite { action: flowmix_local_control::Command, resp: oneshot::Sender<flowmix_local_control::Result<()>> },
    #[cfg(feature="midi-surface-v2")]
    MidiSurfaceIo { request: crate::midi_engine::surface::AudioRequest, resp: oneshot::Sender<Result<crate::midi_engine::surface::Readings,String>> },
    PingComMta {
        resp: oneshot::Sender<Result<ComHealthReport, String>>,
    },
    GetSnapshot {
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    GetDefaultOutput {
        resp: oneshot::Sender<Option<String>>,
    },
    GetCommunicationsInput {
        resp: oneshot::Sender<Option<String>>,
    },
    SetCommunicationsInput {
        expected_id: String,
        device_id: String,
        resp: oneshot::Sender<Result<(), String>>,
    },
    ProbeAudio {
        resp: oneshot::Sender<Result<AudioProbeReport, String>>,
    },
    SetDefaultDevice {
        device_id: String,
        flow: DeviceFlow,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetAppOutputDevice {
        app_key: String,
        device_id: Option<String>,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetProfileRoutes {
        routes: Vec<(String, Option<String>)>,
        mode: ProfileRouteMode,
        resp: oneshot::Sender<Result<(), String>>,
    },
    GetProfileRouteStatus {
        resp: oneshot::Sender<Vec<ProfileRouteStatus>>,
    },
    RestoreTemporaryRoutesForShutdown {
        resp: oneshot::Sender<Vec<ProfileRouteStatus>>,
    },
    SetMasterVolume {
        volume: f32,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetMasterMute {
        muted: bool,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetInputMute {
        muted: bool,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetDeviceVolume {
        device_id: String,
        flow: DeviceFlow,
        volume: f32,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetDeviceMute {
        device_id: String,
        flow: DeviceFlow,
        muted: bool,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    UnmuteAllApps {
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetAppVolume {
        app_key: String,
        volume: f32,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetSessionVolume {
        session_id: String,
        volume: f32,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetAppMute {
        app_key: String,
        muted: bool,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetSessionMute {
        session_id: String,
        muted: bool,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetAppSolo {
        app_key: String,
        solo: bool,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    TogglePinApp {
        app_key: String,
        pinned: bool,
        resp: oneshot::Sender<Result<(AudioSnapshot, Vec<PinnedAppConfig>), String>>,
    },
    #[allow(dead_code)]
    SetPinnedApps {
        pinned: Vec<PinnedAppConfig>,
        resp: oneshot::Sender<Result<(), String>>,
    },
    GetPinnedApps {
        resp: oneshot::Sender<Vec<PinnedAppConfig>>,
    },
    #[cfg(feature="recovery-v2-native")]
    RefreshRecoveryReview{resp:oneshot::Sender<Result<serde_json::Value,String>>},
    #[cfg(feature="recovery-v2-native")]
    PrepareRecoveryReview{row_id:String,candidate_id:Option<String>,expected_revision:String,resp:oneshot::Sender<Result<serde_json::Value,String>>},
    #[cfg(feature="recovery-v2-native")]
    ConfirmRecoveryReview{ticket_id:String,resp:oneshot::Sender<Result<serde_json::Value,String>>},
    SetDuckingConfig {
        config: DuckingConfig,
        force_context_epoch: bool,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetActiveProfileId {
        profile_id: Option<String>,
        resp: oneshot::Sender<()>,
    },
    ApplyProfile {
        profile: Box<AudioProfile>,
        automatic: bool,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetDisplayPrefs {
        hide_system_apps: bool,
        hidden_app_keys: Vec<String>,
        locked_app_keys: Vec<String>,
        channel_order: Vec<String>,
        dca_groups: HashMap<String, String>,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetPeakGuardConfig {
        config: PeakGuardConfig,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetAutoRestoreOutput {
        enabled: bool,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetSafeNewAppCeiling {
        ceiling: Option<f32>,
        resp: oneshot::Sender<Result<(), String>>,
    },
    SetActiveProfileAppKeys {
        keys: Vec<String>,
        resp: oneshot::Sender<()>,
    },
    SetWindowVisibility {
        main_visible: Option<bool>,
        flyout_visible: Option<bool>,
        hud_visible: Option<bool>,
    },
    HotkeyMuteApp {
        app_key: String,
        resp: oneshot::Sender<Result<OsdPayload, String>>,
    },
    HotkeyActiveWindowMute {
        resp: oneshot::Sender<Result<OsdPayload, String>>,
    },
    HotkeyActiveWindowVolumeDelta {
        delta: f32,
        resp: oneshot::Sender<Result<OsdPayload, String>>,
    },
    SetActiveWindowVolume {
        volume: f32,
        resp: oneshot::Sender<Result<(), String>>,
    },
    HotkeyToggleOutputDevice {
        device_a_id: Option<String>,
        device_b_id: Option<String>,
        resp: oneshot::Sender<Result<OsdPayload, String>>,
    },
    HotkeyToggleMicMute {
        resp: oneshot::Sender<Result<OsdPayload, String>>,
    },
    SetAppBalance {
        app_key: String,
        balance: f32,
        resp: oneshot::Sender<Result<(), String>>,
    },
    ToggleOutputPair {
        device_a_id: Option<String>,
        device_b_id: Option<String>,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetSleepFade {
        delay_seconds: Option<u32>,
        resp: oneshot::Sender<Result<AudioSnapshot, String>>,
    },
    SetManualDuckHold {
        hold: bool,
    },
    SetUiDuckHold {
        source: UiDuckHoldSource,
        hold: bool,
        issued_at: Instant,
    },
    Shutdown {
        resp: oneshot::Sender<()>,
    },
}

/// Runtime-only ducking context ties config DTOs to meter frames. Non-numeric
/// selection changes rotate the epoch; numeric edits keep it but must still be
/// acknowledged by the engine before a persisted config is called confirmed.
struct AppMeterContext {
    generation: u64,
    app_key: String,
    enabled: bool,
    consent: bool,
    duck_mode: String,
    target_app_keys: Vec<String>,
    whitelist_app_keys: Vec<String>,
    numeric: (f32,f32,u64,u64),
    confirmed: bool,
}
impl AppMeterContext {
    fn new(config: &DuckingConfig) -> Self {
        Self { generation: 1, app_key: config.trigger_app_key.clone(), enabled: config.enabled, consent: config.isolated_app_meter,
            duck_mode: config.duck_mode.clone(), target_app_keys: config.target_app_keys.clone(),
            whitelist_app_keys: config.whitelist_app_keys.clone(),
            numeric: Self::numeric(config), confirmed:true }
    }
    fn matches(&self, config: &DuckingConfig) -> bool {
        self.app_key == config.trigger_app_key && self.enabled == config.enabled && self.consent == config.isolated_app_meter
            && self.duck_mode == config.duck_mode && self.target_app_keys == config.target_app_keys
            && self.whitelist_app_keys == config.whitelist_app_keys
    }
    fn numeric(config: &DuckingConfig) -> (f32,f32,u64,u64) {
        (config.threshold,config.duck_level,config.release_hold_ms,config.fade_ms)
    }
    fn matches_confirmed(&self, config: &DuckingConfig) -> bool {
        self.confirmed && self.matches(config) && self.numeric==Self::numeric(config)
    }
    fn invalidate_confirmation(&mut self) {
        // Retain the old selection token solely for an explicit revoke. The
        // confirmed accessor returns None; a successful update rotates the epoch.
        self.confirmed=false;
    }
    fn update(&mut self, config: &DuckingConfig, force: bool) -> bool {
        let changed=force || !self.confirmed || !self.matches(config);
        self.numeric=Self::numeric(config);
        self.confirmed=true;
        if !changed { return false; }
        self.generation = self.generation.saturating_add(1);
        self.app_key.clone_from(&config.trigger_app_key);
        self.enabled = config.enabled;
        self.consent = config.isolated_app_meter;
        self.duck_mode.clone_from(&config.duck_mode);
        self.target_app_keys.clone_from(&config.target_app_keys);
        self.whitelist_app_keys.clone_from(&config.whitelist_app_keys);
        true
    }
}

fn redact_isolated_level(mut frame: MeterFrame) -> MeterFrame {
    if let Some(status) = frame.app_meter_status.take() {
        frame.groups.remove(&status.app_key);
        frame.app_peaks.remove(&status.app_key);
        frame.trigger_peak = 0.0;
    }
    frame
}

#[derive(Clone)]
pub struct AudioHandle {
    tx: mpsc::UnboundedSender<AudioCommand>,
    #[cfg(feature="recovery-v2-native")]
    recovery_review: crate::recovery_runtime::SharedReview,
    worker_thread: Thread,
    latest_meters: Arc<parking_lot::Mutex<MeterFrame>>,
    app_meter_context: Arc<parking_lot::Mutex<AppMeterContext>>,
}

impl AudioHandle {
    #[cfg(feature="midi-surface-v2")]
    pub(crate) async fn midi_surface_io(&self,request:crate::midi_engine::surface::AudioRequest)->Result<crate::midi_engine::surface::Readings,String>{
        let (resp,rx)=oneshot::channel();self.send(AudioCommand::MidiSurfaceIo{request,resp})?;
        rx.await.map_err(|_|"MIDI surface audio channel closed".to_string())?
    }
    #[cfg(feature="recovery-v2-native")]
    pub(crate) fn recovery_review(&self)->serde_json::Value { self.recovery_review.lock().clone() }
    #[cfg(feature="recovery-v2-native")]
    pub(crate) async fn refresh_recovery_review(&self)->Result<serde_json::Value,String>{
        let(resp,rx)=oneshot::channel();self.send(AudioCommand::RefreshRecoveryReview{resp})?;
        rx.await.map_err(|_|"recovery review channel closed".to_string())?
    }
    #[cfg(feature="recovery-v2-native")]
    pub(crate) async fn prepare_recovery_review(&self,row_id:String,candidate_id:Option<String>,expected_revision:String)->Result<serde_json::Value,String>{
        if row_id.len()!=64||!row_id.bytes().all(|b|b.is_ascii_hexdigit())||candidate_id.is_some()||expected_revision.len()>20{return Err("invalid or legacy read-only review selection".into());}
        let(resp,rx)=oneshot::channel();self.send(AudioCommand::PrepareRecoveryReview{row_id,candidate_id,expected_revision,resp})?;
        rx.await.map_err(|_|"recovery review channel closed".to_string())?
    }
    #[cfg(feature="recovery-v2-native")]
    pub(crate) async fn confirm_recovery_review(&self,ticket_id:String)->Result<serde_json::Value,String>{
        if ticket_id.is_empty()||ticket_id.len()>128{return Err("invalid review ticket".into());}
        let(resp,rx)=oneshot::channel();self.send(AudioCommand::ConfirmRecoveryReview{ticket_id,resp})?;
        rx.await.map_err(|_|"recovery review result unconfirmed".to_string())?
    }
    pub(crate) fn recovery_allows_automatic_profile(&self)->bool {
        #[cfg(feature="recovery-v2-native")]
        { !self.recovery_review.lock()["automation_paused"].as_bool().unwrap_or(true) }
        #[cfg(not(feature="recovery-v2-native"))]
        { true }
    }
    /// Used by the optional LAN remote; process-derived levels stay local.
    pub fn get_latest_meters(&self) -> MeterFrame {
        redact_isolated_level(self.latest_meters.lock().clone())
    }
    pub(crate) fn app_meter_config_generation(&self, cfg: &DuckingConfig) -> Option<String> {
        let context = self.app_meter_context.lock();
        context.matches_confirmed(cfg).then(|| context.generation.to_string())
    }
    /// A known selection may always revoke its own consent, even after audio
    /// acknowledgement fails. Never use this accessor for grant or edits.
    pub(crate) fn app_meter_selection_generation_for_revoke(&self, cfg:&DuckingConfig)->Option<String> {
        let context=self.app_meter_context.lock();
        context.matches(cfg).then(||context.generation.to_string())
    }

    pub fn set_manual_duck_hold(&self, hold: bool) {
        let _ = self.send(AudioCommand::SetManualDuckHold { hold });
    }
    pub fn set_ui_manual_duck_hold(&self, source: UiDuckHoldSource, hold: bool) -> Result<(), String> {
        self.send(AudioCommand::SetUiDuckHold { source, hold, issued_at: Instant::now() })
    }
    pub async fn ping_com_mta(&self) -> Result<ComHealthReport, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::PingComMta { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn get_snapshot(&self) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::GetSnapshot { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    /// Read just the Windows render endpoint. No session enumeration or icon transfer
    /// on each EQ drag, and no stale profile device when Windows fell back to speakers.
    pub async fn default_output(&self) -> Result<Option<String>, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::GetDefaultOutput { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())
    }

    pub async fn communications_input(&self) -> Result<Option<String>, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::GetCommunicationsInput { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())
    }

    pub async fn set_communications_input(&self, expected_id: String, device_id: String) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetCommunicationsInput { expected_id, device_id, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn probe_audio(&self) -> Result<AudioProbeReport, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::ProbeAudio { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_default_device(
        &self,
        device_id: String,
        flow: DeviceFlow,
    ) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetDefaultDevice {
            device_id,
            flow,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_app_output_device(
        &self,
        app_key: String,
        device_id: Option<String>,
    ) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetAppOutputDevice {
            app_key,
            device_id,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    /// Register the explicit route plan after a successful profile selection.
    /// Accepted is not proof every app is running or its route was applied.
    pub(crate) async fn set_profile_routes(
        &self, routes: Vec<(String, Option<String>)>, mode: ProfileRouteMode,
    ) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetProfileRoutes { routes, mode, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub(crate) async fn get_profile_route_status(&self) -> Result<Vec<ProfileRouteStatus>, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::GetProfileRouteStatus { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())
    }

    /// Quiesce profile-route automation and attempt only safe temporary restores.
    /// The caller can inspect unresolved restore items before final audio shutdown.
    pub(crate) async fn restore_temporary_routes_for_shutdown(&self) -> Result<Vec<ProfileRouteStatus>, String> {
        let (resp,rx)=oneshot::channel();
        self.send(AudioCommand::RestoreTemporaryRoutesForShutdown {resp})?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())
    }

    pub async fn set_master_volume(&self, volume: f32) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetMasterVolume { volume, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_master_mute(&self, muted: bool) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetMasterMute { muted, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_input_mute(&self, muted: bool) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetInputMute { muted, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    #[cfg(feature="local-control-v1")]
    pub(crate) async fn local_app_write(&self, action:flowmix_local_control::Command)->flowmix_local_control::Result<()> {
        use flowmix_local_control::Failure;
        let (resp,rx)=oneshot::channel();
        self.send(AudioCommand::LocalAppWrite{action,resp}).map_err(|_|Failure::new("not_ready","Audio worker unavailable"))?;
        rx.await.map_err(|_|Failure::new("outcome_unknown","Audio worker stopped before confirmation"))?
    }
    pub async fn set_app_volume(&self, app_key: String, volume: f32) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetAppVolume {
            app_key,
            volume,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_session_volume(&self, session_id: String, volume: f32) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetSessionVolume {
            session_id,
            volume,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_app_mute(&self, app_key: String, muted: bool) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetAppMute {
            app_key,
            muted,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_session_mute(&self, session_id: String, muted: bool) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetSessionMute {
            session_id,
            muted,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_app_solo(&self, app_key: String, solo: bool) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetAppSolo {
            app_key,
            solo,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_app_balance(&self, app_key: String, balance: f32) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetAppBalance {
            app_key,
            balance,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn toggle_output_pair(
        &self,
        device_a_id: Option<String>,
        device_b_id: Option<String>,
    ) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::ToggleOutputPair {
            device_a_id,
            device_b_id,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_sleep_fade(
        &self,
        delay_seconds: Option<u32>,
    ) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetSleepFade {
            delay_seconds,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_device_volume(
        &self,
        device_id: String,
        flow: DeviceFlow,
        volume: f32,
    ) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetDeviceVolume {
            device_id,
            flow,
            volume,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_device_mute(
        &self,
        device_id: String,
        flow: DeviceFlow,
        muted: bool,
    ) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetDeviceMute {
            device_id,
            flow,
            muted,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn unmute_all_apps(&self) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::UnmuteAllApps { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn toggle_pin_app(
        &self,
        app_key: String,
        pinned: bool,
    ) -> Result<(AudioSnapshot, Vec<PinnedAppConfig>), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::TogglePinApp {
            app_key,
            pinned,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    #[allow(dead_code)]
    pub async fn set_pinned_apps(&self, pinned: Vec<PinnedAppConfig>) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetPinnedApps { pinned, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    /// Pinned apps with their live levels. `Err` when the engine is gone, so callers never
    /// overwrite the saved list with an empty one.
    pub async fn get_pinned_apps(&self) -> Result<Vec<PinnedAppConfig>, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::GetPinnedApps { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())
    }

    pub async fn set_ducking_config(&self, config: DuckingConfig) -> Result<(), String> {
        self.set_ducking_config_with_epoch(config,false).await
    }
    /// A complete settings replacement is a new intent even if every
    /// nonnumeric source/target field happens to match the previous values.
    pub(crate) async fn replace_ducking_config(&self, config: DuckingConfig) -> Result<(), String> {
        self.set_ducking_config_with_epoch(config,true).await
    }
    async fn set_ducking_config_with_epoch(&self, config: DuckingConfig, force_context_epoch: bool) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        let result=match self.send(AudioCommand::SetDuckingConfig { config, force_context_epoch, resp }) {
            Ok(())=>rx.await.map_err(|_| "COM MTA channel closed".to_string()).and_then(|result|result),
            Err(error)=>Err(error),
        };
        if result.is_err() { self.app_meter_context.lock().invalidate_confirmation(); }
        result
    }

    pub async fn set_active_profile_id(&self, profile_id: Option<String>) {
        let (resp, rx) = oneshot::channel();
        if self
            .send(AudioCommand::SetActiveProfileId { profile_id, resp })
            .is_ok()
        {
            let _ = rx.await;
        }
    }

    pub async fn apply_profile(&self, profile: AudioProfile, automatic:bool) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::ApplyProfile { profile:Box::new(profile), automatic, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_display_prefs(
        &self,
        hide_system_apps: bool,
        hidden_app_keys: Vec<String>,
        locked_app_keys: Vec<String>,
        channel_order: Vec<String>,
        dca_groups: HashMap<String, String>,
    ) -> Result<AudioSnapshot, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetDisplayPrefs {
            hide_system_apps,
            hidden_app_keys,
            locked_app_keys,
            channel_order,
            dca_groups,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_peak_guard_config(&self, config: PeakGuardConfig) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetPeakGuardConfig { config, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_auto_restore_output(&self, enabled: bool) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetAutoRestoreOutput { enabled, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_safe_new_app_ceiling(&self, ceiling: Option<f32>) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetSafeNewAppCeiling { ceiling, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_active_profile_app_keys(&self, keys: Vec<String>) {
        let (resp, rx) = oneshot::channel();
        if self
            .send(AudioCommand::SetActiveProfileAppKeys { keys, resp })
            .is_ok()
        {
            let _ = rx.await;
        }
    }

    pub fn set_main_window_visible(&self, visible: bool) {
        let _ = self.send(AudioCommand::SetWindowVisibility {
            main_visible: Some(visible),
            flyout_visible: None,
            hud_visible: None,
        });
    }

    pub fn set_flyout_visible(&self, visible: bool) {
        let _ = self.send(AudioCommand::SetWindowVisibility {
            main_visible: None,
            flyout_visible: Some(visible),
            hud_visible: None,
        });
    }

    pub fn set_hud_visible(&self, visible: bool) {
        let _ = self.send(AudioCommand::SetWindowVisibility {
            main_visible: None,
            flyout_visible: None,
            hud_visible: Some(visible),
        });
    }

    pub async fn hotkey_mute_app(&self, app_key: String) -> Result<OsdPayload, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::HotkeyMuteApp { app_key, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn hotkey_active_window_mute(&self) -> Result<OsdPayload, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::HotkeyActiveWindowMute { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn hotkey_active_window_volume_delta(&self, delta: f32) -> Result<OsdPayload, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::HotkeyActiveWindowVolumeDelta { delta, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn hotkey_toggle_output_device(
        &self,
        device_a_id: Option<String>,
        device_b_id: Option<String>,
    ) -> Result<OsdPayload, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::HotkeyToggleOutputDevice {
            device_a_id,
            device_b_id,
            resp,
        })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn hotkey_toggle_mic_mute(&self) -> Result<OsdPayload, String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::HotkeyToggleMicMute { resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub async fn set_active_window_volume(&self, volume: f32) -> Result<(), String> {
        let (resp, rx) = oneshot::channel();
        self.send(AudioCommand::SetActiveWindowVolume { volume, resp })?;
        rx.await.map_err(|_| "COM MTA channel closed".to_string())?
    }

    pub fn shutdown_blocking(&self) {
        let (resp, rx) = oneshot::channel();
        if self.send(AudioCommand::Shutdown { resp }).is_ok() {
            let _ = rx.blocking_recv();
        }
    }

    fn send(&self, cmd: AudioCommand) -> Result<(), String> {
        self.tx
            .send(cmd)
            .map_err(|_| "Failed to send command to COM MTA thread".to_string())?;
        self.worker_thread.unpark();
        Ok(())
    }
}

struct ComMtaGuard {
    ro_initialized: bool,
}

impl ComMtaGuard {
    fn init() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        hr.ok()
            .map_err(|e| format!("CoInitializeEx(COINIT_MULTITHREADED) failed: {e}"))?;
        let ro = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        if let Err(ref err) = ro {
            // Per-app output routing (WinRT policy factory) will be unavailable.
            tracing::warn!("RoInitialize(MTA) failed: {err}");
        }
        Ok(Self {
            ro_initialized: ro.is_ok(),
        })
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.ro_initialized {
            unsafe { RoUninitialize() };
        }
        unsafe { CoUninitialize() };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPlayState {
    Active,
    Inactive,
    Expired,
}

#[derive(Debug, Clone)]
pub struct SessionDedupeItem {
    pub index: usize,
    pub session_id: String,
    pub app_key: String,
    pub device_id: String,
    pub state: SessionPlayState,
    pub is_system_sounds: bool,
}

/// Filters out expired sessions, duplicate `System Sounds` across virtual endpoints,
/// and dormant inactive sessions on other outputs when the canonical app is active elsewhere.
pub fn deduplicate_multi_device_sessions(
    records: &[SessionDedupeItem],
    default_output_id: Option<&str>,
    persisted_routes: &HashMap<String, String>,
) -> Vec<usize> {
    let mut seen_ids = HashSet::new();
    let mut non_expired: Vec<&SessionDedupeItem> = Vec::with_capacity(records.len());

    for rec in records {
        if rec.state == SessionPlayState::Expired {
            continue;
        }
        if !seen_ids.insert(rec.session_id.as_str()) {
            continue;
        }
        non_expired.push(rec);
    }

    let mut active_devices_by_app: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut all_devices_by_app: HashMap<&str, Vec<&str>> = HashMap::new();
    for rec in &non_expired {
        let list = all_devices_by_app.entry(rec.app_key.as_str()).or_default();
        if !list.contains(&rec.device_id.as_str()) {
            list.push(rec.device_id.as_str());
        }
        if rec.state == SessionPlayState::Active {
            active_devices_by_app
                .entry(rec.app_key.as_str())
                .or_default()
                .insert(rec.device_id.as_str());
        }
    }

    let mut kept_indices = Vec::with_capacity(non_expired.len());
    for rec in non_expired {
        if rec.is_system_sounds {
            let has_active_sys = active_devices_by_app
                .get("__system_sounds__")
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            if has_active_sys {
                if rec.state != SessionPlayState::Active {
                    continue;
                }
            } else if let Some(def_id) = default_output_id {
                let has_default_sys = all_devices_by_app
                    .get("__system_sounds__")
                    .map(|d| d.contains(&def_id))
                    .unwrap_or(false);
                if has_default_sys && rec.device_id != def_id {
                    continue;
                }
            }
            kept_indices.push(rec.index);
            continue;
        }

        if let Some(active_devs) = active_devices_by_app.get(rec.app_key.as_str()) {
            if rec.state == SessionPlayState::Inactive && !active_devs.contains(rec.device_id.as_str()) {
                continue;
            }
            kept_indices.push(rec.index);
            continue;
        }

        if let Some(devs) = all_devices_by_app.get(rec.app_key.as_str()) {
            if devs.len() > 1 {
                let preferred = persisted_routes
                    .get(&rec.app_key)
                    .map(String::as_str)
                    .filter(|d| devs.contains(d))
                    .or_else(|| default_output_id.filter(|d| devs.contains(d)))
                    .unwrap_or(devs[0]);
                if rec.device_id != preferred {
                    continue;
                }
            }
        }
        kept_indices.push(rec.index);
    }

    kept_indices
}

pub fn short_device_badge(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "OUTPUT".to_string();
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(idx) = lower.find("steelseries sonar - ") {
        let rest = &trimmed[idx + "steelseries sonar - ".len()..];
        let channel = rest.split('(').next().unwrap_or(rest).trim();
        if !channel.is_empty() {
            return format!("SONAR · {}", channel.to_ascii_uppercase());
        }
    }

    if let (Some(open), Some(close)) = (trimmed.find('('), trimmed.rfind(')')) {
        if close > open + 1 {
            let inside = trimmed[open + 1..close].trim();
            if inside.to_ascii_lowercase().contains("g435") {
                return "G435 HEADSET".to_string();
            }
            if inside.to_ascii_lowercase().contains("fifine") {
                return "FIFINE AUDIO".to_string();
            }
            let compact: String = inside.chars().take(16).collect();
            return compact.trim().to_ascii_uppercase();
        }
    }

    let primary = trimmed.split('(').next().unwrap_or(trimmed).trim();
    let out: String = primary.chars().take(16).collect();
    out.trim().to_ascii_uppercase()
}

struct RenderDeviceSessionSlot {
    device_id: String,
    device_name: String,
    session_manager: IAudioSessionManager2,
    meter_iface: Option<IAudioMeterInformation>,
    volume_iface: Option<IAudioEndpointVolume>,
}

struct CaptureDeviceMeterSlot {
    device_id: String,
    meter_iface: Option<IAudioMeterInformation>,
    volume_iface: Option<IAudioEndpointVolume>,
}

#[derive(Debug, Clone)]
pub struct SceneFadeState {
    pub elapsed: Duration,
    pub duration: Duration,
    pub master_start: f32,
    pub master_target: f32,
    pub app_fades: HashMap<String, (f32, f32)>,
}

impl SceneFadeState {
    pub fn sample(&mut self, dt: Duration) -> (f32, f32, bool) {
        self.elapsed = self.elapsed.saturating_add(dt);
        let raw_t = if self.duration.is_zero() {
            1.0
        } else {
            (self.elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0)
        };
        let smooth = raw_t * raw_t * (3.0 - 2.0 * raw_t);
        let master = self.master_start + (self.master_target - self.master_start) * smooth;
        (master, smooth, raw_t >= 1.0)
    }
}

struct LiveSession {
    session_id: String,
    app_key: String,
    exe_path: String,
    app_name: String,
    pid: u32,
    display_name: String,
    is_system_sounds: bool,
    is_system_service: bool,
    device_id: String,
    device_name: String,
    is_active_session: bool,
    volume_iface: ISimpleAudioVolume,
    channel_vol_iface: Option<IChannelAudioVolume>,
    meter: SessionMeter,
    /// Perceptual UI volume in `0.0..=1.0` (mapped to `ISimpleAudioVolume` via `ui_to_linear`).
    volume: f32,
    balance: f32,
    muted: bool,
}

/// Complete, un-deduplicated selected render-session evidence. The ordinary
/// mixer can continue to show partial results, but process loopback spans all
/// outputs, and must never infer a complete source from an incomplete scan.
struct IsolatedSession {
    pid: u32,
    device_id: String,
    is_system_sounds: bool,
    is_system_service: bool,
    volume_iface: ISimpleAudioVolume,
    meter: SessionMeter,
    isolated_identity: Option<process_peak::Identity>,
}
struct IsolatedScan {
    at: Instant,
    config_generation: u64,
    sessions: Vec<IsolatedSession>,
    blocked_pids: HashSet<u32>,
}
impl IsolatedScan {
    fn current(&self, generation: u64, now: Instant, topology_dirty: bool) -> bool {
        !topology_dirty && self.config_generation == generation
            && now.saturating_duration_since(self.at) <= Duration::from_secs(1)
    }
}

/// A session FlowMix is temporarily attenuating (Auto-Ducking and/or Peak Guard).
/// `LiveSession::volume` always holds the user's own level; this records what was written.
struct AttenuatedSession {
    app_key: String,
    user_volume: f32,
    applied_volume: f32,
    restore_retry: attenuation_recovery::RestoreRetry,
}

/// Whether Auto-Ducking that just `started` deserves the hint: only after 30 s without ducking
/// (a new conversation, not the next phrase of a running call) and at most once per 30 s.
fn duck_hint_due(
    now: Instant,
    last_active: Option<Instant>,
    last_shown: Option<Instant>,
    started: bool,
) -> bool {
    const QUIET: Duration = Duration::from_secs(30);
    started
        && last_active.is_none_or(|t| now.duration_since(t) >= QUIET)
        && last_shown.is_none_or(|t| now.duration_since(t) >= QUIET)
}

/// Volume actually written to Windows for a session whose user-chosen level is `user`:
/// `user → ducking → × peak-guard gain`. Never louder than `user`.
fn effective_volume(
    ducking: &DuckingEngine,
    peak_guard: &PeakGuardEngine,
    app_key: &str,
    user: f32,
) -> f32 {
    let user = user.clamp(0.0, 1.0);
    let ducked = ducking.ducked_volume(app_key, user).unwrap_or(user);
    (ducked * peak_guard.gain(app_key)).clamp(0.0, user)
}

fn write_session_volume(iface: &ISimpleAudioVolume, ui_volume: f32) -> Result<(), String> {
    unsafe { iface.SetMasterVolume(ui_to_linear(ui_volume.clamp(0.0, 1.0)), std::ptr::null()) }
        .map_err(|e| format!("ISimpleAudioVolume::SetMasterVolume failed: {e}"))
}

/// One persistent pin attempt per fully observed app appearance. Failed or
/// partially completed native setters must never be replayed over a subsequent
/// manual change just because the other field failed or is still blocked.
#[cfg(feature="recovery-v2-native")]
#[derive(Default)]
struct PersistentPinAttempts {
    attempted: HashSet<String>,
    failed: HashSet<String>,
    existing: HashSet<String>,
}
#[cfg(feature="recovery-v2-native")]
impl PersistentPinAttempts {
    fn reconcile(&mut self, configured:&HashSet<String>, seen:&HashSet<String>, complete:bool){
        self.attempted.retain(|app|configured.contains(app)&&(!complete||seen.contains(app)));
        self.failed.retain(|app|self.attempted.contains(app));
        self.existing.retain(|app|configured.contains(app)&&(!complete||seen.contains(app)));
    }
    fn mark_existing(&mut self,app:&str){
        // Pinning/settings changes while a session is already known are not a
        // new appearance and must not become one after an incomplete scan.
        if !self.attempted.contains(app){self.existing.insert(app.to_owned());}
    }
    fn begin(&mut self, app:&str, ready:bool)->bool{
        ready&&!self.existing.contains(app)&&self.attempted.insert(app.to_owned())
    }
    fn mark_failed(&mut self, app:&str){
        if self.attempted.contains(app){self.failed.insert(app.to_owned());}
    }
    fn completed(&self, app:&str)->bool{
        self.attempted.contains(app)&&!self.failed.contains(app)
    }
    fn handled(&self,app:&str)->bool{self.completed(app)||self.existing.contains(app)}
}
#[cfg(feature="recovery-v2-native")]
fn extend_pin_readiness(ready:&mut HashMap<String,bool>,app:&str,volume_ready:bool,mute_ready:bool){
    let both=volume_ready&&mute_ready;
    ready.entry(app.to_owned()).and_modify(|r|*r&=both).or_insert(both);
}

#[cfg(all(test,feature="recovery-v2-native"))]
mod persistent_pin_tests {
    use super::*;
    #[test]
    fn pin_eligibility_is_all_fields_all_visible_sessions(){
        let mut ready=HashMap::new();
        extend_pin_readiness(&mut ready,"music",true,true);
        extend_pin_readiness(&mut ready,"music",true,false);
        extend_pin_readiness(&mut ready,"other",true,true);
        assert!(!ready["music"]);
        assert!(ready["other"]);
        let mut tracker=PersistentPinAttempts::default();
        assert!(!tracker.begin("music",ready["music"]));
        assert!(tracker.begin("other",ready["other"]));
        tracker.mark_failed("other");
        assert!(!tracker.completed("other"));
        assert!(!tracker.begin("other",true)); // failure cannot replay either field
    }
    #[test]
    fn pin_appearance_rearms_only_after_exact_complete_absence(){
        let mut tracker=PersistentPinAttempts::default();
        let configured=HashSet::from(["music".to_owned()]);
        assert!(tracker.begin("music",true));
        tracker.reconcile(&configured,&HashSet::new(),false);
        assert!(tracker.completed("music"));
        assert!(!tracker.begin("music",true));
        tracker.reconcile(&configured,&configured,true);
        assert!(!tracker.begin("music",true));
        tracker.reconcile(&configured,&HashSet::new(),true);
        assert!(tracker.begin("music",true));
        tracker.reconcile(&HashSet::new(),&configured,false);
        assert!(!tracker.completed("music")); // no memory for removed pins
        tracker.mark_existing("music");
        tracker.reconcile(&configured,&HashSet::new(),false);
        assert!(tracker.handled("music"));
        assert!(!tracker.begin("music",true));
        tracker.reconcile(&configured,&HashSet::new(),true);
        assert!(tracker.begin("music",true));
    }
}

struct WasapiRuntime {
    enumerator: IMMDeviceEnumerator,
    endpoint_dirty: Arc<AtomicBool>,
    policy_router: AudioPolicyRouter,
    active_render_id: Option<String>,
    active_capture_id: Option<String>,
    render_volume: Option<IAudioEndpointVolume>,
    render_meter: Option<IAudioMeterInformation>,
    render_session_managers: Vec<RenderDeviceSessionSlot>,
    capture_device_meters: Vec<CaptureDeviceMeterSlot>,
    capture_volume: Option<IAudioEndpointVolume>,
    capture_meter: Option<IAudioMeterInformation>,
    outputs: Vec<AudioDevice>,
    inputs: Vec<AudioDevice>,
    master_volume: f32,
    master_muted: bool,
    default_input_muted: bool,
    last_emitted_mic_muted: Option<bool>,
    sessions: Vec<LiveSession>,
    #[cfg(feature="recovery-v2-native")]
    recovery: Option<crate::recovery_runtime::RecoveryRuntime>,
    known_active_apps: HashSet<String>,
    #[cfg(feature="recovery-v2-native")]
    persistent_pin_attempts: PersistentPinAttempts,
    pinned_apps: HashMap<String, PinnedAppConfig>,
    soloed_apps: HashSet<String>,
    pre_solo_mutes: HashMap<String, bool>,
    hide_system_apps: bool,
    hidden_app_keys: HashSet<String>,
    locked_app_keys: HashSet<String>,
    channel_order: Vec<String>,
    dca_groups: HashMap<String, String>,
    active_profile_id: Option<String>,
    icon_cache: IconCache,
    self_tree_cache: HashMap<u32, bool>,
    ducking: DuckingEngine,
    process_peak: process_peak::Controller,
    isolated_scan: Option<IsolatedScan>,
    app_meter_context: Arc<parking_lot::Mutex<AppMeterContext>>,
    peak_guard: PeakGuardEngine,
    auto_restore_output: bool,
    safe_new_app_ceiling: Option<f32>,
    seen_safe_ceiling_apps: HashSet<String>,
    active_profile_app_keys: HashSet<String>,
    device_format_cache: HashMap<String, (u32, u16, bool, u16)>,
    output_restore: output_restore::OutputRestore,
    render_manager_retry: output_restore::ManagerRetry,
    scene_fade: Option<SceneFadeState>,
    #[cfg(feature="recovery-v2-native")]
    scene_fade_automatic:bool,
    sleep_fade: Option<SleepFadeState>,
    app_balances: HashMap<String, f32>,
    main_visible: bool,
    flyout_visible: bool,
    hud_visible: bool,
    last_snapshot_sig: Vec<u8>,
    delayed_refresh_at: Option<Instant>,
    /// session_id → attenuation currently applied by the gain stack.
    attenuated: HashMap<String, AttenuatedSession>,
    /// Levels to put back when an app's audio session (re)appears: loaded from the crash journal
    /// at startup, plus apps that closed while attenuated (Windows persisted the reduced level).
    pending_restore: VolumeJournal,
    journal: Option<JournalWriter>,
    last_journal: VolumeJournal,
    last_journal_submit: Instant,
    /// `false` until the first full session scan: apps already playing when FlowMix starts are
    /// not "new" and must not be capped by the Safe New-App Ceiling.
    initial_scan_done: bool,
    /// A snapshot event is owed to the UI (command or delayed refresh between two meter ticks).
    force_emit: bool,
    last_sig_check: Instant,
    next_meter_log: Option<Instant>,
    /// App icons already sent to the webviews; events after that carry no base64 payloads.
    emitted_icon_keys: HashSet<String>,
    /// pid → (looked up at, per-app render endpoint). The WinRT lookup is not free.
    route_cache: HashMap<u32, (Instant, Option<String>)>,
    // Explicit profile routing never uses the display cache.
    profile_routes: profile_route_io::RouteWorker,
    /// When the user was last told that Ear Guard (Peak Guard) pulled an app down.
    ear_guard_notified: HashMap<String, Instant>,
    /// Last moment Auto-Ducking was active, and when its "what just happened" hint was shown.
    duck_last_active: Option<Instant>,
    duck_hint_shown: Option<Instant>,
}

fn display_group_hidden(explicitly_hidden: bool, hide_system_apps: bool, service: bool) -> bool {
    explicitly_hidden || (hide_system_apps && service)
}

impl WasapiRuntime {
    #[allow(clippy::too_many_arguments)]
    fn new(
        enumerator: IMMDeviceEnumerator,
        endpoint_dirty: Arc<AtomicBool>,
        initial_pinned: Vec<PinnedAppConfig>,
        initial_ducking: DuckingConfig,
        active_profile_id: Option<String>,
        hide_system_apps: bool,
        hidden_app_keys: Vec<String>,
        locked_app_keys: Vec<String>,
        channel_order: Vec<String>,
        dca_groups: HashMap<String, String>,
        initial_peak_guard: PeakGuardConfig,
        auto_restore_output: bool,
        safe_new_app_ceiling: Option<f32>,
        active_profile_app_keys: Vec<String>,
        journal_path: Option<std::path::PathBuf>,
        app_meter_context: Arc<parking_lot::Mutex<AppMeterContext>>,
        #[cfg(feature="recovery-v2-native")]
        recovery_review: crate::recovery_runtime::SharedReview,
        #[cfg(feature="recovery-v2-native")]
        recovery_endpoint_notifications:bool,
    ) -> Self {
        #[cfg(feature="recovery-v2-native")]
        let recovery=journal_path.as_ref().and_then(|path|path.parent()).map(|root|crate::recovery_runtime::RecoveryRuntime::new(root.to_path_buf(),endpoint_dirty.clone(),recovery_review,recovery_endpoint_notifications));
        // A v2 production session never starts the legacy reader/writer,
        // including migration/storage failure. Ordinary manual controls stay available.
        #[cfg(feature="recovery-v2-native")]
        let journal_path=if recovery.is_some(){None}else{journal_path};
        let pending_restore = journal_path
            .as_deref()
            .map(crate::volume_journal::load)
            .unwrap_or_default();
        if !pending_restore.is_empty() {
            tracing::warn!(
                "previous session ended while apps were attenuated; restoring volumes {:?} mutes {:?}",
                pending_restore.app_volumes,
                pending_restore.app_mutes
            );
        }
        let journal = journal_path.and_then(JournalWriter::spawn);
        let mut pinned_apps = HashMap::new();
        let mut icon_cache = IconCache::new();
        for mut p in initial_pinned {
            if p.icon_base64.is_none() && !p.exe_path.is_empty() {
                p.icon_base64 = icon_cache.get_or_extract(&p.exe_path);
            }
            pinned_apps.insert(p.app_key.clone(), p);
        }

        let mut rt = Self {
            enumerator,
            endpoint_dirty,
            policy_router: AudioPolicyRouter::try_init(),
            active_render_id: None,
            active_capture_id: None,
            render_volume: None,
            render_meter: None,
            render_session_managers: Vec::new(),
            capture_device_meters: Vec::new(),
            capture_volume: None,
            capture_meter: None,
            outputs: Vec::new(),
            inputs: Vec::new(),
            master_volume: 1.0,
            master_muted: false,
            default_input_muted: false,
            last_emitted_mic_muted: None,
            sessions: Vec::new(),
            #[cfg(feature="recovery-v2-native")]
            recovery,
            known_active_apps: HashSet::new(),
            #[cfg(feature="recovery-v2-native")]
            persistent_pin_attempts: PersistentPinAttempts::default(),
            pinned_apps,
            soloed_apps: HashSet::new(),
            pre_solo_mutes: HashMap::new(),
            hide_system_apps,
            hidden_app_keys: hidden_app_keys.into_iter().collect(),
            locked_app_keys: locked_app_keys.into_iter().collect(),
            channel_order,
            dca_groups,
            active_profile_id,
            icon_cache,
            self_tree_cache: HashMap::new(),
            ducking: DuckingEngine::new(initial_ducking),
            process_peak: process_peak::Controller::default(),
            isolated_scan: None,
            app_meter_context,
            peak_guard: PeakGuardEngine::new(initial_peak_guard),
            auto_restore_output,
            safe_new_app_ceiling,
            seen_safe_ceiling_apps: HashSet::new(),
            active_profile_app_keys: active_profile_app_keys.into_iter().collect(),
            device_format_cache: HashMap::new(),
            output_restore: output_restore::OutputRestore::default(),
            render_manager_retry: output_restore::ManagerRetry::default(),
            scene_fade: None,
            #[cfg(feature="recovery-v2-native")]
            scene_fade_automatic:false,
            sleep_fade: None,
            app_balances: HashMap::new(),
            main_visible: true,
            flyout_visible: false,
            hud_visible: false,
            last_snapshot_sig: Vec::new(),
            delayed_refresh_at: None,
            attenuated: HashMap::new(),
            last_journal: pending_restore.clone(),
            pending_restore,
            journal,
            last_journal_submit: Instant::now(),
            initial_scan_done: false,
            force_emit: false,
            last_sig_check: Instant::now(),
            next_meter_log: crate::logging::meter_debug_enabled().then(Instant::now),
            emitted_icon_keys: HashSet::new(),
            route_cache: HashMap::new(),
            profile_routes: profile_route_io::RouteWorker::default(),
            ear_guard_notified: HashMap::new(),
            duck_last_active: None,
            duck_hint_shown: None,
        };
        rt.reconnect_endpoints_if_changed(true);
        rt.refresh_devices_and_sessions();
        rt
    }

    fn device_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for d in self.outputs.iter().chain(self.inputs.iter()) {
            (&d.id, d.sample_rate_hz, d.channels).hash(&mut h);
        }
        (&self.active_render_id, &self.active_capture_id).hash(&mut h);
        h.finish()
    }

    fn is_ui_visible(&self) -> bool {
        self.main_visible || self.flyout_visible || self.hud_visible
    }

    fn reconnect_endpoints_if_changed(&mut self, force: bool) -> bool {
        let mut changed = false;
        if force {
            self.device_format_cache.clear();
        }
        let cur_render_id = get_default_device_id(&self.enumerator, eRender);
        if force || cur_render_id != self.active_render_id || self.render_volume.is_none() {
            self.render_volume = None;
            self.render_meter = None;
            self.active_render_id = cur_render_id.clone();

            if let Ok(dev) = unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) } {
                self.render_volume =
                    unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.ok();
                self.render_meter =
                    unsafe { dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) }.ok();
            }
            changed = true;
        }

        if force || self.render_session_managers.is_empty() || changed {
            self.render_session_managers = enumerate_render_session_managers(&self.enumerator);
            self.render_manager_retry.attempted(Instant::now());
        }

        let cur_capture_id = get_default_device_id(&self.enumerator, eCapture);
        if force || cur_capture_id != self.active_capture_id || self.capture_meter.is_none() {
            self.capture_volume = None;
            self.capture_meter = None;
            self.active_capture_id = cur_capture_id;

            if let Ok(dev) = unsafe { self.enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) } {
                self.capture_volume =
                    unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.ok();
                self.capture_meter =
                    unsafe { dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) }.ok();
            }
            self.capture_device_meters = enumerate_capture_device_meters(&self.enumerator);
            changed = true;
        } else if force || self.capture_device_meters.is_empty() {
            self.capture_device_meters = enumerate_capture_device_meters(&self.enumerator);
        }

        changed
    }

    fn refresh_devices_and_sessions(&mut self) {
        if self.endpoint_dirty.swap(false, Ordering::AcqRel) {
            self.reconnect_endpoints_if_changed(true);
        } else {
            self.reconnect_endpoints_if_changed(false);
        }

        self.outputs = enumerate_devices(
            &self.enumerator,
            eRender,
            DeviceFlow::Render,
            self.active_render_id.as_deref(),
            &mut self.device_format_cache,
        );

        let now=Instant::now();
        if self.render_manager_retry.should_retry(now,
            self.outputs.iter().map(|d|d.id.as_str()),
            self.render_session_managers.iter().map(|m|m.device_id.as_str()))
        {
            self.render_session_managers=enumerate_render_session_managers(&self.enumerator);
            self.render_manager_retry.attempted(now);
        }
        let now_out_ids: HashSet<String> = self.outputs.iter().map(|d| d.id.clone()).collect();
        let complete= !self.output_restore.needs_complete_topology(&now_out_ids)
            || active_render_ids_for_meter(&self.enumerator).is_some_and(|ids|ids.len()==now_out_ids.len()
                && ids.iter().all(|id|now_out_ids.contains(id)));
        // Auto-replug ownership is role-specific. Incomplete topology or an
        // inconsistent Console read revokes continuity instead of assuming that
        // every role follows the one default shown in the mixer.
        let known_roles = if !complete {
            [None, None, None]
        } else if self.auto_restore_output {
            let roles = [eConsole, eMultimedia, eCommunications];
            let observed: [Option<String>; 3] = std::array::from_fn(|i| {
                get_default_device_id_for_role(&self.enumerator, eRender, roles[i])
            });
            if observed[0] == self.active_render_id { observed } else { [None, None, None] }
        } else {
            [self.active_render_id.clone(), None, None]
        };
        match self.output_restore.observe_roles(now,&known_roles,now_out_ids,self.auto_restore_output) {
            output_restore::RestoreAction::None => {},
            output_restore::RestoreAction::WaitUntil(due) => {
                // Do not postpone a previously requested, earlier refresh.
                if self.delayed_refresh_at.is_none_or(|earlier| due<earlier) {self.delayed_refresh_at=Some(due);}
            }
            output_restore::RestoreAction::SwitchTo(id) => {
                // Recheck the live default and the complete active list immediately
                // before changing policy; never restore over a newer Windows choice.
                let live=get_default_device_id(&self.enumerator,eRender);
                let active=active_render_ids_for_meter(&self.enumerator);
                let expected = self.output_restore.restore_expected_roles();
                if expected[0].is_some() && live==self.active_render_id && live==expected[0]
                    && active.is_some_and(|ids|ids.contains(&id)) {
                    match restore_default_output_policy(&self.enumerator,&id,expected) {
                        Ok(()) => {
                            tracing::info!("auto-restored default output to preferred device");
                            self.reconnect_endpoints_if_changed(true);
                            self.outputs=enumerate_devices(&self.enumerator,eRender,DeviceFlow::Render,
                                self.active_render_id.as_deref(),&mut self.device_format_cache);
                        }
                        Err(err)=>tracing::warn!("auto-restore output failed: {err}"),
                    }
                }
            }
        }
        self.inputs = enumerate_devices(
            &self.enumerator,
            eCapture,
            DeviceFlow::Capture,
            self.active_capture_id.as_deref(),
            &mut self.device_format_cache,
        );
        DEVICE_SIGNATURE.store(self.device_signature(), Ordering::Relaxed);

        if let Some(ref vol) = self.render_volume {
            match unsafe { vol.GetMasterVolumeLevelScalar() } {
                Ok(v) => self.master_volume = v.clamp(0.0, 1.0),
                Err(_) => self.endpoint_dirty.store(true, Ordering::Release),
            }
            match unsafe { vol.GetMute() } {
                Ok(m) => self.master_muted = m.as_bool(),
                Err(_) => self.endpoint_dirty.store(true, Ordering::Release),
            }
        }

        if let Some(ref cap_vol) = self.capture_volume {
            if let Ok(m) = unsafe { cap_vol.GetMute() } {
                self.default_input_muted = m.as_bool();
            }
        }

        self.refresh_sessions();
    }

    fn refresh_sessions(&mut self) {
        self.isolated_scan = None;
        let check_isolated = self.ducking.config.enabled && self.ducking.config.isolated_app_meter
            && self.ducking.config.has_app_source();
        let selected_source = self.ducking.config.trigger_app_key.clone();
        let isolated_generation = self.app_meter_context.lock().generation;
        let scan_started = Instant::now();
        let mut scan_complete = check_isolated && active_render_ids_for_meter(&self.enumerator)
            .is_some_and(|active| exact_meter_endpoint_coverage(
                active.iter().map(String::as_str), self.render_session_managers.iter().map(|m| m.device_id.as_str()),
            ));
        let mut scan_blocked = HashSet::new();
        if self.render_session_managers.is_empty() {
            #[cfg(feature="recovery-v2-native")]
            if let Some(recovery)=&mut self.recovery {recovery.refresh(Vec::new(),false,Vec::new(),Vec::new());}
            self.sessions.clear();
            self.park_vanished_attenuations();
            return;
        }

        struct RawCollected {
            session_id: String,
            app_key: String,
            exe_path: String,
            app_name: String,
            pid: u32,
            raw_display: String,
            is_system_sounds: bool,
            is_system_service: bool,
            device_id: String,
            device_name: String,
            state: SessionPlayState,
            volume_iface: ISimpleAudioVolume,
            channel_vol_iface: Option<IChannelAudioVolume>,
            meter: SessionMeter,
            isolated_identity: Option<process_peak::Identity>,
            #[cfg(feature="recovery-v2-native")]
            recovery_control: IAudioSessionControl2,
        }

        let mut raw_list: Vec<RawCollected> = Vec::new();
        let mut dedupe_items: Vec<SessionDedupeItem> = Vec::new();
        let mut persisted_routes: HashMap<String, String> = HashMap::new();
        let mut toolhelp_pid_map: Option<HashMap<u32, String>> = None;

        for slot in &self.render_session_managers {
            let enumerator = match unsafe { slot.session_manager.GetSessionEnumerator() } {
                Ok(e) => e,
                Err(_) => {
                    scan_complete=false;
                    self.endpoint_dirty.store(true, Ordering::Release);
                    continue;
                }
            };

            let count = match unsafe { enumerator.GetCount() } {
                Ok(count) => count,
                Err(_) => { scan_complete=false; continue; }
            };
            for idx in 0..count {
                let Ok(ctrl) = (unsafe { enumerator.GetSession(idx) }) else {
                    scan_complete=false;
                    continue;
                };
                let state = match unsafe { ctrl.GetState() } {
                    Ok(s) if s == AudioSessionStateActive => SessionPlayState::Active,
                    Ok(s) if s == AudioSessionStateExpired => SessionPlayState::Expired,
                    Ok(s) if s == AudioSessionStateInactive => SessionPlayState::Inactive,
                    _ => { scan_complete=false; SessionPlayState::Inactive },
                };
                if state == SessionPlayState::Expired {
                    continue;
                }

                let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                    if state==SessionPlayState::Active { scan_complete=false; }
                    continue;
                };
                let Ok(vol_iface) = ctrl.cast::<ISimpleAudioVolume>() else {
                    if state==SessionPlayState::Active { scan_complete=false; }
                    continue;
                };
                let channel_vol_iface = ctrl.cast::<IChannelAudioVolume>().ok();
                let system_result = unsafe { ctrl2.IsSystemSoundsSession() };
                if system_result.is_err() && state==SessionPlayState::Active { scan_complete=false; }
                let is_system_sounds = system_result == S_OK;
                let (pid, single_owner) = session_pid(&ctrl2);
                if !is_system_sounds && pid == 0 {
                    if state==SessionPlayState::Active { scan_complete=false; }
                    continue;
                }

                let session_instance = unsafe { ctrl2.GetSessionInstanceIdentifier() }
                    .ok()
                    .map(pwstr_to_string_free)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("{}:pid:{pid}:idx:{idx}", slot.device_id));

                let raw_display = unsafe { ctrl.GetDisplayName() }
                    .ok()
                    .map(pwstr_to_string_free)
                    .unwrap_or_default();

                let mut verified_owner = is_system_sounds;
                let (app_key, exe_path, app_name, is_system_service) = if is_system_sounds {
                    (
                        "__system_sounds__".to_string(),
                        String::new(),
                        "System Sounds".to_string(),
                        false,
                    )
                } else {
                    let mut path = get_process_image_path(pid).unwrap_or_default();
                    let th_exe = if path.is_empty() {
                        toolhelp_pid_map
                            .get_or_insert_with(build_pid_exe_map)
                            .get(&pid)
                            .cloned()
                    } else {
                        None
                    };

                    // Drop dead phantom sessions held by AudioSrv after a child process already exited.
                    if path.is_empty() && th_exe.is_none() && state != SessionPlayState::Active {
                        continue;
                    }

                    // A name recovered from an opaque instance string alone is for display only.
                    verified_owner = single_owner && (!path.is_empty() || th_exe.is_some());
                    if path.is_empty() && th_exe.is_none() {
                        if let Some(inst_path) = extract_exe_from_session_instance(&session_instance)
                        {
                            path = inst_path;
                        }
                    }

                    let lower_path = path.to_ascii_lowercase();
                    if lower_path.ends_with("\\audiodg.exe") || lower_path == "audiodg.exe" {
                        if check_isolated { scan_blocked.insert(pid); }
                        continue;
                    }
                    if pid == std::process::id()
                        || ((lower_path.ends_with("\\msedgewebview2.exe")
                            || lower_path.ends_with("\\flowmix.exe"))
                            && *self
                                .self_tree_cache
                                .entry(pid)
                                .or_insert_with(|| crate::auto_scenes::is_self_process_tree_pid(pid)))
                    {
                        if check_isolated { scan_blocked.insert(pid); }
                        continue;
                    }
                    let (key, name) = if !path.is_empty() {
                        let resolved = self.icon_cache.get_or_resolve_name(&path);
                        canonical_app_identity(&path, &resolved)
                    } else if let Some(exe_only) = th_exe {
                        let lower_exe = exe_only.to_ascii_lowercase();
                        if lower_exe == "audiodg.exe" {
                            if check_isolated { scan_blocked.insert(pid); }
                            continue;
                        }
                        let stem = Path::new(&exe_only)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&exe_only);
                        let mut pretty = stem.to_string();
                        if let Some(first) = pretty.get(0..1).map(|s| s.to_uppercase()) {
                            pretty.replace_range(0..1, &first);
                        }
                        let clean_disp = if !raw_display.is_empty() && !raw_display.starts_with('@')
                        {
                            raw_display.clone()
                        } else {
                            pretty
                        };
                        canonical_app_identity(&exe_only, &clean_disp)
                    } else {
                        let fallback_name =
                            if !raw_display.is_empty() && !raw_display.starts_with('@') {
                                raw_display.clone()
                            } else {
                                format!("PID {pid}")
                            };
                        (format!("pid:{pid}"), fallback_name)
                    };

                    if !path.is_empty() {
                        let _ = self.icon_cache.get_or_extract(&path);
                    }
                    if self.policy_router.is_supported() && !persisted_routes.contains_key(&key) {
                        let routed = match self.route_cache.get(&pid) {
                            Some((at, r)) if at.elapsed() < Duration::from_secs(2) => r.clone(),
                            _ => {
                                let r = self.policy_router.get_app_render_endpoint(pid);
                                self.route_cache.insert(pid, (Instant::now(), r.clone()));
                                r
                            }
                        };
                        if let Some(routed_dev) = routed {
                            persisted_routes.insert(key.clone(), routed_dev);
                        }
                    }
                    let sys_svc = is_background_service_exe(&key);
                    (key, path, name, sys_svc)
                };

                let rec_idx = raw_list.len();
                dedupe_items.push(SessionDedupeItem {
                    index: rec_idx,
                    session_id: session_instance.clone(),
                    app_key: app_key.clone(),
                    device_id: slot.device_id.clone(),
                    state,
                    is_system_sounds,
                });

                if check_isolated && pid!=0 && (app_key != selected_source || !single_owner || is_system_sounds || is_system_service) {
                    scan_blocked.insert(pid);
                }
                let isolated_identity = if check_isolated && app_key == selected_source
                    && single_owner && !is_system_sounds && !is_system_service {
                    process_peak::verify_identity(pid, &exe_path, &app_key)
                } else { None };
                raw_list.push(RawCollected {
                    session_id: session_instance,
                    app_key,
                    exe_path,
                    app_name,
                    pid,
                    raw_display,
                    is_system_sounds,
                    is_system_service,
                    device_id: slot.device_id.clone(),
                    device_name: slot.device_name.clone(),
                    state,
                    volume_iface: vol_iface,
                    channel_vol_iface,
                    #[cfg(feature="recovery-v2-native")]
                    recovery_control: ctrl2.clone(),
                    meter: SessionMeter::new(ctrl2, verified_owner, &slot.device_name),
                    isolated_identity,
                });
            }
        }

        if scan_complete {
            let sessions=raw_list.iter().filter(|s| s.app_key==selected_source).map(|s| IsolatedSession {
                pid:s.pid, device_id:s.device_id.clone(), is_system_sounds:s.is_system_sounds,
                is_system_service:s.is_system_service, volume_iface:s.volume_iface.clone(), meter:s.meter.clone(),
                isolated_identity:s.isolated_identity.clone(),
            }).collect();
            self.isolated_scan=Some(IsolatedScan {at:scan_started, config_generation:isolated_generation, sessions, blocked_pids:scan_blocked});
        }
        #[cfg(feature="recovery-v2-native")]
        if let Some(recovery)=&mut self.recovery {
            let complete=active_render_ids_for_meter(&self.enumerator).is_some_and(|ids|exact_meter_endpoint_coverage(ids.iter().map(String::as_str),self.render_session_managers.iter().map(|m|m.device_id.as_str())));
            let inputs:Vec<_>=self.render_session_managers.iter().filter_map(|slot|{
                let mut wide:Vec<u16>=slot.device_id.encode_utf16().collect();wide.push(0);
                let device=unsafe{self.enumerator.GetDevice(PCWSTR(wide.as_ptr()))}.ok()?;
                Some(crate::recovery_registry::EndpointInput{id:slot.device_id.clone(),device,manager:slot.session_manager.clone()})
            }).collect();
            let candidates=raw_list.iter().filter(|s|!s.is_system_sounds&&!s.is_system_service).map(|s|crate::recovery_registry::Candidate{endpoint:s.device_id.clone(),app_key:s.app_key.clone(),control:s.recovery_control.clone()}).collect();
            let complete=complete&&inputs.len()==self.render_session_managers.len();
            let raw_solo_candidates=raw_list.iter().map(|s|(s.app_key.clone(),s.device_id.clone(),s.session_id.clone(),crate::recovery_native_identity::raw_control_id(&s.volume_iface))).collect();
            recovery.refresh(inputs,complete,candidates,raw_solo_candidates);
        }
        let kept = deduplicate_multi_device_sessions(
            &dedupe_items,
            self.active_render_id.as_deref(),
            &persisted_routes,
        );

        #[cfg(feature="recovery-v2-native")]
        let pin_attempt_now=if let Some(recovery)=&self.recovery{
            let configured:HashSet<_>=self.pinned_apps.keys().cloned().collect();
            let seen:HashSet<_>=raw_list.iter().map(|s|s.app_key.clone()).collect();
            // Without configured pins, reconciliation removes any old history
            // regardless of scan completeness. Skip the expensive native probe.
            let appearance_complete=!configured.is_empty()&&recovery.persistent_appearance_scan_complete();
            // The previous scan knew these pinned apps were live. Preserve this
            // fact even if this incomplete scan does not contain their controls.
            for app in self.known_active_apps.intersection(&configured){
                self.persistent_pin_attempts.mark_existing(app);
            }
            self.persistent_pin_attempts.reconcile(&configured,&seen,appearance_complete);
            let mut readiness=HashMap::new();
            for &idx in &kept{
                let item=&raw_list[idx];
                if !configured.contains(&item.app_key){continue;}
                if self.known_active_apps.contains(&item.app_key){
                    self.persistent_pin_attempts.mark_existing(&item.app_key);
                    continue;
                }
                let control_id=crate::recovery_native_identity::raw_control_id(&item.volume_iface);
                extend_pin_readiness(&mut readiness,&item.app_key,
                    recovery.allow_persistent_auto(&item.app_key,&item.device_id,&item.session_id,recovery_v2::schema::Field::Volume,control_id)
                        &&unsafe{item.volume_iface.GetMasterVolume()}.ok().is_some_and(|v|v.is_finite()&&(0.0..=1.0).contains(&v)),
                    recovery.allow_persistent_auto(&item.app_key,&item.device_id,&item.session_id,recovery_v2::schema::Field::Mute,control_id)
                        &&unsafe{item.volume_iface.GetMute()}.is_ok());
            }
            readiness.into_iter().filter_map(|(app,ready)|self.persistent_pin_attempts.begin(&app,ready&&appearance_complete).then_some(app)).collect::<HashSet<_>>()
        }else{HashSet::new()};

        let mut new_sessions = Vec::with_capacity(kept.len());
        let mut active_keys_now = HashSet::new();
        let mut per_app_index: HashMap<String, usize> = HashMap::new();
        let mut restored_apps: HashSet<String> = HashSet::new();

        for idx in kept {
            let item = &raw_list[idx];
            let stream_num = {
                let entry = per_app_index.entry(item.app_key.clone()).or_insert(0);
                *entry += 1;
                *entry
            };

            let display_name = if item.is_system_sounds {
                "System Sounds".to_string()
            } else if !item.raw_display.is_empty() && !item.raw_display.starts_with('@') {
                item.raw_display.clone()
            } else {
                format!(
                    "{} · #{} (PID {})",
                    short_device_badge(&item.device_name),
                    stream_num,
                    item.pid
                )
            };

            let observed_scalar = unsafe { item.volume_iface.GetMasterVolume() }
                .ok().filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
            let mut volume = linear_to_ui(observed_scalar.unwrap_or(1.0));
            let mut muted = unsafe { item.volume_iface.GetMute() }
                .map(|b| b.as_bool())
                .unwrap_or(false);

            // Gain stack: Windows reports the attenuated level; the fader must keep the user's.
            #[cfg(feature="recovery-v2-native")]
            if let Some(recovery)=&self.recovery {
                let previous_ui=self.sessions.iter().find(|old|old.device_id==item.device_id&&old.session_id==item.session_id).map(|old|old.volume);
                if let Some(base)=recovery.baseline(&item.device_id,&item.session_id,crate::recovery_native_identity::raw_control_id(&item.volume_iface),observed_scalar,previous_ui){volume=linear_to_ui(base);}
            }
            let restore_vol = self.pending_restore.app_volumes.get(&item.app_key).copied();
            if let Some(att) = self.attenuated.get(&item.session_id) {
                if observed_scalar.is_none() || (volume - att.applied_volume).abs() <= 0.01 {
                    // A read failure is not evidence that the user changed a
                    // control. Keep the known user volume and recovery entry.
                    volume = att.user_volume;
                } else {
                    // Changed outside FlowMix (Windows mixer / the app itself): that is the new
                    // user level; the next tick re-applies attenuation on top of it.
                    self.attenuated.remove(&item.session_id);
                }
                if restore_vol.is_some() {
                    restored_apps.insert(item.app_key.clone());
                }
            } else if let Some(target) = restore_vol {
                if (volume - target).abs() > 0.005
                    && write_session_volume(&item.volume_iface, target).is_ok()
                {
                    tracing::info!(
                        "restored {} volume {:.0}% → {:.0}% (left attenuated by a previous run)",
                        item.app_key,
                        volume * 100.0,
                        target * 100.0
                    );
                    volume = target;
                }
                restored_apps.insert(item.app_key.clone());
            }
            if let Some(&prev_muted) = self.pending_restore.app_mutes.get(&item.app_key) {
                if muted != prev_muted
                    && unsafe { item.volume_iface.SetMute(prev_muted, std::ptr::null()) }.is_ok()
                {
                    tracing::info!("restored {} mute={prev_muted} (left by Solo)", item.app_key);
                    muted = prev_muted;
                }
                restored_apps.insert(item.app_key.clone());
            }

            if !self.initial_scan_done || restore_vol.is_some() {
                // Already playing at startup (or just restored): the user chose this level.
                self.seen_safe_ceiling_apps.insert(item.app_key.clone());
            }

            // Auto-apply pinned app volume/mute when an app starts a new audio session,
            // or apply Safe New-App Ceiling once if no pinned/active-scene entry exists.
            let allow_auto_volume=true;
            let allow_auto_mute=true;
            #[cfg(feature="recovery-v2-native")]
            let (allow_auto_volume,allow_auto_mute)=self.recovery.as_ref().map_or((allow_auto_volume,allow_auto_mute),|r|(
                r.allow_persistent_auto(&item.app_key,&item.device_id,&item.session_id,recovery_v2::schema::Field::Volume,crate::recovery_native_identity::raw_control_id(&item.volume_iface)),
                r.allow_persistent_auto(&item.app_key,&item.device_id,&item.session_id,recovery_v2::schema::Field::Mute,crate::recovery_native_identity::raw_control_id(&item.volume_iface))));
            if !self.known_active_apps.contains(&item.app_key) {
                if let Some(pinned) = self.pinned_apps.get(&item.app_key) {
                    let target_ui = pinned.volume.clamp(0.0, 1.0);
                    let target_lin = ui_to_linear(target_ui);
                    #[cfg(not(feature="recovery-v2-native"))]
                    let legacy_pin=true;
                    #[cfg(feature="recovery-v2-native")]
                    let legacy_pin=self.recovery.is_none();
                    if legacy_pin {
                        if allow_auto_volume && (volume - target_ui).abs() > 0.005
                            && unsafe { item.volume_iface.SetMasterVolume(target_lin, std::ptr::null()) }.is_ok()
                        { volume = target_ui; }
                        if allow_auto_mute && muted != pinned.muted
                            && unsafe { item.volume_iface.SetMute(pinned.muted, std::ptr::null()) }.is_ok()
                        { muted = pinned.muted; }
                    }
                    #[cfg(feature="recovery-v2-native")]
                    if !legacy_pin&&pin_attempt_now.contains(&item.app_key)&&!self.persistent_pin_attempts.failed.contains(&item.app_key){
                        let scalar=unsafe{item.volume_iface.GetMasterVolume()}.ok().filter(|v|v.is_finite()&&(0.0..=1.0).contains(v));
                        let actual_mute=unsafe{item.volume_iface.GetMute()}.ok().map(|v|v.as_bool());
                        let mut confirmed=allow_auto_volume&&allow_auto_mute&&target_lin.is_finite()&&scalar.is_some()&&actual_mute.is_some();
                        if let Some(actual)=scalar{volume=linear_to_ui(actual);}
                        if let Some(actual)=actual_mute{muted=actual;}
                        if confirmed&&(volume-target_ui).abs()>0.005{
                            confirmed=unsafe{item.volume_iface.SetMasterVolume(target_lin,std::ptr::null())}.is_ok();
                            match unsafe{item.volume_iface.GetMasterVolume()}.ok().filter(|v|v.is_finite()&&(0.0..=1.0).contains(v)){
                                Some(actual)=>{volume=linear_to_ui(actual);confirmed&=(volume-target_ui).abs()<=0.005;}
                                None=>confirmed=false,
                            }
                        }
                        if confirmed&&muted!=pinned.muted{
                            let control_id=crate::recovery_native_identity::raw_control_id(&item.volume_iface);
                            confirmed=self.recovery.as_ref().is_some_and(|r|r.allow_persistent_auto(&item.app_key,&item.device_id,&item.session_id,recovery_v2::schema::Field::Mute,control_id));
                            if confirmed{
                                confirmed=unsafe{item.volume_iface.SetMute(pinned.muted,std::ptr::null())}.is_ok();
                                match unsafe{item.volume_iface.GetMute()}.ok(){
                                    Some(actual)=>{muted=actual.as_bool();confirmed&=muted==pinned.muted;}
                                    None=>confirmed=false,
                                }
                            }
                        }
                        if !confirmed{
                            self.persistent_pin_attempts.mark_failed(&item.app_key);
                            tracing::warn!("pinned settings not confirmed for {}; no automatic retry this appearance",item.app_key);
                        }
                    }
                } else if allow_auto_volume && !item.is_system_sounds
                    && !item.is_system_service
                    && !self.active_profile_app_keys.contains(&item.app_key)
                    && !self.seen_safe_ceiling_apps.contains(&item.app_key)
                {
                    if let Some(ceiling) = self.safe_new_app_ceiling {
                        let capped = should_apply_safe_ceiling(
                            volume,
                            ceiling,
                            false,
                            false,
                        );
                        if let Some(new_ui) = capped {
                            let target_lin = ui_to_linear(new_ui);
                            if unsafe { item.volume_iface.SetMasterVolume(target_lin, std::ptr::null()) }
                                .is_ok()
                            {
                                volume = new_ui;
                            }
                        }
                    }
                    self.seen_safe_ceiling_apps.insert(item.app_key.clone());
                }
            }

            let legacy_solo=true;
            #[cfg(feature="recovery-v2-native")]
            let legacy_solo=legacy_solo&&self.recovery.is_none();
            if legacy_solo && !self.soloed_apps.is_empty() && !self.soloed_apps.contains(&item.app_key) {
                self.pre_solo_mutes
                    .entry(item.app_key.clone())
                    .or_insert(muted);
                if !muted
                    && unsafe { item.volume_iface.SetMute(true, std::ptr::null()) }.is_ok() {
                        muted = true;
                    }
            }

            let target_balance = *self.app_balances.get(&item.app_key).unwrap_or(&0.0);
            if target_balance.abs() >= 0.035 {
                if let Some(ref ch_iface) = item.channel_vol_iface {
                    let _ = apply_balance_to_iface(ch_iface, target_balance);
                }
            }

            let pending_pin=self.pinned_apps.contains_key(&item.app_key)&&!(allow_auto_volume&&allow_auto_mute);
            #[cfg(feature="recovery-v2-native")]
            let pending_pin=if self.recovery.is_some()&&self.pinned_apps.contains_key(&item.app_key){
                !self.known_active_apps.contains(&item.app_key)&&!self.persistent_pin_attempts.handled(&item.app_key)
            }else{pending_pin};
            let pending_ceiling=self.safe_new_app_ceiling.is_some()&&!self.seen_safe_ceiling_apps.contains(&item.app_key)&&!allow_auto_volume;
            #[cfg(feature="recovery-v2-native")]
            let pending_ceiling=pending_ceiling&&(self.recovery.is_none()||!self.pinned_apps.contains_key(&item.app_key));
            if !pending_pin&&!pending_ceiling {active_keys_now.insert(item.app_key.clone());}
            new_sessions.push(LiveSession {
                session_id: item.session_id.clone(),
                app_key: item.app_key.clone(),
                exe_path: item.exe_path.clone(),
                app_name: item.app_name.clone(),
                pid: item.pid,
                display_name,
                is_system_sounds: item.is_system_sounds,
                is_system_service: item.is_system_service,
                device_id: item.device_id.clone(),
                device_name: item.device_name.clone(),
                is_active_session: item.state == SessionPlayState::Active,
                volume_iface: item.volume_iface.clone(),
                channel_vol_iface: item.channel_vol_iface.clone(),
                meter: item.meter.clone(),
                volume,
                balance: target_balance,
                muted,
            });
        }

        #[cfg(feature="recovery-v2-native")]
        if self.recovery.is_some(){active_keys_now.retain(|app|!self.persistent_pin_attempts.failed.contains(app));}
        self.known_active_apps = active_keys_now;
        self.sessions = new_sessions;
        self.initial_scan_done = true;
        self.route_cache
            .retain(|_, (at, _)| at.elapsed() < Duration::from_secs(10));
        for key in &restored_apps {
            self.pending_restore.app_volumes.remove(key);
            self.pending_restore.app_mutes.remove(key);
        }
        self.park_vanished_attenuations();
    }

    /// Attenuated sessions that disappeared (app closed while ducked): Windows persisted the
    /// reduced level, so remember the user's level and restore it when the app plays again.
    fn park_vanished_attenuations(&mut self) {
        if self.attenuated.is_empty() {
            return;
        }
        let live: HashSet<&str> = self.sessions.iter().map(|s| s.session_id.as_str()).collect();
        let gone: Vec<String> = self
            .attenuated
            .keys()
            .filter(|id| !live.contains(id.as_str()))
            .cloned()
            .collect();
        for id in gone {
            if let Some(att) = self.attenuated.remove(&id) {
                self.pending_restore
                    .app_volumes
                    .insert(att.app_key, att.user_volume);
            }
        }
    }

    /// Single write path for temporary attenuation: user level × ducking × peak guard.
    /// Restores the user's level as soon as no attenuation applies to a session.
    fn apply_gain_stack(&mut self) {
        #[cfg(feature="recovery-v2-native")]
        if let Some(recovery)=&mut self.recovery {
            let targets:Vec<_>=self.sessions.iter().map(|sess|{
                let eff=effective_volume(&self.ducking,&self.peak_guard,&sess.app_key,sess.volume);
                (sess.device_id.clone(),sess.session_id.clone(),crate::recovery_native_identity::raw_control_id(&sess.volume_iface),(sess.volume-eff>0.002).then(||ui_to_linear(eff)))
            }).collect();
            recovery.gain_targets(&targets);
            return;
        }
        for sess in &mut self.sessions {
            let eff = effective_volume(&self.ducking, &self.peak_guard, &sess.app_key, sess.volume);
            let attenuate = sess.volume - eff > 0.002;
            match self.attenuated.get_mut(&sess.session_id) {
                Some(att) => {
                    if attenuate {
                        att.restore_retry = Default::default();
                        if (att.applied_volume - eff).abs() > 0.002
                            && write_session_volume(&sess.volume_iface, eff).is_ok()
                        {
                            att.applied_volume = eff;
                        }
                        att.user_volume = sess.volume;
                    } else {
                        // Failure must not discard ownership or the crash
                        // journal entry. Retry on later ticks; avoid flooding
                        // logs while the same device remains unresponsive.
                        att.user_volume = sess.volume;
                        let result = att.restore_retry.record(write_session_volume(&sess.volume_iface, sess.volume));
                        if result.confirmed {
                            self.attenuated.remove(&sess.session_id);
                        } else if let Some(err) = result.first_error {
                            tracing::warn!("restore {} unconfirmed; keeping recovery entry: {err}", sess.app_key);
                        }
                    }
                }
                None => {
                    if attenuate && write_session_volume(&sess.volume_iface, eff).is_ok() {
                        self.attenuated.insert(
                            sess.session_id.clone(),
                            AttenuatedSession {
                                app_key: sess.app_key.clone(),
                                user_volume: sess.volume,
                                applied_volume: eff,
                                restore_retry: Default::default(),
                            },
                        );
                    }
                }
            }
        }
    }

    /// Writes the user's level for every session of `app_key` (through the gain stack).
    fn write_app_user_volume(&mut self, app_key: &str, user: f32) -> bool {
        let mut confirmed=true;
        let user = user.clamp(0.0, 1.0);
        let eff = effective_volume(&self.ducking, &self.peak_guard, app_key, user);
        for sess in &mut self.sessions {
            if sess.app_key != app_key {
                continue;
            }
            #[cfg(feature="recovery-v2-native")]
            if let Some(recovery)=&mut self.recovery {
                let Some(intended)=recovery_v2::schema::NativeValue::volume(ui_to_linear(user))else{confirmed=false;continue;};
                let (scope,guid)=recovery.manual_context(&sess.device_id,&sess.session_id,crate::recovery_native_identity::raw_control_id(&sess.volume_iface),intended);
                let context=guid.as_ref().map_or(std::ptr::null(),|g|g as *const _);
                match unsafe{sess.volume_iface.SetMasterVolume(ui_to_linear(user),context)} {
                    Ok(())=>{
                        match unsafe{sess.volume_iface.GetMasterVolume()}.ok().filter(|v|recovery_v2::schema::NativeValue::volume(*v).is_some()){
                            Some(actual)=>{sess.volume=linear_to_ui(actual); if recovery_v2::schema::NativeValue::volume(actual)==Some(intended){recovery.manual_succeeded(scope.as_ref());}else{confirmed=false;}}
                            None=>confirmed=false,
                        }
                    }
                    Err(e)=>{confirmed=false;tracing::warn!("manual app volume write unconfirmed: {e}");},
                }
                continue;
            }
            sess.volume = user;
            if write_session_volume(&sess.volume_iface, eff).is_ok() {
                if let Some(att) = self.attenuated.get_mut(&sess.session_id) {
                    att.user_volume = user;
                    att.applied_volume = eff;
                }
            } else {confirmed=false;}
        }
        confirmed
    }

    /// Ends all ducking / peak limiting / solo and puts every app back at the user's level.
    fn release_all_attenuation(&mut self) {
        self.process_peak.cancel();
        self.ducking.reset();
        self.peak_guard.reset();
        self.apply_gain_stack();
        self.restore_solo_if_active();
        self.park_vanished_attenuations();
        self.sync_journal(true);
        if let Some(ref writer) = self.journal {
            writer.flush_blocking();
        }
    }

    fn build_journal(&self) -> VolumeJournal {
        let mut j = self.pending_restore.clone();
        for att in self.attenuated.values() {
            j.app_volumes.insert(att.app_key.clone(), att.user_volume);
        }
        if !self.soloed_apps.is_empty() {
            for (key, &was_muted) in &self.pre_solo_mutes {
                if !was_muted && !self.soloed_apps.contains(key) {
                    j.app_mutes.insert(key.clone(), false);
                }
            }
        }
        j
    }

    /// Persists the crash journal: immediately when the set of affected apps changes, otherwise
    /// at most twice a second (fader drags while ducked).
    fn sync_journal(&mut self, force: bool) {
        if self.journal.is_none() {
            return;
        }
        let next = self.build_journal();
        if next == self.last_journal {
            return;
        }
        let keys_changed = !next.app_volumes.keys().eq(self.last_journal.app_volumes.keys())
            || next.app_mutes != self.last_journal.app_mutes;
        if force || keys_changed || self.last_journal_submit.elapsed() >= Duration::from_millis(500)
        {
            if let Some(ref writer) = self.journal {
                writer.submit(next.clone());
            }
            self.last_journal = next;
            self.last_journal_submit = Instant::now();
        }
    }

    /// Only opted-in selected app sessions with fresh, single-owner,
    /// active render evidence can authorize a process loopback lease.
    fn isolated_app_level(&mut self) -> Option<(AppMeterStatus, f32)> {
        let config = &self.ducking.config;
        if !config.enabled || !process_peak::is_app_source(&config.trigger_app_key) {
            self.process_peak.cancel();
            return None;
        }
        let app_key = config.trigger_app_key.clone();
        let config_epoch = self.app_meter_context.lock().generation;
        let config_generation = config_epoch.to_string();
        let status = |state,generation:u64| AppMeterStatus { app_key: app_key.clone(), state, config_generation:config_generation.clone(), generation:generation.to_string() };
        if !config.isolated_app_meter {
            let generation=self.process_peak.cancel();
            return Some((status(AppMeterState::ConsentRequired,generation), 0.0));
        }

        let Some(scan)=self.isolated_scan.as_ref().filter(|s| s.current(config_epoch,Instant::now(),self.endpoint_dirty.load(Ordering::Acquire))) else {
            let generation=self.process_peak.cancel();
            return Some((status(AppMeterState::Ambiguous,generation),0.0));
        };
        let mut roots = Vec::new();
        let mut excluded = Vec::new();
        let mut blocked = scan.blocked_pids.clone();
        let mut ambiguous = false;
        for s in &scan.sessions {
            let excluded_evidence = match s.meter.process_source(s.pid, s.is_system_sounds) {
                Ok(ProcessSource::Inactive) => continue,
                Ok(ProcessSource::VerifiedExcludedActive) => true,
                Err(()) => { ambiguous = true; break; }
                Ok(ProcessSource::VerifiedActive) => false,
            };
            if s.is_system_service { ambiguous = true; break; }
            // Never authorize from a stale/guessed PID. Do not rely on a
            // positive COM scalar; a silent app may have active streams.
            let Some(identity) = &s.isolated_identity else { ambiguous = true; break; };
            let endpoint = self.render_session_managers.iter().find(|slot| slot.device_id == s.device_id)
                .and_then(|slot| slot.volume_iface.as_ref());
            let session_muted = unsafe { s.volume_iface.GetMute() }.ok().map(|v| v.as_bool());
            let session_gain = unsafe { s.volume_iface.GetMasterVolume() }.ok().filter(|v| v.is_finite());
            let endpoint_muted = endpoint.and_then(|v| unsafe {v.GetMute()}.ok()).map(|v|v.as_bool());
            let endpoint_gain = endpoint.and_then(|v| unsafe {v.GetMasterVolumeLevelScalar()}.ok()).filter(|v|v.is_finite());
            match (session_muted, session_gain, endpoint_muted, endpoint_gain) {
                (Some(m), Some(g), Some(em), Some(eg)) if m || em || g <= 0.0 || eg <= 0.0 => { blocked.insert(s.pid); }
                (Some(false), Some(_), Some(false), Some(_)) => {
                    if excluded_evidence { excluded.push(identity.clone()); }
                    else { roots.push(identity.clone()); }
                }
                _ => { ambiguous = true; break; }
            }
        }
        // A process stream may include several sessions. If some are muted
        // and others not, or a PID is also associated with another app, a
        // process-wide peak cannot safely be attributed to an audible source.
        ambiguous |= roots.iter().any(|r| blocked.contains(&r.pid));
        if ambiguous {
            let generation=self.process_peak.cancel();
            return Some((status(AppMeterState::Ambiguous,generation), 0.0));
        }
        if roots.is_empty() {
            let generation=self.process_peak.cancel();
            return Some((status(AppMeterState::WaitingForApp,generation), 0.0));
        }
        let Some(plan) = process_peak::Plan::with_excluded_evidence(&app_key, roots, excluded, blocked.into_iter().collect()) else {
            let generation=self.process_peak.cancel();
            return Some((status(AppMeterState::Ambiguous,generation), 0.0));
        };
        let (state, peak, generation) = self.process_peak.update(Some(plan));
        Some((status(state,generation), peak))
    }

    fn read_meter_frame(&mut self) -> MeterFrame {
        let master_peak = self
            .render_meter
            .as_ref()
            .and_then(|m| unsafe { m.GetPeakValue() }.ok())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);

        let mic_peak = self
            .capture_meter
            .as_ref()
            .and_then(|m| unsafe { m.GetPeakValue() }.ok())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);

        let mut input_peaks: HashMap<String, f32> = HashMap::new();
        for slot in &self.capture_device_meters {
            let p = slot
                .meter_iface
                .as_ref()
                .and_then(|m| unsafe { m.GetPeakValue() }.ok())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            input_peaks.insert(format!("input::{}", slot.device_id), p);
        }

        let log = self.next_meter_log.is_some_and(|at| Instant::now() >= at);
        let mut peaks = SessionPeaks::default();
        let mut output_peaks = HashMap::new();
        let mut samples = Vec::with_capacity(self.sessions.len());
        for slot in &self.render_session_managers {
            let bus_peak = || {
                slot.meter_iface.as_ref()
                    .and_then(|m| unsafe { m.GetPeakValue() }.ok())
                    .filter(|p| p.is_finite())
            };
            let muted = if Some(slot.device_id.as_str()) == self.active_render_id.as_deref() {
                self.master_muted
            } else {
                self.outputs.iter().any(|out| out.id == slot.device_id && out.muted)
            };
            let mut before = bus_peak();
            let mut after = None;
            // Re-read once if the audio engine advanced during the comparison.
            for attempt in 0..2 {
                samples.clear();
                for s in self.sessions.iter().filter(|s| s.device_id == slot.device_id) {
                    samples.push((s, s.meter.read(s.pid, s.is_system_sounds, s.muted || muted)));
                }
                if samples.iter().filter(|(_, m)| m.peak() > 0.0).nth(1).is_none() {
                    break;
                }
                after = bus_peak();
                if attempt == 1 || before == after || before.is_none() || after.is_none() {
                    break;
                }
                before = after;
            }
            output_peaks.insert(
                format!("output::{}", slot.device_id),
                before.unwrap_or_default().clamp(0.0, 1.0),
            );
            for (s, sample) in &samples {
                let others = samples.iter().map(|(other, m)| (other.app_key.as_str(), m.peak()));
                let result = sample.playback(&s.app_key, before, after, others);
                if log {
                    sample.log(s, result);
                }
                peaks.add(
                    &self.ducking, &s.app_key, &s.session_id, &s.device_id,
                    result.unwrap_or_default(),
                );
            }
        }
        let isolated_level = self.isolated_app_level();
        let app_meter_status = if let Some((status, peak)) = isolated_level {
            // Same verified group peak for the trigger, UI and Peak Guard.
            // Never invent an individual-session peak from a process mix.
            peaks.isolate_app(&status.app_key, status.state, peak);
            Some(status)
        } else { None };
        let trig = self.ducking.config.trigger_app_key.as_str();
        let trigger_peak = peaks.trigger(trig, mic_peak, &input_peaks);
        if log {
            self.next_meter_log = Some(Instant::now() + Duration::from_secs(1));
            if let Some(status) = &app_meter_status {
                // No process-loopback-derived levels are logged/persisted.
                tracing::debug!(trigger = trig, state = ?status.state, "selected app level status");
            } else {
                tracing::debug!(trigger = trig, trigger_peak, threshold = self.ducking.config.threshold,
                    enabled = self.ducking.config.enabled, "ducking meter");
            }
        }

        MeterFrame {
            master_peak,
            mic_peak,
            trigger_peak,
            ducking_active: self.ducking.is_ducking,
            app_meter_status,
            groups: peaks.apps.clone(),
            app_peaks: peaks.apps,
            output_peaks,
            input_peaks,
            sessions: peaks.sessions,
        }
    }

    fn advance_scene_fade(&mut self, dt: Duration) -> bool {
        #[cfg(feature="recovery-v2-native")]
        if self.scene_fade_automatic&&self.recovery.as_ref().is_some_and(|r|!r.allow_automatic_profile()){
            self.scene_fade=None;
            return false;
        }
        let Some(ref mut fade) = self.scene_fade else {
            return false;
        };
        let (master_vol, smooth, finished) = fade.sample(dt);
        let app_targets: Vec<(String, f32)> = fade
            .app_fades
            .iter()
            .map(|(k, &(start, end))| (k.clone(), start + (end - start) * smooth))
            .collect();

        if let Some(ref ep) = self.render_volume {
            if (self.master_volume - master_vol).abs() > 0.002 {
                let _ = unsafe { ep.SetMasterVolumeLevelScalar(master_vol, std::ptr::null()) };
                self.master_volume = master_vol;
            }
        }
        for (app_key, target_ui) in app_targets {
            let needs_write = self
                .sessions
                .iter()
                .any(|s| s.app_key == app_key && (s.volume - target_ui).abs() > 0.002);
            if needs_write {
                self.write_app_user_volume(&app_key, target_ui);
            }
        }

        if finished {
            self.scene_fade = None;
        }
        true
    }

    fn tick_sleep_fade(&mut self, dt: Duration) -> (bool, bool) {
        let Some(ref mut sleep) = self.sleep_fade else {
            return (false, false);
        };
        let prev_rem = sleep.remaining_seconds();
        let res = sleep.advance(dt, self.master_volume);
        let next_rem = sleep.remaining_seconds();
        let mut changed_ui = prev_rem != next_rem;

        if let Some((target_master, done)) = res {
            if let Some(ref ep) = self.render_volume {
                if (self.master_volume - target_master).abs() > 0.002 {
                    let _ =
                        unsafe { ep.SetMasterVolumeLevelScalar(target_master, std::ptr::null()) };
                    self.master_volume = target_master;
                    changed_ui = true;
                }
            }
            if done {
                if let Some(ref ep) = self.render_volume {
                    let _ = unsafe { ep.SetMute(true, std::ptr::null()) };
                    self.master_muted = true;
                }
                self.sleep_fade = None;
                return (true, true);
            }
            return (true, changed_ui);
        }
        (false, changed_ui)
    }

    fn build_snapshot(&mut self) -> AudioSnapshot {
        self.build_snapshot_inner(true)
    }

    /// No meters, no ducking, no limiter, nothing on screen: poll slowly.
    /// Apps Peak Guard has just started pulling down that the user has not been told about in the
    /// last few minutes: (app_key, app_name, gain).
    /// One OSD hint when Auto-Ducking starts a new conversation: which app went down, by how much
    /// and why. Silent during a running call (ducking flips with every phrase) and for the manual
    /// hold key, and never more often than every 30 s.
    fn take_duck_hint(&mut self, ducking_changed: bool) -> Option<serde_json::Value> {
        let now = Instant::now();
        let due = duck_hint_due(
            now,
            self.duck_last_active,
            self.duck_hint_shown,
            ducking_changed && self.ducking.is_ducking && !self.ducking.manual_hold,
        );
        if self.ducking.is_ducking {
            self.duck_last_active = Some(now);
        }
        if !due {
            return None;
        }

        let level = self.ducking.config.duck_level.clamp(0.0, 1.0);
        let mut apps: Vec<(&str, &str, f32)> = Vec::new();
        for sess in &self.sessions {
            if sess.is_system_sounds
                || sess.muted
                || !self.ducking.is_app_ducked(&sess.app_key)
                || apps.iter().any(|(k, _, _)| *k == sess.app_key)
            {
                continue;
            }
            let (base, target) = (sess.volume.clamp(0.0, 1.0), sess.volume.clamp(0.0, 1.0).min(level));
            if base <= 0.01 || base - target < 0.005 {
                continue;
            }
            let db = 20.0 * (ui_to_linear(target).max(1e-4) / ui_to_linear(base)).log10();
            apps.push((&sess.app_key, &sess.app_name, db));
        }
        apps.sort_by(|a, b| a.2.total_cmp(&b.2));
        let (_, app_name, db) = *apps.first()?;

        let trigger = self.ducking.config.trigger_app_key.as_str();
        let (trigger_kind, trigger_name) = if trigger == "__mic__" || trigger.starts_with("input::") {
            ("mic", String::new())
        } else if let Some(dev_id) = trigger.strip_prefix("output::") {
            let name = self
                .outputs
                .iter()
                .find(|d| d.id == dev_id)
                .map(|d| crate::icon_extractor::clean_device_display_name(&d.name))
                .unwrap_or_default();
            ("device", name)
        } else {
            let name = self
                .sessions
                .iter()
                .find(|s| s.app_key == trigger)
                .map(|s| s.app_name.clone())
                .unwrap_or_else(|| trigger.trim_end_matches(".exe").to_string());
            ("app", name)
        };
        self.duck_hint_shown = Some(now);
        Some(serde_json::json!({
            "app_name": app_name,
            "more": apps.len() - 1,
            "db": db,
            "trigger_kind": trigger_kind,
            "trigger_name": trigger_name,
        }))
    }

    fn take_ear_guard_notices(&mut self) -> Vec<(String, String, f32)> {
        /// Below this gain (about -1 dB) the reduction is worth a notice.
        const NOTICE_GAIN: f32 = 0.89;
        const REPEAT_AFTER: Duration = Duration::from_secs(300);
        let mut out: Vec<(String, String, f32)> = Vec::new();
        for sess in &self.sessions {
            if sess.is_system_sounds || out.iter().any(|(k, _, _)| *k == sess.app_key) {
                continue;
            }
            if !self.peak_guard.is_app_clamping(&sess.app_key) {
                continue;
            }
            let gain = self.peak_guard.gain(&sess.app_key);
            if gain > NOTICE_GAIN {
                continue;
            }
            if self
                .ear_guard_notified
                .get(&sess.app_key)
                .is_some_and(|at| at.elapsed() < REPEAT_AFTER)
            {
                continue;
            }
            self.ear_guard_notified
                .insert(sess.app_key.clone(), Instant::now());
            out.push((sess.app_key.clone(), sess.app_name.clone(), gain));
        }
        out
    }

    fn is_idle(&self) -> bool {
        !self.is_ui_visible()
            && !self.ducking.config.enabled
            && !self.ducking.manual_hold
            && !self.ducking.is_ducking
            && !self.peak_guard.config.enabled
            && self.scene_fade.is_none()
            && self.attenuated.is_empty()
    }

    fn meter_interval(&self) -> Duration {
        #[cfg(feature="recovery-v2-native")]
        if self.recovery.as_ref().is_some_and(|r|r.needs_service()) {return Duration::from_millis(5);}
        if self.is_idle() {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(16)
        }
    }

    fn topology_interval(&self) -> Duration {
        // New sessions must be caught quickly when FlowMix applies levels to them
        // (Safe New-App Ceiling, pinned apps, crash-journal restore).
        let watches_new_apps = self.safe_new_app_ceiling.is_some()
            || !self.pinned_apps.is_empty()
            || !self.pending_restore.is_empty();
        if self.is_idle() && !watches_new_apps {
            Duration::from_millis(1000)
        } else {
            Duration::from_millis(350)
        }
    }

    /// Emits `audio://sessions` without base64 icons; icons for apps the webviews have not seen
    /// yet go once through `audio://icons` (app_key → data URL).
    fn emit_sessions(&mut self, app: &tauri::AppHandle, snap: &AudioSnapshot) {
        let mut new_icons: HashMap<String, String> = HashMap::new();
        for g in &snap.groups {
            if self.emitted_icon_keys.contains(&g.app_key) {
                continue;
            }
            let icon = self
                .pinned_apps
                .get(&g.app_key)
                .and_then(|p| p.icon_base64.clone())
                .or_else(|| {
                    if g.exe_path.is_empty() || g.app_key == "__system_sounds__" {
                        None
                    } else {
                        self.icon_cache.get_or_extract(&g.exe_path)
                    }
                });
            if let Some(icon) = icon {
                self.emitted_icon_keys.insert(g.app_key.clone());
                new_icons.insert(g.app_key.clone(), icon);
            }
        }
        if !new_icons.is_empty() {
            let _ = app.emit("audio://icons", &new_icons);
        }
        let _ = app.emit("audio://sessions", snap);
    }

    fn build_snapshot_inner(&mut self, with_icons: bool) -> AudioSnapshot {
        let mut grouped_map: HashMap<String, Vec<&LiveSession>> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for s in &self.sessions {
            if !grouped_map.contains_key(&s.app_key) {
                order.push(s.app_key.clone());
            }
            grouped_map.entry(s.app_key.clone()).or_default().push(s);
        }

        let default_id = self.active_render_id.clone();
        let mut groups = Vec::new();
        let mut active_app_keys: HashSet<String> = HashSet::new();

        for app_key in order {
            let items = &grouped_map[&app_key];
            let any_sys_svc = items.iter().all(|i| i.is_system_service);
            if display_group_hidden(
                self.hidden_app_keys.contains(&app_key),
                self.hide_system_apps,
                any_sys_svc,
            ) {
                continue;
            }

            active_app_keys.insert(app_key.clone());
            // Prefer primary session whose exe filename matches app_key (e.g. steam.exe over steamwebhelper.exe)
            let preferred_icon_sess = items
                .iter()
                .find(|i| {
                    !i.exe_path.is_empty()
                        && i.exe_path.to_ascii_lowercase().ends_with(&app_key)
                })
                .copied()
                .unwrap_or(items[0]);

            // Prefer active session on non-microphone output as primary device badge
            let primary_dev_sess = items
                .iter()
                .find(|i| {
                    i.is_active_session && !i.device_name.to_ascii_lowercase().contains("microphone")
                })
                .or_else(|| items.iter().find(|i| i.is_active_session))
                .copied()
                .unwrap_or(items[0]);

            let distinct_devices: HashSet<&str> = items.iter().map(|i| i.device_id.as_str()).collect();
            let device_count = distinct_devices.len();
            let base_badge = short_device_badge(&primary_dev_sess.device_name);
            let short_device_name = if device_count > 1 {
                format!("{base_badge} +{}", device_count - 1)
            } else {
                base_badge
            };

            let avg_vol = items.iter().map(|i| i.volume).sum::<f32>() / (items.len() as f32);
            let all_muted = items.iter().all(|i| i.muted);
            let is_pinned = self.pinned_apps.contains_key(&app_key);
            let is_locked = self.locked_app_keys.contains(&app_key);
            let is_soloed = self.soloed_apps.contains(&app_key);
            let icon_base64 = if !with_icons || preferred_icon_sess.is_system_sounds {
                None
            } else {
                self.icon_cache.get_or_extract(&preferred_icon_sess.exe_path)
            };
            let is_ducked = self.ducking.is_app_ducked(&app_key);
            let group_balance = *self.app_balances.get(&app_key).unwrap_or(&0.0);
            let dca_group = self.dca_groups.get(&app_key).cloned();
            let is_peak_guarded = self.peak_guard.is_app_guarded(&app_key);
            let peak_guard_active = self.peak_guard.is_app_clamping(&app_key);
            let is_default_device = items
                .iter()
                .any(|i| default_id.as_deref() == Some(i.device_id.as_str()));

            let sub_sessions = items
                .iter()
                .map(|s| AudioSessionItem {
                    session_id: s.session_id.clone(),
                    pid: s.pid,
                    display_name: s.display_name.clone(),
                    volume: s.volume,
                    muted: s.muted,
                    is_ducked,
                    is_system_sounds: s.is_system_sounds,
                    device_id: s.device_id.clone(),
                    device_name: s.device_name.clone(),
                    short_device_name: short_device_badge(&s.device_name),
                    is_active_session: s.is_active_session,
                })
                .collect();

            groups.push(AppChannelGroup {
                group_id: app_key.clone(),
                app_key,
                exe_path: preferred_icon_sess.exe_path.clone(),
                app_name: preferred_icon_sess.app_name.clone(),
                icon_base64,
                device_id: primary_dev_sess.device_id.clone(),
                device_name: primary_dev_sess.device_name.clone(),
                short_device_name,
                device_count,
                is_default_device,
                is_active: true,
                is_pinned,
                is_locked,
                is_system_service: any_sys_svc,
                is_muted: all_muted,
                is_soloed,
                is_ducked,
                dca_group,
                is_peak_guarded,
                peak_guard_active,
                volume: avg_vol.clamp(0.0, 1.0),
                balance: group_balance,
                sessions: sub_sessions,
            });
        }

        // Append pinned apps that are not currently running (unless hidden).
        let mut inactive_pinned: Vec<&PinnedAppConfig> = self
            .pinned_apps
            .values()
            .filter(|p| {
                !active_app_keys.contains(&p.app_key)
                    && !display_group_hidden(
                        self.hidden_app_keys.contains(&p.app_key),
                        self.hide_system_apps,
                        is_background_service_exe(&p.app_key),
                    )
            })
            .collect();
        inactive_pinned.sort_by(|a, b| a.app_name.cmp(&b.app_name));

        let def_dev_name = default_id
            .as_deref()
            .and_then(|id| self.outputs.iter().find(|d| d.id == id))
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "Default Output".to_string());

        for p in inactive_pinned {
            let icon = if with_icons {
                p.icon_base64
                    .clone()
                    .or_else(|| self.icon_cache.get_or_extract(&p.exe_path))
            } else {
                None
            };
            groups.push(AppChannelGroup {
                group_id: format!("{}::pinned", p.app_key),
                app_key: p.app_key.clone(),
                exe_path: p.exe_path.clone(),
                app_name: p.app_name.clone(),
                icon_base64: icon,
                device_id: default_id.clone().unwrap_or_default(),
                device_name: def_dev_name.clone(),
                short_device_name: "OFFLINE".to_string(),
                device_count: 0,
                is_default_device: true,
                is_active: false,
                is_pinned: true,
                is_locked: self.locked_app_keys.contains(&p.app_key),
                is_system_service: is_background_service_exe(&p.app_key),
                is_muted: p.muted,
                is_soloed: self.soloed_apps.contains(&p.app_key),
                is_ducked: false,
                dca_group: self.dca_groups.get(&p.app_key).cloned(),
                is_peak_guarded: self.peak_guard.is_app_guarded(&p.app_key),
                peak_guard_active: false,
                volume: p.volume.clamp(0.0, 1.0),
                balance: *self.app_balances.get(&p.app_key).unwrap_or(&0.0),
                sessions: Vec::new(),
            });
        }

        let order_index: HashMap<&str, usize> = self
            .channel_order
            .iter()
            .enumerate()
            .map(|(i, k)| (k.as_str(), i))
            .collect();

        groups.sort_by(|a, b| {
            let a_ord = order_index.get(a.app_key.as_str()).copied();
            let b_ord = order_index.get(b.app_key.as_str()).copied();
            match (a_ord, b_ord) {
                (Some(ia), Some(ib)) => ia.cmp(&ib),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => {
                    let a_sys = a.app_key == "__system_sounds__";
                    let b_sys = b.app_key == "__system_sounds__";
                    match (a.is_active, b.is_active) {
                        (true, false) => std::cmp::Ordering::Less,
                        (false, true) => std::cmp::Ordering::Greater,
                        _ => match (a_sys, b_sys) {
                            (false, true) => std::cmp::Ordering::Less,
                            (true, false) => std::cmp::Ordering::Greater,
                            _ => a
                                .app_name
                                .to_ascii_lowercase()
                                .cmp(&b.app_name.to_ascii_lowercase()),
                        },
                    }
                }
            }
        });

        AudioSnapshot {
            runtime_audio_revision: snapshot_state::next_revision(),
            outputs: self.outputs.clone(),
            inputs: self.inputs.clone(),
            default_output_id: self.active_render_id.clone(),
            default_input_id: self.active_capture_id.clone(),
            master_volume: self.master_volume,
            master_muted: self.master_muted,
            default_input_muted: self.default_input_muted,
            groups,
            active_profile_id: self.active_profile_id.clone(),
            ducking_active: self.ducking.is_ducking,
            per_app_routing_supported: self.policy_router.is_supported(),
            com_apartment: "COINIT_MULTITHREADED (MTA)".to_string(),
            sleep_fade_remaining_sec: self.sleep_fade.as_ref().map(|s| s.remaining_seconds()),
        }
    }

    fn set_default_device(&mut self, device_id: &str, flow: DeviceFlow) -> Result<(), String> {
        // Change the preference only after the explicit setter succeeds; an
        // input choice must never become an automatic render-output target.
        let windows_flow=match flow { DeviceFlow::Render => eRender, DeviceFlow::Capture => eCapture };
        set_default_endpoint_policy(&self.enumerator,windows_flow,device_id)?;
        if flow == DeviceFlow::Render {
            self.output_restore.selected(device_id);
        }
        self.reconnect_endpoints_if_changed(true);
        self.refresh_devices_and_sessions();
        Ok(())
    }

    /// Doctor fixes calls only. Never change Console or Multimedia capture preferences.
    fn set_communications_input(&mut self, expected_id: &str, device_id: &str) -> Result<(), String> {
        self.refresh_devices_and_sessions();
        let current = get_default_device_id_for_role(&self.enumerator, eCapture, eCommunications);
        if current.as_deref() != Some(expected_id)
            || !self.inputs.iter().any(|d| d.id == expected_id)
            || !self.inputs.iter().any(|d| d.id == device_id)
            || expected_id == device_id
        {
            return Err("Communications microphones changed; run Audio Doctor again".into());
        }
        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        policy_com::set_default_endpoint(PCWSTR(wide.as_ptr()), eCommunications)?;
        if get_default_device_id_for_role(&self.enumerator, eCapture, eCommunications).as_deref() != Some(device_id) {
            return Err("Windows did not confirm the communications microphone change".into());
        }
        Ok(())
    }

    fn set_app_output_device(
        &mut self,
        app_key: &str,
        device_id: Option<&str>,
    ) -> Result<(), String> {
        // Explicit manual action always supersedes automation, including a same-value choice.
        self.profile_routes.manual_override(app_key);
        if !self.policy_router.is_supported() {
            return Err("Per-app audio routing is not supported on this Windows build".into());
        }
        self.reconnect_endpoints_if_changed(true);
        let result=profile_route_io::apply_manual(&self.enumerator, &self.render_session_managers,
            &self.policy_router, app_key, device_id);
        self.route_cache.clear();
        self.delayed_refresh_at = Some(Instant::now() + Duration::from_millis(120));
        self.refresh_devices_and_sessions();
        result
    }

    fn reconcile_profile_routes(&mut self, app: Option<&tauri::AppHandle>) {
        if self.profile_routes.tick(&self.enumerator,&self.render_session_managers,&self.policy_router,false) {
            self.route_cache.clear();
            self.delayed_refresh_at=Some(Instant::now()+Duration::from_millis(120));
            self.force_emit=true;
        }
        if let Some(report)=self.profile_routes.take_report() {
            if let Some(app)=app { let _=app.emit("profile_routes://status",&report); }
        }
    }

    fn restore_profile_routes_for_shutdown(&mut self,app:Option<&tauri::AppHandle>) -> Vec<ProfileRouteStatus> {
        self.profile_routes.shutdown(&self.enumerator,&self.render_session_managers,&self.policy_router);
        if let Some(report)=self.profile_routes.take_report() {
            if let Some(app)=app { let _=app.emit("profile_routes://status",&report); }
        }
        self.profile_routes.status()
    }

    fn set_master_volume(&mut self, volume: f32) -> Result<(), String> {
        self.scene_fade = None;
        let clamped = volume.clamp(0.0, 1.0);
        if let Some(ref mut sleep) = self.sleep_fade {
            if sleep.fading_started {
                self.sleep_fade = None;
            } else {
                sleep.start_master = clamped;
            }
        }
        if let Some(ref vol) = self.render_volume {
            unsafe { vol.SetMasterVolumeLevelScalar(clamped, std::ptr::null()) }
                .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
            self.master_volume = clamped;
            Ok(())
        } else {
            Err("No active default render endpoint".to_string())
        }
    }

    fn set_master_mute(&mut self, muted: bool) -> Result<(), String> {
        if let Some(ref vol) = self.render_volume {
            unsafe { vol.SetMute(muted, std::ptr::null()) }
                .map_err(|e| format!("SetMute failed: {e}"))?;
            self.master_muted = muted;
            Ok(())
        } else {
            Err("No active default render endpoint".to_string())
        }
    }

    fn set_input_mute(&mut self, muted: bool) -> Result<(), String> {
        if let Some(ref vol) = self.capture_volume {
            unsafe { vol.SetMute(muted, std::ptr::null()) }
                .map_err(|e| format!("Capture SetMute failed: {e}"))?;
            self.default_input_muted = muted;
            if let Some(ref active_in) = self.active_capture_id {
                if let Some(d) = self.inputs.iter_mut().find(|d| &d.id == active_in) {
                    d.muted = muted;
                }
            }
            Ok(())
        } else {
            Err("No active default capture endpoint".to_string())
        }
    }

    fn set_device_volume(
        &mut self,
        device_id: &str,
        flow: DeviceFlow,
        volume: f32,
    ) -> Result<(), String> {
        let clamped = volume.clamp(0.0, 1.0);
        match flow {
            DeviceFlow::Render => {
                if self.active_render_id.as_deref() == Some(device_id) {
                    return self.set_master_volume(clamped);
                }
                let ep = self
                    .render_session_managers
                    .iter()
                    .find(|s| s.device_id == device_id)
                    .and_then(|s| s.volume_iface.as_ref())
                    .ok_or_else(|| "Render endpoint volume interface unavailable".to_string())?;
                unsafe { ep.SetMasterVolumeLevelScalar(clamped, std::ptr::null()) }
                    .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
                if let Some(d) = self.outputs.iter_mut().find(|d| d.id == device_id) {
                    d.volume = clamped;
                }
                Ok(())
            }
            DeviceFlow::Capture => {
                let ep = self
                    .capture_device_meters
                    .iter()
                    .find(|s| s.device_id == device_id)
                    .and_then(|s| s.volume_iface.as_ref())
                    .ok_or_else(|| "Capture endpoint volume interface unavailable".to_string())?;
                unsafe { ep.SetMasterVolumeLevelScalar(clamped, std::ptr::null()) }
                    .map_err(|e| format!("Capture SetMasterVolumeLevelScalar failed: {e}"))?;
                if let Some(d) = self.inputs.iter_mut().find(|d| d.id == device_id) {
                    d.volume = clamped;
                }
                Ok(())
            }
        }
    }

    fn set_device_mute(
        &mut self,
        device_id: &str,
        flow: DeviceFlow,
        muted: bool,
    ) -> Result<(), String> {
        match flow {
            DeviceFlow::Render => {
                if self.active_render_id.as_deref() == Some(device_id) {
                    self.set_master_mute(muted)?;
                    if let Some(d) = self.outputs.iter_mut().find(|d| d.id == device_id) {
                        d.muted = muted;
                    }
                    return Ok(());
                }
                let ep = self
                    .render_session_managers
                    .iter()
                    .find(|s| s.device_id == device_id)
                    .and_then(|s| s.volume_iface.as_ref())
                    .ok_or_else(|| "Render endpoint mute interface unavailable".to_string())?;
                unsafe { ep.SetMute(muted, std::ptr::null()) }
                    .map_err(|e| format!("SetMute failed: {e}"))?;
                if let Some(d) = self.outputs.iter_mut().find(|d| d.id == device_id) {
                    d.muted = muted;
                }
                Ok(())
            }
            DeviceFlow::Capture => {
                if self.active_capture_id.as_deref() == Some(device_id) {
                    return self.set_input_mute(muted);
                }
                let ep = self
                    .capture_device_meters
                    .iter()
                    .find(|s| s.device_id == device_id)
                    .and_then(|s| s.volume_iface.as_ref())
                    .ok_or_else(|| "Capture endpoint mute interface unavailable".to_string())?;
                unsafe { ep.SetMute(muted, std::ptr::null()) }
                    .map_err(|e| format!("Capture SetMute failed: {e}"))?;
                if let Some(d) = self.inputs.iter_mut().find(|d| d.id == device_id) {
                    d.muted = muted;
                }
                Ok(())
            }
        }
    }

    fn current_app_volume(&self, app_key: &str) -> Option<f32> {
        let mut sum = 0.0f32;
        let mut cnt = 0usize;
        for s in &self.sessions {
            if s.app_key == app_key {
                sum += s.volume;
                cnt += 1;
            }
        }
        if cnt > 0 {
            Some(sum / (cnt as f32))
        } else {
            self.pinned_apps.get(app_key).map(|p| p.volume)
        }
    }

    fn apply_single_app_volume(&mut self, app_key: &str, volume: f32) -> bool {
        if let Some(ref mut fade) = self.scene_fade {
            fade.app_fades.remove(app_key);
        }
        let clamped = volume.clamp(0.0, 1.0);
        let confirmed=self.write_app_user_volume(app_key, clamped);
        if let Some(pinned) = self.pinned_apps.get_mut(app_key) {
            pinned.volume = clamped;
        }
        confirmed
    }

    /// Resolve and write on the same COM worker. A disappeared pin, system process,
    /// DCA, solo, locked target or colliding app identity must not change anything.
    #[cfg(feature="local-control-v1")]
    fn local_app_write(&mut self, action:flowmix_local_control::Command)->flowmix_local_control::Result<()>{
        use flowmix_local_control::{Command,Failure};
        let key=match &action{
            Command::AppVolume{app_key,percent} if *percent<=100=>app_key,
            Command::AppMute{app_key,..}=>app_key,
            _=>return Err(Failure::new("invalid_request","Not an application write"))
        };
        if crate::shutdown_started(){return Err(Failure::new("not_ready","FlowMix is closing"))}
        flowmix_local_control::guard::writable(
            key,
            self.locked_app_keys.contains(key) || self.dca_groups.contains_key(key) || !self.soloed_apps.is_empty(),
            self.sessions.iter().map(|s|(s.app_key.as_str(),s.exe_path.as_str(),s.is_system_service||s.is_system_sounds))
        )?;
        let ok=match action{
            Command::AppVolume{app_key,percent}=>self.apply_single_app_volume(&app_key,percent as f32/100.0),
            Command::AppMute{app_key,muted}=>self.apply_single_app_mute(&app_key,muted),
            _=>unreachable!()
        };
        if ok{Ok(())}else{Err(Failure::new("outcome_unknown","One or more live session writes unconfirmed; inspect current value"))}
    }
    fn set_app_volume(&mut self, app_key: &str, volume: f32) -> Result<(), String> {
        let clamped = volume.clamp(0.0, 1.0);
        let prev_leader = self.current_app_volume(app_key).unwrap_or(clamped);
        let mut confirmed=self.apply_single_app_volume(app_key, clamped);

        if let Some(group_id) = self.dca_groups.get(app_key).cloned() {
            let peers: Vec<(String, f32)> = self
                .dca_groups
                .iter()
                .filter(|(k, g)| {
                    *g == &group_id && k.as_str() != app_key && !self.locked_app_keys.contains(*k)
                })
                .filter_map(|(k, _)| self.current_app_volume(k).map(|v| (k.clone(), v)))
                .collect();
            for (peer_key, peer_vol) in compute_dca_peer_volumes(prev_leader, clamped, &peers) {
                confirmed&=self.apply_single_app_volume(&peer_key, peer_vol);
            }
        }
        if confirmed{Ok(())}else{Err("one or more application volume writes unconfirmed".into())}
    }

    fn set_app_balance(&mut self, app_key: &str, balance: f32) -> Result<(), String> {
        let clamped = balance.clamp(-1.0, 1.0);
        let snapped = if clamped.abs() < 0.035 { 0.0 } else { clamped };
        if snapped == 0.0 {
            self.app_balances.remove(app_key);
        } else {
            self.app_balances.insert(app_key.to_string(), snapped);
        }
        for sess in &mut self.sessions {
            if sess.app_key == app_key {
                if let Some(ref ch_iface) = sess.channel_vol_iface {
                    let _ = apply_balance_to_iface(ch_iface, snapped);
                }
                sess.balance = snapped;
            }
        }
        Ok(())
    }

    fn set_session_volume(&mut self, session_id: &str, volume: f32) -> Result<(), String> {
        let clamped = volume.clamp(0.0, 1.0);
        for sess in &mut self.sessions {
            if sess.session_id == session_id {
                if let Some(ref mut fade) = self.scene_fade {
                    fade.app_fades.remove(&sess.app_key);
                }
                #[cfg(feature="recovery-v2-native")]
                if let Some(recovery)=&mut self.recovery {
                    let intended=recovery_v2::schema::NativeValue::volume(ui_to_linear(clamped)).ok_or_else(||"invalid volume".to_string())?;
                    let (scope,guid)=recovery.manual_context(&sess.device_id,&sess.session_id,crate::recovery_native_identity::raw_control_id(&sess.volume_iface),intended);
                    let context=guid.as_ref().map_or(std::ptr::null(),|g|g as *const _);
                    unsafe{sess.volume_iface.SetMasterVolume(ui_to_linear(clamped),context)}.map_err(|e|format!("ISimpleAudioVolume::SetMasterVolume failed: {e}"))?;
                    let actual=unsafe{sess.volume_iface.GetMasterVolume()}.ok().filter(|v|recovery_v2::schema::NativeValue::volume(*v).is_some()).ok_or_else(||"manual volume write readback unconfirmed".to_string())?;
                    sess.volume=linear_to_ui(actual);
                    if recovery_v2::schema::NativeValue::volume(actual)!=Some(intended){return Err("manual volume differs from requested value".into());}
                    recovery.manual_succeeded(scope.as_ref());
                    break;
                }
                let eff =
                    effective_volume(&self.ducking, &self.peak_guard, &sess.app_key, clamped);
                write_session_volume(&sess.volume_iface, eff)?;
                sess.volume = clamped;
                if let Some(att) = self.attenuated.get_mut(session_id) {
                    att.user_volume = clamped;
                    att.applied_volume = eff;
                }
                break;
            }
        }
        Ok(())
    }

    fn apply_single_app_mute(&mut self, app_key: &str, muted: bool) -> bool {
        let mut confirmed=true;
        for sess in &mut self.sessions {
            if sess.app_key == app_key {
                #[cfg(feature="recovery-v2-native")]
                if let Some(recovery)=&mut self.recovery {
                    let (scope,guid)=recovery.manual_context(&sess.device_id,&sess.session_id,crate::recovery_native_identity::raw_control_id(&sess.volume_iface),recovery_v2::schema::NativeValue::Mute(muted));
                    let context=guid.as_ref().map_or(std::ptr::null(),|g|g as *const _);
                    match unsafe{sess.volume_iface.SetMute(muted,context)} {
                        Ok(())=>{
                            match unsafe{sess.volume_iface.GetMute()}{
                                Ok(actual)=>{sess.muted=actual.as_bool();if sess.muted==muted{recovery.manual_succeeded(scope.as_ref());}else{confirmed=false;}}
                                Err(_)=>confirmed=false,
                            }
                        }
                        Err(e)=>{confirmed=false;tracing::warn!("manual app mute write unconfirmed: {e}");},
                    }
                    continue;
                }
                if unsafe{sess.volume_iface.SetMute(muted,std::ptr::null())}.is_ok(){sess.muted=muted;}else{confirmed=false;}
            }
        }
        if let Some(pinned) = self.pinned_apps.get_mut(app_key) {
            pinned.muted = muted;
        }
        confirmed
    }

    fn set_app_mute(&mut self, app_key: &str, muted: bool) -> Result<(), String> {
        let mut confirmed=self.apply_single_app_mute(app_key, muted);
        if self.soloed_apps.is_empty() {
            if let Some(group_id) = self.dca_groups.get(app_key).cloned() {
                let peer_keys: Vec<String> = self
                    .dca_groups
                    .iter()
                    .filter(|(k, g)| {
                        *g == &group_id
                            && k.as_str() != app_key
                            && !self.locked_app_keys.contains(*k)
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                for pk in peer_keys {
                    confirmed&=self.apply_single_app_mute(&pk, muted);
                }
            }
        }
        if confirmed{Ok(())}else{Err("one or more application mute writes unconfirmed".into())}
    }

    fn set_session_mute(&mut self, session_id: &str, muted: bool) -> Result<(), String> {
        for sess in &mut self.sessions {
            if sess.session_id == session_id {
                #[cfg(feature="recovery-v2-native")]
                if let Some(recovery)=&mut self.recovery {
                    let (scope,guid)=recovery.manual_context(&sess.device_id,&sess.session_id,crate::recovery_native_identity::raw_control_id(&sess.volume_iface),recovery_v2::schema::NativeValue::Mute(muted));
                    let context=guid.as_ref().map_or(std::ptr::null(),|g|g as *const _);
                    unsafe{sess.volume_iface.SetMute(muted,context)}.map_err(|e|format!("ISimpleAudioVolume::SetMute failed: {e}"))?;
                    sess.muted=unsafe{sess.volume_iface.GetMute()}.map_err(|e|format!("manual mute readback unconfirmed: {e}"))?.as_bool();
                    if sess.muted!=muted{return Err("manual mute differs from requested value".into());}
                    recovery.manual_succeeded(scope.as_ref());
                    break;
                }
                unsafe { sess.volume_iface.SetMute(muted, std::ptr::null()) }
                    .map_err(|e| format!("ISimpleAudioVolume::SetMute failed: {e}"))?;
                sess.muted = muted;
                break;
            }
        }
        Ok(())
    }

    fn set_app_solo(&mut self, app_key: &str, solo: bool) {
        #[cfg(feature="recovery-v2-native")]
        if let Some(recovery)=&mut self.recovery {
            if solo {self.soloed_apps.insert(app_key.to_string());}else{self.soloed_apps.remove(app_key);}
            recovery.set_solo(self.soloed_apps.iter().cloned().collect());
            return;
        }
        if solo {
            if self.soloed_apps.is_empty() {
                let mut seen: HashMap<String, bool> = HashMap::new();
                for sess in &self.sessions {
                    seen.entry(sess.app_key.clone())
                        .and_modify(|m| *m = *m && sess.muted)
                        .or_insert(sess.muted);
                }
                for (k, p) in &self.pinned_apps {
                    seen.entry(k.clone()).or_insert(p.muted);
                }
                self.pre_solo_mutes = seen;
            }
            self.soloed_apps.insert(app_key.to_string());

            let keys_to_mute: Vec<String> = self
                .sessions
                .iter()
                .map(|s| s.app_key.clone())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            for k in keys_to_mute {
                let should_mute = !self.soloed_apps.contains(&k);
                self.apply_single_app_mute(&k, should_mute);
            }
        } else {
            self.soloed_apps.remove(app_key);
            if self.soloed_apps.is_empty() {
                let restore = std::mem::take(&mut self.pre_solo_mutes);
                for (k, prev_muted) in restore {
                    self.apply_single_app_mute(&k, prev_muted);
                }
            } else {
                self.apply_single_app_mute(app_key, true);
            }
        }
    }

    fn restore_solo_if_active(&mut self) {
        #[cfg(feature="recovery-v2-native")]
        if let Some(recovery)=&mut self.recovery {
            self.soloed_apps.clear();
            recovery.set_solo(Default::default());
            return;
        }
        if !self.soloed_apps.is_empty() || !self.pre_solo_mutes.is_empty() {
            self.soloed_apps.clear();
            let restore = std::mem::take(&mut self.pre_solo_mutes);
            for (k, prev_muted) in restore {
                self.apply_single_app_mute(&k, prev_muted);
            }
        }
    }

    fn unmute_all_apps(&mut self) {
        #[cfg(feature="recovery-v2-native")]
        if let Some(recovery)=&mut self.recovery {recovery.set_solo(Default::default());}
        self.soloed_apps.clear();
        self.pre_solo_mutes.clear();
        let keys: Vec<String> = self
            .sessions
            .iter()
            .map(|s| s.app_key.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for k in keys {
            let _ = self.set_app_mute(&k, false);
        }
        for pinned in self.pinned_apps.values_mut() {
            pinned.muted = false;
        }
    }

    fn set_sleep_fade(&mut self, delay_seconds: Option<u32>) {
        self.sleep_fade = delay_seconds.map(|secs| SleepFadeState::new(secs, self.master_volume));
    }

    fn toggle_pin_app(&mut self, app_key: &str, pinned: bool) -> Vec<PinnedAppConfig> {
        if pinned {
            if let Some(sess) = self.sessions.iter().find(|s| s.app_key == app_key) {
                let icon = if sess.is_system_sounds {
                    None
                } else {
                    self.icon_cache.get_or_extract(&sess.exe_path)
                };
                self.pinned_apps.insert(
                    app_key.to_string(),
                    PinnedAppConfig {
                        app_key: sess.app_key.clone(),
                        exe_path: sess.exe_path.clone(),
                        app_name: sess.app_name.clone(),
                        volume: sess.volume,
                        muted: sess.muted,
                        icon_base64: icon,
                    },
                );
            }
        } else {
            self.pinned_apps.remove(app_key);
        }
        self.pinned_list()
    }

    fn pinned_list(&self) -> Vec<PinnedAppConfig> {
        let mut out: Vec<PinnedAppConfig> = self.pinned_apps.values().cloned().collect();
        out.sort_by(|a, b| a.app_name.cmp(&b.app_name));
        out
    }

    fn apply_profile(&mut self, profile: &AudioProfile,automatic:bool) -> Result<(), String> {
        #[cfg(feature="recovery-v2-native")]
        {
            if automatic&&self.recovery.as_ref().is_some_and(|r|!r.allow_automatic_profile()){
                return Err("automatic profile paused while audio recovery requires review".into());
            }
            self.scene_fade_automatic=automatic;
        }
        #[cfg(not(feature="recovery-v2-native"))]
        let _=automatic;
        if let Some(ref primary) = profile.output_device_id {
            // Use only configured outputs and a fresh complete render device list.
            // If both are missing (or enumeration failed) keep Windows' current output.
            if let Some(active)=profile_route_io::active_output_ids(&self.enumerator) {
                let chosen=if active.contains(&primary.to_ascii_lowercase()) {Some(primary)}
                    else {profile.fallback_output_device_id.as_ref().filter(|id| active.contains(&id.to_ascii_lowercase()))};
                if let Some(out_id)=chosen {
                    match set_default_endpoint_policy(&self.enumerator,eRender,out_id) {
                        Ok(()) => self.output_restore.selected(out_id),
                        Err(e) => tracing::warn!("Profile output change failed: {e}"),
                    }
                }
            }
        }
        if let Some(ref in_id) = profile.input_device_id {
            if self.inputs.iter().any(|d| &d.id == in_id) {
                if let Err(e)=set_default_endpoint_policy(&self.enumerator,eCapture,in_id) {
                    tracing::warn!("Profile input change failed: {e}");
                }
            }
        }
        self.reconnect_endpoints_if_changed(true);
        self.refresh_devices_and_sessions();

        let _ = self.set_master_mute(profile.master_muted);

        let mut app_fades = HashMap::new();
        for setting in &profile.app_settings {
            self.apply_single_app_mute(&setting.app_key, setting.muted);
            let _ = self.set_app_balance(&setting.app_key, setting.balance);
            let cur_ui = self
                .sessions
                .iter()
                .find(|s| s.app_key == setting.app_key)
                .map(|s| s.volume)
                .or_else(|| self.pinned_apps.get(&setting.app_key).map(|p| p.volume))
                .unwrap_or(1.0);
            let target_ui = setting.volume.clamp(0.0, 1.0);
            if let Some(pinned) = self.pinned_apps.get_mut(&setting.app_key) {
                pinned.volume = target_ui;
            }
            if (cur_ui - target_ui).abs() > 0.002 {
                app_fades.insert(setting.app_key.clone(), (cur_ui, target_ui));
            }
        }

        let master_target = profile.master_volume.clamp(0.0, 1.0);
        if (self.master_volume - master_target).abs() > 0.002 || !app_fades.is_empty() {
            self.scene_fade = Some(SceneFadeState {
                elapsed: Duration::ZERO,
                duration: Duration::from_millis(200),
                master_start: self.master_volume,
                master_target,
                app_fades,
            });
        } else {
            self.scene_fade = None;
        }

        self.process_peak.cancel();
        self.ducking.update_config(profile.ducking.clone());
        self.app_meter_context.lock().update(&self.ducking.config,true);
        self.active_profile_id = Some(profile.id.clone());
        self.active_profile_app_keys = profile
            .app_settings
            .iter()
            .map(|s| s.app_key.clone())
            .collect();
        Ok(())
    }

    fn resolve_foreground_app(&mut self) -> Option<(String, String, Option<String>)> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_invalid() {
            return None;
        }
        let mut fg_pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut fg_pid));
        }
        if fg_pid == 0 {
            return None;
        }

        let mut exe_path = get_process_image_path(fg_pid).unwrap_or_default();
        let mut resolved_pid = fg_pid;

        if exe_path
            .to_ascii_lowercase()
            .ends_with("applicationframehost.exe")
        {
            if let Some(child_pid) = find_uwp_child_pid(hwnd, fg_pid) {
                if let Some(child_path) = get_process_image_path(child_pid) {
                    exe_path = child_path;
                    resolved_pid = child_pid;
                }
            }
        }

        let (canonical_key, _) = if exe_path.is_empty() {
            (String::new(), String::new())
        } else {
            canonical_app_identity(&exe_path, "")
        };

        if let Some(sess) = self.sessions.iter().find(|s| {
            s.pid == resolved_pid || (!canonical_key.is_empty() && s.app_key == canonical_key)
        }) {
            let icon = if sess.is_system_sounds {
                None
            } else {
                self.icon_cache.get_or_extract(&sess.exe_path)
            };
            return Some((sess.app_key.clone(), sess.app_name.clone(), icon));
        }

        None
    }

    fn build_app_osd(
        &mut self,
        app_key: &str,
        name_fallback: &str,
        icon: Option<String>,
    ) -> OsdPayload {
        let matching: Vec<&LiveSession> =
            self.sessions.iter().filter(|s| s.app_key == app_key).collect();
        let volume = if matching.is_empty() {
            self.pinned_apps
                .get(app_key)
                .map(|p| p.volume)
                .unwrap_or(1.0)
        } else {
            matching.iter().map(|s| s.volume).sum::<f32>() / (matching.len() as f32)
        };
        let muted = if matching.is_empty() {
            self.pinned_apps
                .get(app_key)
                .map(|p| p.muted)
                .unwrap_or(false)
        } else {
            matching.iter().all(|s| s.muted)
        };
        let app_name = matching
            .first()
            .map(|s| s.app_name.clone())
            .unwrap_or_else(|| name_fallback.to_string());

        OsdPayload {
            title: app_name,
            subtitle: if muted {
                "MUTED".to_string()
            } else {
                format!("{}%", (volume * 100.0).round() as i32)
            },
            volume,
            muted,
            show_bar: true,
            icon_base64: icon,
            kind: "app".to_string(),
            timestamp_ms: now_ms(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_audio_engine(
    app_handle: Option<tauri::AppHandle>,
    initial_pinned: Vec<PinnedAppConfig>,
    initial_ducking: DuckingConfig,
    initial_profile_id: Option<String>,
    hide_system_apps: bool,
    hidden_app_keys: Vec<String>,
    locked_app_keys: Vec<String>,
    channel_order: Vec<String>,
    dca_groups: HashMap<String, String>,
    initial_peak_guard: PeakGuardConfig,
    auto_restore_output: bool,
    safe_new_app_ceiling: Option<f32>,
    active_profile_app_keys: Vec<String>,
) -> Result<AudioHandle, String> {
    let (tx, mut rx) = mpsc::unbounded_channel::<AudioCommand>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let latest_meters = Arc::new(parking_lot::Mutex::new(MeterFrame {
        master_peak: 0.0,
        mic_peak: 0.0,
        trigger_peak: 0.0,
        ducking_active: false,
        app_meter_status: None,
        groups: HashMap::new(),
        app_peaks: HashMap::new(),
        output_peaks: HashMap::new(),
        input_peaks: HashMap::new(),
        sessions: HashMap::new(),
    }));
    let meters_thread = Arc::clone(&latest_meters);
    let app_meter_context = Arc::new(parking_lot::Mutex::new(AppMeterContext::new(&initial_ducking)));
    let app_meter_context_thread = Arc::clone(&app_meter_context);
    #[cfg(feature="recovery-v2-native")]
    let recovery_review=Arc::new(parking_lot::Mutex::new(crate::recovery_runtime::unavailable_review()));
    #[cfg(feature="recovery-v2-native")]
    let recovery_review_thread=recovery_review.clone();

    let join_handle = std::thread::Builder::new()
        .name("flowmix-com-mta".to_string())
        .spawn(move || {
            let _com_guard = match ComMtaGuard::init() {
                Ok(g) => g,
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            };

            let enumerator: IMMDeviceEnumerator =
                match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                    Ok(e) => e,
                    Err(err) => {
                        let _ = ready_tx.send(Err(format!(
                            "CoCreateInstance(MMDeviceEnumerator) failed: {err}"
                        )));
                        return;
                    }
                };

            let endpoint_dirty = Arc::new(AtomicBool::new(false));
            let notifier: IMMNotificationClient = EndpointNotifier {
                dirty: Arc::clone(&endpoint_dirty),
                worker_thread: std::thread::current(),
            }
            .into();
            let registered_notifier =
                unsafe { enumerator.RegisterEndpointNotificationCallback(&notifier) }.is_ok();

            let mut runtime = WasapiRuntime::new(
                enumerator.clone(),
                Arc::clone(&endpoint_dirty),
                initial_pinned,
                initial_ducking,
                initial_profile_id,
                hide_system_apps,
                hidden_app_keys,
                locked_app_keys,
                channel_order,
                dca_groups,
                initial_peak_guard,
                auto_restore_output,
                safe_new_app_ceiling,
                active_profile_app_keys,
                // CLI probes (no app handle) must never touch the real app's crash journal.
                app_handle
                    .as_ref()
                    .map(|_| crate::logging::app_data_dir().join("volatile_state.json")),
                app_meter_context_thread,
                #[cfg(feature="recovery-v2-native")]
                recovery_review_thread,
                #[cfg(feature="recovery-v2-native")]
                registered_notifier,
            );

            let _ = ready_tx.send(Ok(()));

            let mut last_meter_tick = Instant::now();
            let mut last_topology_tick = Instant::now();
            let mut last_profile_route_tick = Instant::now();
            let mut last_eq_output = runtime.active_render_id.clone();
            let mut panic_streak: u32 = 0;
            let mut last_panic_at = Instant::now();

            loop {
                // Isolate each iteration: a bug must not leave a live UI with a dead audio engine
                // (and apps stuck ducked). On panic: restore volumes, rebuild state, back off.
                let iteration = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                    || -> Option<oneshot::Sender<()>> {
                    let mut exit_ack: Option<oneshot::Sender<()>> = None;
                    let mut topology_changed_by_cmd = false;

                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            AudioCommand::PingComMta { resp } => {
                                let report = ComHealthReport {
                                    thread_name: std::thread::current()
                                        .name()
                                        .unwrap_or("flowmix-com-mta")
                                        .to_string(),
                                    thread_id: unsafe { GetCurrentThreadId() },
                                    apartment: "COINIT_MULTITHREADED (MTA)".to_string(),
                                    enumerator_ready: true,
                                    default_render_found: runtime.active_render_id.is_some(),
                                    per_app_routing_supported: runtime.policy_router.is_supported(),
                                };
                                let _ = resp.send(Ok(report));
                            }
                            #[cfg(feature="local-control-v1")]
                            AudioCommand::LocalAppWrite{action,resp}=>{
                                runtime.refresh_devices_and_sessions();
                                let r=runtime.local_app_write(action);
                                topology_changed_by_cmd = true;
                                let _=resp.send(r);
                            }
                            #[cfg(feature="midi-surface-v2")]
                            AudioCommand::MidiSurfaceIo{request,resp}=>{
                                let write=request.write.is_some();
                                let result=runtime.midi_surface_io(request);
                                if write {topology_changed_by_cmd=true;}
                                let _=resp.send(result);
                            }
                            AudioCommand::GetSnapshot { resp } => {
                                runtime.refresh_devices_and_sessions();
                                let snap = runtime.build_snapshot();
                                let _ = resp.send(Ok(snap));
                            }
                            AudioCommand::GetDefaultOutput { resp } => {
                                let _ = resp.send(get_default_device_id(&runtime.enumerator, eRender));
                            }
                            AudioCommand::GetCommunicationsInput { resp } => {
                                let _ = resp.send(get_default_device_id_for_role(&runtime.enumerator, eCapture, eCommunications));
                            }
                            AudioCommand::SetCommunicationsInput { expected_id, device_id, resp } => {
                                let res = runtime.set_communications_input(&expected_id, &device_id);
                                topology_changed_by_cmd = res.is_ok();
                                let _ = resp.send(res);
                            }
                            AudioCommand::ProbeAudio { resp } => {
                                runtime.refresh_devices_and_sessions();
                                let snap = runtime.build_snapshot();
                                let meters = redact_isolated_level(runtime.read_meter_frame());
                                let health = ComHealthReport {
                                    thread_name: std::thread::current()
                                        .name()
                                        .unwrap_or("flowmix-com-mta")
                                        .to_string(),
                                    thread_id: unsafe { GetCurrentThreadId() },
                                    apartment: "COINIT_MULTITHREADED (MTA)".to_string(),
                                    enumerator_ready: true,
                                    default_render_found: runtime.active_render_id.is_some(),
                                    per_app_routing_supported: runtime.policy_router.is_supported(),
                                };
                                let _ = resp.send(Ok(AudioProbeReport {
                                    health,
                                    snapshot: snap,
                                    sample_meters: meters,
                                }));
                            }
                            AudioCommand::SetDefaultDevice {
                                device_id,
                                flow,
                                resp,
                            } => {
                                let res = runtime
                                    .set_default_device(&device_id, flow)
                                    .map(|_| runtime.build_snapshot());
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetAppOutputDevice {
                                app_key,
                                device_id,
                                resp,
                            } => {
                                let res = runtime
                                    .set_app_output_device(&app_key, device_id.as_deref())
                                    .map(|_| runtime.build_snapshot());
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetProfileRoutes { routes, mode, resp } => {
                                // This only accepts a plan; pending/unavailable/failure states are
                                // separately reported from fresh policy readback.
                                let result=runtime.profile_routes.set_plan(routes,mode);
                                if result.is_ok() {
                                    runtime.reconcile_profile_routes(app_handle.as_ref());
                                    last_profile_route_tick=Instant::now();
                                }
                                let _=resp.send(result);
                            }
                            AudioCommand::GetProfileRouteStatus { resp } => {
                                let _=resp.send(runtime.profile_routes.status());
                            }
                            AudioCommand::RestoreTemporaryRoutesForShutdown {resp} => {
                                let report=runtime.restore_profile_routes_for_shutdown(app_handle.as_ref());
                                let _=resp.send(report);
                            }
                            AudioCommand::SetMasterVolume { volume, resp } => {
                                let res = runtime.set_master_volume(volume);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetMasterMute { muted, resp } => {
                                let res = runtime.set_master_mute(muted);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetInputMute { muted, resp } => {
                                let res = runtime
                                    .set_input_mute(muted)
                                    .map(|_| runtime.build_snapshot());
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetDeviceVolume {
                                device_id,
                                flow,
                                volume,
                                resp,
                            } => {
                                let res = runtime.set_device_volume(&device_id, flow, volume);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetDeviceMute {
                                device_id,
                                flow,
                                muted,
                                resp,
                            } => {
                                let res = runtime
                                    .set_device_mute(&device_id, flow, muted)
                                    .map(|_| runtime.build_snapshot());
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::UnmuteAllApps { resp } => {
                                runtime.unmute_all_apps();
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok(runtime.build_snapshot()));
                            }
                            AudioCommand::SetAppVolume {
                                app_key,
                                volume,
                                resp,
                            } => {
                                let res = runtime.set_app_volume(&app_key, volume);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetSessionVolume {
                                session_id,
                                volume,
                                resp,
                            } => {
                                let res = runtime.set_session_volume(&session_id, volume);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetAppMute {
                                app_key,
                                muted,
                                resp,
                            } => {
                                let res = runtime.set_app_mute(&app_key, muted);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetSessionMute {
                                session_id,
                                muted,
                                resp,
                            } => {
                                let res = runtime.set_session_mute(&session_id, muted);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetAppSolo {
                                app_key,
                                solo,
                                resp,
                            } => {
                                runtime.set_app_solo(&app_key, solo);
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok(runtime.build_snapshot()));
                            }
                            AudioCommand::TogglePinApp {
                                app_key,
                                pinned,
                                resp,
                            } => {
                                let list = runtime.toggle_pin_app(&app_key, pinned);
                                let snap = runtime.build_snapshot();
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok((snap, list)));
                            }
                            AudioCommand::SetPinnedApps { pinned, resp } => {
                                runtime.pinned_apps.clear();
                                for mut p in pinned {
                                    if p.icon_base64.is_none() && !p.exe_path.is_empty() {
                                        p.icon_base64 = runtime.icon_cache.get_or_extract(&p.exe_path);
                                    }
                                    runtime.pinned_apps.insert(p.app_key.clone(), p);
                                }
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok(()));
                            }
                            AudioCommand::GetPinnedApps { resp } => {
                                let _ = resp.send(runtime.pinned_list());
                            }
                            #[cfg(feature="recovery-v2-native")]
                            AudioCommand::RefreshRecoveryReview{resp}=>{
                                if let Some(recovery)=&mut runtime.recovery{recovery.request_review_refresh(resp);}
                                else{let _=resp.send(Err("recovery runtime unavailable".into()));}
                            }
                            #[cfg(feature="recovery-v2-native")]
                            AudioCommand::PrepareRecoveryReview{row_id,candidate_id,expected_revision,resp}=>{
                                if let Some(recovery)=&mut runtime.recovery{recovery.request_review_prepare(row_id,candidate_id,expected_revision,resp);}
                                else{let _=resp.send(Err("recovery runtime unavailable".into()));}
                            }
                            #[cfg(feature="recovery-v2-native")]
                            AudioCommand::ConfirmRecoveryReview{ticket_id,resp}=>{
                                if let Some(recovery)=&mut runtime.recovery{recovery.request_review_confirm(ticket_id,resp);}
                                else{let _=resp.send(Err("recovery runtime unavailable".into()));}
                            }
                            AudioCommand::SetDuckingConfig { config, force_context_epoch, resp } => {
                                if !config.enabled && !runtime.ducking.manual_hold {
                                    runtime.ducking.reset();
                                }
                                runtime.ducking.update_config(config);
                                if runtime.app_meter_context.lock().update(&runtime.ducking.config,force_context_epoch) {
                                    runtime.process_peak.cancel();
                                }
                                runtime.apply_gain_stack();
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok(()));
                            }
                            AudioCommand::SetActiveProfileId { profile_id, resp } => {
                                runtime.active_profile_id = profile_id;
                                topology_changed_by_cmd = true;
                                let _ = resp.send(());
                            }
                            AudioCommand::ApplyProfile { profile, automatic, resp } => {
                                let res = runtime
                                    .apply_profile(&profile,automatic)
                                    .map(|_| runtime.build_snapshot());
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetDisplayPrefs {
                                hide_system_apps,
                                hidden_app_keys,
                                locked_app_keys,
                                channel_order,
                                dca_groups,
                                resp,
                            } => {
                                runtime.hide_system_apps = hide_system_apps;
                                runtime.hidden_app_keys = hidden_app_keys.into_iter().collect();
                                runtime.locked_app_keys = locked_app_keys.into_iter().collect();
                                runtime.channel_order = channel_order;
                                runtime.dca_groups = dca_groups;
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok(runtime.build_snapshot()));
                            }
                            AudioCommand::SetPeakGuardConfig { config, resp } => {
                                if !config.enabled {
                                    runtime.peak_guard.reset();
                                }
                                runtime.peak_guard.update_config(config);
                                runtime.apply_gain_stack();
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok(()));
                            }
                            AudioCommand::SetAutoRestoreOutput { enabled, resp } => {
                                runtime.auto_restore_output = enabled;
                                let _ = resp.send(Ok(()));
                            }
                            AudioCommand::SetSafeNewAppCeiling { ceiling, resp } => {
                                runtime.safe_new_app_ceiling = ceiling.map(|c| c.clamp(0.10, 1.0));
                                let _ = resp.send(Ok(()));
                            }
                            AudioCommand::SetActiveProfileAppKeys { keys, resp } => {
                                runtime.active_profile_app_keys = keys.into_iter().collect();
                                let _ = resp.send(());
                            }
                            AudioCommand::SetWindowVisibility {
                                main_visible,
                                flyout_visible,
                                hud_visible,
                            } => {
                                if let Some(m) = main_visible {
                                    runtime.main_visible = m;
                                }
                                if let Some(f) = flyout_visible {
                                    runtime.flyout_visible = f;
                                }
                                if let Some(h) = hud_visible {
                                    runtime.hud_visible = h;
                                }
                                // A window that just appeared must not wait for a change.
                                runtime.force_emit = true;
                            }
                            AudioCommand::HotkeyMuteApp { app_key, resp } => {
                                runtime.refresh_devices_and_sessions();
                                let current_muted = runtime
                                    .sessions
                                    .iter()
                                    .filter(|s| s.app_key == app_key)
                                    .all(|s| s.muted);
                                let has_live = runtime.sessions.iter().any(|s| s.app_key == app_key);
                                if !has_live {
                                    let _ =
                                        resp.send(Err(format!("No active audio session for {app_key}")));
                                } else {
                                    let _ = runtime.set_app_mute(&app_key, !current_muted);
                                    let icon = runtime
                                        .sessions
                                        .iter()
                                        .find(|s| s.app_key == app_key)
                                        .and_then(|s| runtime.icon_cache.get_or_extract(&s.exe_path));
                                    let osd = runtime.build_app_osd(&app_key, &app_key, icon);
                                    topology_changed_by_cmd = true;
                                    let _ = resp.send(Ok(osd));
                                }
                            }
                            AudioCommand::HotkeyActiveWindowMute { resp } => {
                                runtime.refresh_devices_and_sessions();
                                if let Some((app_key, app_name, icon)) = runtime.resolve_foreground_app()
                                {
                                    let current_muted = runtime
                                        .sessions
                                        .iter()
                                        .filter(|s| s.app_key == app_key)
                                        .all(|s| s.muted);
                                    let _ = runtime.set_app_mute(&app_key, !current_muted);
                                    let osd = runtime.build_app_osd(&app_key, &app_name, icon);
                                    topology_changed_by_cmd = true;
                                    let _ = resp.send(Ok(osd));
                                } else {
                                    let _ = resp
                                        .send(Err(NO_FOREGROUND_SESSION.to_string()));
                                }
                            }
                            AudioCommand::HotkeyActiveWindowVolumeDelta { delta, resp } => {
                                runtime.refresh_devices_and_sessions();
                                if let Some((app_key, app_name, icon)) = runtime.resolve_foreground_app()
                                {
                                    let matching: Vec<f32> = runtime
                                        .sessions
                                        .iter()
                                        .filter(|s| s.app_key == app_key)
                                        .map(|s| s.volume)
                                        .collect();
                                    let cur = if matching.is_empty() {
                                        1.0
                                    } else {
                                        matching.iter().sum::<f32>() / (matching.len() as f32)
                                    };
                                    let next = (cur + delta).clamp(0.0, 1.0);
                                    let _ = runtime.set_app_volume(&app_key, next);
                                    let osd = runtime.build_app_osd(&app_key, &app_name, icon);
                                    topology_changed_by_cmd = true;
                                    let _ = resp.send(Ok(osd));
                                } else {
                                    let _ = resp
                                        .send(Err(NO_FOREGROUND_SESSION.to_string()));
                                }
                            }
                            AudioCommand::SetActiveWindowVolume { volume, resp } => {
                                let clamped = volume.clamp(0.0, 1.0);
                                if let Some((app_key, _, _)) = runtime.resolve_foreground_app() {
                                    let res = runtime.set_app_volume(&app_key, clamped);
                                    let _ = resp.send(res);
                                } else {
                                    let _ = resp.send(Ok(()));
                                }
                            }
                            AudioCommand::HotkeyToggleOutputDevice {
                                device_a_id,
                                device_b_id,
                                resp,
                            } => {
                                runtime.refresh_devices_and_sessions();
                                let target = pick_toggle_device_id(
                                    &runtime.outputs,
                                    runtime.active_render_id.as_deref(),
                                    device_a_id.as_deref(),
                                    device_b_id.as_deref(),
                                );
                                if let Some(dev_id) = target {
                                    let res = runtime.set_default_device(&dev_id, DeviceFlow::Render).map(|_| {
                                        let dev = runtime.outputs.iter().find(|d| d.id == dev_id);
                                        let name = dev
                                            .map(|d| d.name.clone())
                                            .unwrap_or_else(|| "Output Device".to_string());
                                        let vol = dev.map(|d| d.volume).unwrap_or(runtime.master_volume);
                                        let muted =
                                            dev.map(|d| d.muted).unwrap_or(runtime.master_muted);
                                        OsdPayload {
                                            title: name,
                                            subtitle: "OUTPUT".to_string(),
                                            volume: vol,
                                            muted,
                                            show_bar: true,
                                            icon_base64: None,
                                            kind: "device".to_string(),
                                            timestamp_ms: now_ms(),
                                        }
                                    });
                                    topology_changed_by_cmd = true;
                                    let _ = resp.send(res);
                                } else {
                                    let _ = resp
                                        .send(Err("No output devices available to toggle".to_string()));
                                }
                            }
                            AudioCommand::HotkeyToggleMicMute { resp } => {
                                runtime.refresh_devices_and_sessions();
                                let next_muted = !runtime.default_input_muted;
                                let res = runtime.set_input_mute(next_muted).map(|_| {
                                    let input_name = runtime
                                        .active_capture_id
                                        .as_deref()
                                        .and_then(|id| runtime.inputs.iter().find(|d| d.id == id))
                                        .map(|d| d.name.clone())
                                        .unwrap_or_else(|| "Microphone".to_string());
                                    OsdPayload {
                                        title: input_name,
                                        subtitle: if next_muted {
                                            "MIC MUTED".to_string()
                                        } else {
                                            "MIC LIVE".to_string()
                                        },
                                        volume: if next_muted { 0.0 } else { 1.0 },
                                        muted: next_muted,
                                        show_bar: false,
                                        icon_base64: None,
                                        kind: "mic".to_string(),
                                        timestamp_ms: now_ms(),
                                    }
                                });
                                topology_changed_by_cmd = true;
                                let _ = resp.send(res);
                            }
                            AudioCommand::SetAppBalance {
                                app_key,
                                balance,
                                resp,
                            } => {
                                let res = runtime.set_app_balance(&app_key, balance);
                                let _ = resp.send(res);
                            }
                            AudioCommand::ToggleOutputPair {
                                device_a_id,
                                device_b_id,
                                resp,
                            } => {
                                runtime.refresh_devices_and_sessions();
                                let target = pick_toggle_device_id(
                                    &runtime.outputs,
                                    runtime.active_render_id.as_deref(),
                                    device_a_id.as_deref(),
                                    device_b_id.as_deref(),
                                );
                                if let Some(target_id) = target {
                                    let res = runtime
                                        .set_default_device(&target_id, DeviceFlow::Render)
                                        .map(|_| runtime.build_snapshot());
                                    topology_changed_by_cmd = true;
                                    let _ = resp.send(res);
                                } else {
                                    let _ = resp
                                        .send(Err("No output devices available to swap".to_string()));
                                }
                            }
                            AudioCommand::SetSleepFade {
                                delay_seconds,
                                resp,
                            } => {
                                runtime.set_sleep_fade(delay_seconds);
                                let snap = runtime.build_snapshot();
                                topology_changed_by_cmd = true;
                                let _ = resp.send(Ok(snap));
                            }
                            AudioCommand::SetManualDuckHold { hold } => {
                                runtime.ducking.set_manual_hold(hold);
                            }
                            AudioCommand::SetUiDuckHold { source, hold, issued_at } => {
                                runtime.ducking.set_ui_manual_hold(source, hold, issued_at);
                            }
                            AudioCommand::Shutdown { resp } => {
                                runtime.scene_fade = None;
                                runtime.sleep_fade = None;
                                runtime.release_all_attenuation();
                                runtime.restore_profile_routes_for_shutdown(app_handle.as_ref());
                                #[cfg(feature="recovery-v2-native")]
                                if let Some(recovery)=&mut runtime.recovery {
                                    if recovery.shutdown(){tracing::info!("recovery v2 shutdown: live tracked restoration confirmed");}
                                    else{tracing::warn!("recovery v2 shutdown: unresolved or unconfirmed; durable evidence retained for manual review");}
                                }
                                let legacy_recovery=true;
                                #[cfg(feature="recovery-v2-native")]
                                let legacy_recovery=legacy_recovery&&runtime.recovery.is_none();
                                let recovery = runtime.build_journal();
                                if legacy_recovery&&recovery.is_empty() {
                                    tracing::info!("audio engine shutdown: no tracked volume/mute recovery entries remain");
                                } else if legacy_recovery {
                                    tracing::warn!(
                                        pending_volumes = recovery.app_volumes.len(),
                                        pending_mutes = recovery.app_mutes.len(),
                                        "audio engine shutdown: restoration unconfirmed; journal flush attempted"
                                    );
                                }
                                exit_ack = Some(resp);
                                break;
                            }
                        }
                    }

                    if let Some(ack) = exit_ack {
                        return Some(ack);
                    }

                    let now = Instant::now();
                    let delayed_due = runtime
                        .delayed_refresh_at
                        .map(|t| now >= t)
                        .unwrap_or(false);
                    if delayed_due {
                        runtime.delayed_refresh_at = None;
                    }

                    if topology_changed_by_cmd || delayed_due {
                        runtime.force_emit = true;
                    }
                    if topology_changed_by_cmd
                        || delayed_due
                        || endpoint_dirty.load(Ordering::Acquire)
                        || now.duration_since(last_topology_tick) >= runtime.topology_interval()
                    {
                        last_topology_tick = now;
                        runtime.refresh_devices_and_sessions();
                    }

                    // Keep the extra policy reads off the fader/meter command path.
                    // Explicit plan changes reconcile immediately; late apps/devices
                    // are picked up on this bounded cadence.
                    if now.duration_since(last_profile_route_tick)>=Duration::from_millis(800) {
                        runtime.reconcile_profile_routes(app_handle.as_ref());
                        last_profile_route_tick=Instant::now();
                    }

                    // Device switches can originate in Windows, the tray, a profile or
                    // a hotkey, including while every webview is hidden. Never do I/O here.
                    if last_eq_output != runtime.active_render_id {
                        last_eq_output.clone_from(&runtime.active_render_id);
                        if let Some(app) = app_handle.as_ref() {
                            crate::eq_sync::output_changed(app);
                        }
                    }

                    if now.duration_since(last_meter_tick) >= runtime.meter_interval() {
                        let dt = now.duration_since(last_meter_tick);
                        last_meter_tick = now;

                        let fade_updated = runtime.advance_scene_fade(dt);
                        let (sleep_fading, sleep_ui_changed) = runtime.tick_sleep_fade(dt);
                        let meter_frame = runtime.read_meter_frame();
                        *meters_thread.lock() = meter_frame.clone();
                        let ducking_changed = runtime.ducking.step(
                            dt,
                            meter_frame.trigger_peak,
                            runtime.sessions.iter().map(|s| s.app_key.as_str()),
                        );
                        let guard_changed = runtime.peak_guard.step(dt, &meter_frame.app_peaks);
                        runtime.apply_gain_stack();
                        let duck_hint = runtime.take_duck_hint(ducking_changed);
                        let ear_guard_notices = if runtime.peak_guard.any_clamping() {
                            runtime.take_ear_guard_notices()
                        } else {
                            Vec::new()
                        };

                        if let Some(ref app) = app_handle {
                            if let Some(hint) = duck_hint {
                                let _ = app.emit("audio://duck-hint", hint);
                            }
                            for (app_key, app_name, gain) in ear_guard_notices {
                                let _ = app.emit(
                                    "audio://ear-guard",
                                    serde_json::json!({
                                        "app_key": app_key,
                                        "app_name": app_name,
                                        "gain": gain,
                                    }),
                                );
                            }
                            if runtime.last_emitted_mic_muted != Some(runtime.default_input_muted) {
                                runtime.last_emitted_mic_muted = Some(runtime.default_input_muted);
                                let _ = app.emit("audio://mic-mute", runtime.default_input_muted);
                            }
                            if runtime.is_ui_visible() {
                                let _ = app.emit("audio://meters", &meter_frame);
                            }
                            if runtime.force_emit
                                || ducking_changed
                                || guard_changed
                                || fade_updated
                                || sleep_fading
                                || sleep_ui_changed
                            {
                                runtime.force_emit = false;
                                runtime.last_sig_check = Instant::now();
                                let snap = runtime.build_snapshot_inner(false);
                                runtime.last_snapshot_sig = snapshot_signature(&snap);
                                runtime.emit_sessions(app, &snap);
                            } else if runtime.is_ui_visible()
                                && runtime.last_sig_check.elapsed() >= Duration::from_millis(100)
                            {
                                // External changes (Windows mixer, new apps): ≤ 10 checks/s.
                                runtime.last_sig_check = Instant::now();
                                let snap = runtime.build_snapshot_inner(false);
                                let sig = snapshot_signature(&snap);
                                if sig != runtime.last_snapshot_sig {
                                    runtime.last_snapshot_sig = sig;
                                    runtime.emit_sessions(app, &snap);
                                }
                            }
                        }
                    }

                    #[cfg(feature="recovery-v2-native")]
                    if let Some(recovery)=&mut runtime.recovery {
                        if recovery.tick(){if let Some(app)=&app_handle{let _=app.emit("recovery://changed",());}}
                    }
                    runtime.sync_journal(false);
                    None
                    },
                ));

                match iteration {
                    Ok(Some(ack)) => {
                        if registered_notifier {
                            unsafe {
                                let _ =
                                    enumerator.UnregisterEndpointNotificationCallback(&notifier);
                            }
                        }
                        let _ = ack.send(());
                        break;
                    }
                    Ok(None) => {
                        if panic_streak > 0 && last_panic_at.elapsed() > Duration::from_secs(60) {
                            panic_streak = 0;
                        }
                    }
                    Err(_) => {
                        panic_streak = panic_streak.saturating_add(1);
                        last_panic_at = Instant::now();
                        tracing::error!(
                            "audio engine iteration panicked (streak {panic_streak}); recovering"
                        );
                        let recovered =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                runtime.scene_fade = None;
                                runtime.release_all_attenuation();
                                runtime.reconnect_endpoints_if_changed(true);
                                runtime.refresh_devices_and_sessions();
                            }));
                        if recovered.is_err() {
                            tracing::error!("audio engine recovery panicked");
                        }
                        let backoff = Duration::from_millis(250 * u64::from(panic_streak.min(40)));
                        std::thread::park_timeout(backoff);
                        last_meter_tick = Instant::now();
                        continue;
                    }
                }

                let elapsed = Instant::now().duration_since(last_meter_tick);
                let sleep_for = runtime.meter_interval().saturating_sub(elapsed);
                if !sleep_for.is_zero() {
                    std::thread::park_timeout(sleep_for);
                }
            }
        })
        .map_err(|e| format!("Failed to spawn flowmix-com-mta thread: {e}"))?;

    ready_rx
        .recv()
        .map_err(|_| "COM MTA thread exited during initialization".to_string())??;

    Ok(AudioHandle {
        tx,
        worker_thread: join_handle.thread().clone(),
        latest_meters,
        app_meter_context,
        #[cfg(feature="recovery-v2-native")]
        recovery_review,
    })
}

/// Meter coverage only: IMMDevice::GetId returns opaque endpoint IDs. Do not
/// apply the policy writer's GUID parser, trim, or case-normalize these IDs.
/// A COM failure or incomplete/duplicate coverage still fails closed.
fn active_render_ids_for_meter(enumerator: &IMMDeviceEnumerator) -> Option<Vec<String>> {
    let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.ok()?;
    let count = unsafe { devices.GetCount() }.ok()?;
    let mut ids = Vec::new();
    for index in 0..count {
        let device = unsafe { devices.Item(index) }.ok()?;
        let id = pwstr_to_string_free(unsafe { device.GetId() }.ok()?);
        if id.is_empty() { return None; }
        ids.push(id);
    }
    Some(ids)
}

fn exact_meter_endpoint_coverage<'a>(
    active: impl IntoIterator<Item = &'a str>,
    managers: impl IntoIterator<Item = &'a str>,
) -> bool {
    fn unique<'a>(ids: impl IntoIterator<Item = &'a str>) -> Option<HashSet<&'a str>> {
        let mut unique = HashSet::new();
        for id in ids {
            if id.is_empty() || !unique.insert(id) { return None; }
        }
        (!unique.is_empty()).then_some(unique)
    }
    match (unique(active), unique(managers)) {
        (Some(active), Some(managers)) => active == managers,
        _ => false,
    }
}

fn enumerate_render_session_managers(
    enumerator: &IMMDeviceEnumerator,
) -> Vec<RenderDeviceSessionSlot> {
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) })
    else {
        return Vec::new();
    };
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    let mut slots = Vec::with_capacity(count as usize);

    for i in 0..count {
        let Ok(dev) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let Ok(id_pwstr) = (unsafe { dev.GetId() }) else {
            continue;
        };
        let device_id = pwstr_to_string_free(id_pwstr);
        let device_name = read_device_friendly_name(&dev).unwrap_or_else(|| device_id.clone());
        let meter_iface = unsafe { dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) }.ok();
        let volume_iface = unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.ok();
        if let Ok(session_manager) = unsafe { dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }
        {
            slots.push(RenderDeviceSessionSlot {
                device_id,
                device_name,
                session_manager,
                meter_iface,
                volume_iface,
            });
        }
    }

    slots
}

fn enumerate_capture_device_meters(
    enumerator: &IMMDeviceEnumerator,
) -> Vec<CaptureDeviceMeterSlot> {
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) })
    else {
        return Vec::new();
    };
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    let mut slots = Vec::with_capacity(count as usize);

    for i in 0..count {
        let Ok(dev) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let Ok(id_pwstr) = (unsafe { dev.GetId() }) else {
            continue;
        };
        let device_id = pwstr_to_string_free(id_pwstr);
        let meter_iface = unsafe { dev.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) }.ok();
        let volume_iface = unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.ok();
        slots.push(CaptureDeviceMeterSlot {
            device_id,
            meter_iface,
            volume_iface,
        });
    }

    slots
}

fn snapshot_signature(snap: &AudioSnapshot) -> Vec<u8> {
    snapshot_state::signature(snap)
}

fn pick_toggle_device_id(
    outputs: &[AudioDevice],
    current_id: Option<&str>,
    a_id: Option<&str>,
    b_id: Option<&str>,
) -> Option<String> {
    if let (Some(a), Some(b)) = (a_id, b_id) {
        let a_ok = outputs.iter().any(|d| d.id == a);
        let b_ok = outputs.iter().any(|d| d.id == b);
        if a_ok && b_ok {
            return if current_id == Some(a) {
                Some(b.to_string())
            } else {
                Some(a.to_string())
            };
        }
    }
    if outputs.len() >= 2 {
        let idx = outputs
            .iter()
            .position(|d| Some(d.id.as_str()) == current_id)
            .unwrap_or(0);
        return Some(outputs[(idx + 1) % outputs.len()].id.clone());
    }
    outputs.first().map(|d| d.id.clone())
}

fn validate_active_default_target(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, device_id: &str) -> Result<(), String> {
    // Verify that the requested endpoint is currently active in this direction.
    // A microphone may never be used as a render target (or vice versa).
    let devices=unsafe { enumerator.EnumAudioEndpoints(flow,DEVICE_STATE_ACTIVE) }.map_err(|e|e.to_string())?;
    let count=unsafe { devices.GetCount() }.map_err(|e|e.to_string())?;
    let mut found=false;
    for i in 0..count {
        let device=unsafe { devices.Item(i) }.map_err(|e|e.to_string())?;
        let id=pwstr_to_string_free(unsafe { device.GetId() }.map_err(|e|e.to_string())?);
        if id==device_id {found=true;}
    }
    if !found {return Err("Default endpoint is no longer active for requested direction".into());}
    Ok(())
}

fn set_default_endpoint_policy(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, device_id: &str) -> Result<(), String> {
    validate_active_default_target(enumerator,flow,device_id)?;
    let roles=[eConsole,eMultimedia,eCommunications];
    default_role_tx::set_roles_confirmed(device_id,
        |index|get_default_device_id_for_role(enumerator,flow,roles[index]),
        |index,id|{
            let wide:Vec<u16>=id.encode_utf16().chain(std::iter::once(0)).collect();
            policy_com::set_default_endpoint(PCWSTR(wide.as_ptr()),roles[index])
        })
}

fn restore_default_output_policy(
    enumerator: &IMMDeviceEnumerator, device_id: &str, expected: [Option<String>; 3],
) -> Result<(), String> {
    validate_active_default_target(enumerator,eRender,device_id)?;
    let roles=[eConsole,eMultimedia,eCommunications];
    default_role_tx::restore_roles_confirmed(device_id,expected,
        |index|get_default_device_id_for_role(enumerator,eRender,roles[index]),
        |index,id|{
            let wide:Vec<u16>=id.encode_utf16().chain(std::iter::once(0)).collect();
            policy_com::set_default_endpoint(PCWSTR(wide.as_ptr()),roles[index])
        })
}

fn get_default_device_id(enumerator: &IMMDeviceEnumerator, flow: EDataFlow) -> Option<String> {
    get_default_device_id_for_role(enumerator, flow, eConsole)
}

fn get_default_device_id_for_role(enumerator: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Option<String> {
    let dev: IMMDevice = unsafe { enumerator.GetDefaultAudioEndpoint(flow, role).ok()? };
    let id_pwstr = unsafe { dev.GetId().ok()? };
    Some(pwstr_to_string_free(id_pwstr))
}

struct MixFmtGuard(*mut WAVEFORMATEX);
impl Drop for MixFmtGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0 as *const c_void)) };
        }
    }
}

fn read_device_mix_format(dev: &IMMDevice) -> (u32, u16, bool, u16) {
    let Ok(client) = (unsafe { dev.Activate::<IAudioClient>(CLSCTX_ALL, None) }) else {
        return (0, 0, false, 0);
    };
    let Ok(ptr) = (unsafe { client.GetMixFormat() }) else {
        return (0, 0, false, 0);
    };
    if ptr.is_null() {
        return (0, 0, false, 0);
    }
    let _guard = MixFmtGuard(ptr);
    let wfx = unsafe { *ptr };
    let rate = wfx.nSamplesPerSec;
    let channels = wfx.nChannels;
    let mut bits = wfx.wBitsPerSample;
    let mut is_float = wfx.wFormatTag == 3;
    if wfx.wFormatTag == 0xFFFE && wfx.cbSize >= 22 {
        let ext = unsafe { &*(ptr as *const WAVEFORMATEXTENSIBLE) };
        let sub = unsafe { std::ptr::addr_of!(ext.SubFormat).read_unaligned() };
        let valid_bits =
            unsafe { std::ptr::addr_of!(ext.Samples.wValidBitsPerSample).read_unaligned() };
        if valid_bits > 0 && valid_bits <= bits {
            bits = valid_bits;
        }
        is_float = sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    }
    (rate, bits, is_float, channels)
}

#[inline]
pub fn should_apply_safe_ceiling(
    current_ui_vol: f32,
    ceiling_ui: f32,
    is_pinned: bool,
    in_active_profile: bool,
) -> Option<f32> {
    if is_pinned || in_active_profile {
        return None;
    }
    let cap = ceiling_ui.clamp(0.10, 1.0);
    if current_ui_vol > cap + 0.005 {
        Some(cap)
    } else {
        None
    }
}

fn enumerate_devices(
    enumerator: &IMMDeviceEnumerator,
    flow: EDataFlow,
    flow_enum: DeviceFlow,
    default_id: Option<&str>,
    fmt_cache: &mut HashMap<String, (u32, u16, bool, u16)>,
) -> Vec<AudioDevice> {
    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) })
    else {
        return Vec::new();
    };
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    let mut devices = Vec::with_capacity(count as usize);

    for i in 0..count {
        let Ok(dev) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let Ok(id_pwstr) = (unsafe { dev.GetId() }) else {
            continue;
        };
        let id = pwstr_to_string_free(id_pwstr);
        let name = read_device_friendly_name(&dev).unwrap_or_else(|| id.clone());
        let is_default = default_id.map(|d| d == id).unwrap_or(false);

        let (volume, muted) = match unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
        {
            Ok(ep) => (
                unsafe { ep.GetMasterVolumeLevelScalar() }
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0),
                unsafe { ep.GetMute() }
                    .map(|b| b.as_bool())
                    .unwrap_or(false),
            ),
            Err(_) => (1.0, false),
        };

        let (sample_rate_hz, bits_per_sample, is_float, channels) = *fmt_cache
            .entry(id.clone())
            .or_insert_with(|| read_device_mix_format(&dev));

        devices.push(AudioDevice {
            id,
            name,
            flow: flow_enum,
            is_default,
            volume,
            muted,
            sample_rate_hz,
            bits_per_sample,
            is_float,
            channels,
        });
    }

    devices
}

fn read_device_friendly_name(device: &IMMDevice) -> Option<String> {
    let store = unsafe { device.OpenPropertyStore(STGM_READ).ok()? };
    let mut prop = unsafe { store.GetValue(&PKEY_Device_FriendlyName).ok()? };
    let pwstr = unsafe { PropVariantToStringAlloc(&prop) }.ok();
    unsafe {
        let _ = PropVariantClear(&mut prop);
    }
    pwstr.map(pwstr_to_string_free).filter(|s| !s.is_empty())
}

fn pwstr_to_string_free(pwstr: PWSTR) -> String {
    if pwstr.is_null() {
        return String::new();
    }
    let s = unsafe { pwstr.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(pwstr.0 as *const c_void)) };
    s
}

struct ChildPidSearch {
    parent_pid: u32,
    found_pid: Option<u32>,
}

unsafe extern "system" fn enum_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = &mut *(lparam.0 as *mut ChildPidSearch);
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 && pid != state.parent_pid {
        state.found_pid = Some(pid);
        return BOOL(0);
    }
    BOOL(1)
}

fn find_uwp_child_pid(parent_hwnd: HWND, parent_pid: u32) -> Option<u32> {
    let mut search = ChildPidSearch {
        parent_pid,
        found_pid: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(parent_hwnd),
            Some(enum_child_proc),
            LPARAM(&mut search as *mut _ as isize),
        );
    }
    search.found_pid
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_consent_cannot_be_regranted_by_cached_preferences_or_profiles() {
        let revoked=DuckingConfig { enabled:true, trigger_app_key:"voice.exe".into(), ..Default::default() };
        let stale=DuckingConfig {isolated_app_meter:true,..revoked.clone()};
        let mut generic=stale.clone(); generic.restrict_consent(&revoked);
        assert!(!generic.isolated_app_meter);
        let mut profile=stale.clone(); profile.inherit_current_consent(&revoked);
        assert!(!profile.isolated_app_meter);
        let mut changed=DuckingConfig{trigger_app_key:"other.exe".into(),..stale.clone()};
        changed.inherit_current_consent(&stale);
        assert!(!changed.isolated_app_meter);
        let mut same=revoked.clone(); same.inherit_current_consent(&stale);
        assert!(same.isolated_app_meter);
    }

    #[test]
    fn meter_context_rejects_stale_aba_and_opt_in_generation() {
        let a=DuckingConfig {enabled:true,trigger_app_key:"a.exe".into(),..Default::default()};
        let mut ctx=AppMeterContext::new(&a);
        let first=ctx.generation;
        let b=DuckingConfig {trigger_app_key:"b.exe".into(),..a.clone()};
        assert!(ctx.update(&b,false));
        assert!(!ctx.matches(&a));
        assert!(ctx.update(&a,false));
        assert!(ctx.generation>first && ctx.matches(&a));
        let before=ctx.generation;
        assert!(ctx.update(&DuckingConfig{isolated_app_meter:true,..a.clone()},false));
        assert!(ctx.generation>before && !ctx.matches(&a));
    }

    #[test]
    fn target_selection_aba_rotates_meter_epoch_but_numeric_edits_do_not() {
        let a=DuckingConfig {enabled:true,trigger_app_key:"a.exe".into(),target_app_keys:vec!["music.exe".into()],..Default::default()};
        let mut ctx=AppMeterContext::new(&a);
        let first=ctx.generation;
        let numeric=DuckingConfig{threshold:0.2,duck_level:0.6,release_hold_ms:300,fade_ms:100,..a.clone()};
        assert!(!ctx.matches_confirmed(&numeric),"persisted numeric change has no engine acknowledgment yet");
        assert!(!ctx.update(&numeric,false));
        assert_eq!(ctx.generation,first);
        assert!(ctx.matches_confirmed(&numeric));
        assert!(!ctx.matches_confirmed(&a));
        let b=DuckingConfig{target_app_keys:vec!["other.exe".into()],..a.clone()};
        assert!(ctx.update(&b,false));
        assert!(!ctx.matches(&a));
        assert!(ctx.update(&a,false));
        assert!(ctx.generation>first && ctx.matches(&a));
        let before=ctx.generation;
        assert!(ctx.update(&DuckingConfig{duck_mode:"all_except".into(),whitelist_app_keys:vec!["voice.exe".into()],..a},false));
        assert!(ctx.generation>before);
    }

    #[test]
    fn full_replacement_and_failed_confirmation_invalidate_old_edits() {
        let a=DuckingConfig{threshold:0.31,..Default::default()};
        let mut ctx=AppMeterContext::new(&a);
        let old=ctx.generation;
        let imported=DuckingConfig{threshold:0.42,..a.clone()};
        assert!(ctx.matches(&imported),"same nonnumeric context");
        assert!(!ctx.matches_confirmed(&imported),"cannot tag a pending full replacement as acknowledged");
        assert!(ctx.update(&imported,true),"full import must rotate epoch even for same source");
        assert!(ctx.generation>old && ctx.matches_confirmed(&imported));
        let imported_epoch=ctx.generation;
        ctx.invalidate_confirmation();
        assert!(!ctx.matches_confirmed(&imported),"failed engine ACK must not look confirmed");
        assert_eq!(ctx.generation,imported_epoch,"old exact selection token remains available only to revoke");
        assert!(ctx.update(&imported,false),"new successful acknowledgement gets a fresh epoch");
        assert!(ctx.generation>imported_epoch);
        assert!(ctx.matches_confirmed(&imported));
    }

    #[test]
    fn opaque_meter_endpoint_coverage_compares_exact_complete_unique_ids() {
        let active = ["Vendor:Headset#Audio", "virtual-render/Media"];
        assert!(exact_meter_endpoint_coverage(active, ["virtual-render/Media", "Vendor:Headset#Audio"]));
        // Opaque symbolic IDs are valid; case-distinct IDs remain distinct.
        assert!(exact_meter_endpoint_coverage(["A", "a"], ["a", "A"]));
        assert!(!exact_meter_endpoint_coverage(active, ["Vendor:headset#Audio", "virtual-render/Media"]));
        assert!(!exact_meter_endpoint_coverage(active, ["Vendor:Headset#Audio"]));
        assert!(!exact_meter_endpoint_coverage(active, ["Vendor:Headset#Audio", "virtual-render/Media", "extra"]));
        assert!(!exact_meter_endpoint_coverage(["A", "A"], ["A"]));
        assert!(!exact_meter_endpoint_coverage(["A"], ["A", "A"]));
        assert!(!exact_meter_endpoint_coverage([""], [""]));
        assert!(!exact_meter_endpoint_coverage([], []));
    }

    #[test]
    fn isolated_scan_requires_current_generation_complete_recent_topology() {
        let at=Instant::now(); let scan=IsolatedScan{at,config_generation:5,sessions:vec![],blocked_pids:HashSet::new()};
        assert!(scan.current(5,at,false));
        assert!(!scan.current(4,at,false));
        assert!(!scan.current(5,at,true));
        assert!(!scan.current(5,at+Duration::from_secs(2),false));
    }

    #[test]
    fn process_derived_peak_never_leaves_local_meter_via_remote_or_probe() {
        let f=MeterFrame {master_peak:0.4,mic_peak:0.1,trigger_peak:0.7,ducking_active:true,
            app_meter_status:Some(AppMeterStatus{app_key:"voice.exe".into(),state:AppMeterState::Ready,config_generation:"2".into(),generation:"3".into()}),
            groups:HashMap::from([("voice.exe".into(),0.7),("music.exe".into(),0.5)]),
            app_peaks:HashMap::from([("voice.exe".into(),0.7),("music.exe".into(),0.5)]),
            output_peaks:HashMap::new(),input_peaks:HashMap::new(),sessions:HashMap::new()};
        let f=redact_isolated_level(f);
        assert!(f.app_meter_status.is_none()); assert_eq!(f.trigger_peak,0.0);
        assert!(!f.groups.contains_key("voice.exe") && !f.app_peaks.contains_key("voice.exe"));
        assert_eq!(f.groups["music.exe"],0.5); assert_eq!(f.master_peak,0.4);
    }

    #[test]
    fn duck_hint_only_at_the_start_of_a_conversation() {
        let t0 = Instant::now();
        let s = |secs: u64| t0 + Duration::from_secs(secs);
        assert!(duck_hint_due(t0, None, None, true), "first ducking ever");
        assert!(!duck_hint_due(t0, None, None, false), "nothing started");
        // Next phrase of the same call: ducking was active 3 s ago.
        assert!(!duck_hint_due(s(40), Some(s(37)), Some(t0), true));
        // A new conversation after a minute of quiet.
        assert!(duck_hint_due(s(100), Some(s(60)), Some(t0), true));
        // Quiet long enough, but the hint itself was shown 10 s ago.
        assert!(!duck_hint_due(s(100), Some(s(60)), Some(s(90)), true));
    }

    #[test]
    fn gain_stack_combines_ducking_and_peak_guard_without_touching_user_level() {
        let mut ducking = DuckingEngine::new(DuckingConfig {
            enabled: true,
            target_app_keys: vec!["game.exe".to_string()],
            duck_level: 0.30,
            fade_ms: 20,
            ..DuckingConfig::default()
        });
        let mut guard = PeakGuardEngine::new(PeakGuardConfig {
            enabled: true,
            ceiling: 0.50,
            app_keys: vec!["game.exe".to_string()],
        });
        let user = 0.80;
        assert!((effective_volume(&ducking, &guard, "game.exe", user) - user).abs() < 1e-6);

        for _ in 0..5 {
            ducking.step(Duration::from_millis(20), 0.5, ["game.exe", "spotify.exe"]);
        }
        let ducked = effective_volume(&ducking, &guard, "game.exe", user);
        assert!((ducked - 0.30).abs() < 0.01, "ducked {ducked}");

        let mut peaks = HashMap::new();
        peaks.insert("game.exe".to_string(), 1.0);
        for _ in 0..10 {
            guard.step(Duration::from_millis(20), &peaks);
        }
        let both = effective_volume(&ducking, &guard, "game.exe", user);
        assert!(both < ducked && both > 0.0, "both {both}");
        // Untargeted apps and the user's own level are never changed.
        assert!((effective_volume(&ducking, &guard, "spotify.exe", 0.6) - 0.6).abs() < 1e-6);

        ducking.reset();
        guard.reset();
        assert!((effective_volume(&ducking, &guard, "game.exe", user) - user).abs() < 1e-6);
    }

    #[test]
    fn perceptual_volume_curve_gives_fine_low_range_resolution() {
        assert!((ui_to_linear(0.0) - 0.0).abs() < 1e-6);
        assert!((ui_to_linear(0.3) - 0.09).abs() < 1e-5);
        assert!((ui_to_linear(0.5) - 0.25).abs() < 1e-5);
        assert!((ui_to_linear(1.0) - 1.0).abs() < 1e-6);
        assert!((linear_to_ui(ui_to_linear(0.28)) - 0.28).abs() < 1e-5);
    }

    #[test]
    fn canonical_identity_collapses_steam_helpers_and_versioned_discord() {
        let (k1, n1) = canonical_app_identity(
            r"C:\Program Files (x86)\Steam\steam.exe",
            "Steam Client Bootstrapper",
        );
        let (k2, n2) = canonical_app_identity(
            r"C:\Program Files (x86)\Steam\bin\cef\cef.win64\steamwebhelper.exe",
            "Steam Client WebHelper",
        );
        assert_eq!(k1, "steam.exe");
        assert_eq!(k1, k2);
        assert_eq!(n1, "Steam");
        assert_eq!(n2, "Steam");

        let (d1, dn) = canonical_app_identity(
            r"C:\Users\user\AppData\Local\Discord\app-1.0.9271\Discord.exe",
            "Discord",
        );
        assert_eq!(d1, "discord.exe");
        assert_eq!(dn, "Discord");
    }

    #[test]
    fn display_service_filter_preserves_regular_mixed_and_system_sounds_groups() {
        let service = [true, true].iter().all(|v| *v);
        let mixed = [true, false].iter().all(|v| *v);
        for hide in [true, false] {
            assert_eq!(display_group_hidden(false, hide, service), hide);
            assert!(!display_group_hidden(false, hide, mixed));
            assert!(!display_group_hidden(false, hide, false));
            assert!(display_group_hidden(true, hide, false));
            assert_eq!(
                display_group_hidden(false, hide, is_background_service_exe("svchost.exe")),
                hide
            );
            assert!(!display_group_hidden(
                false,
                hide,
                is_background_service_exe("discord.exe")
            ));
            // The dedicated Windows system-sounds channel is not a service.
            assert!(!display_group_hidden(
                false,
                hide,
                is_background_service_exe("__system_sounds__")
            ));
        }
    }

    #[test]
    fn background_service_filter_catches_sonar_and_nvidia_but_keeps_user_apps() {
        assert!(is_background_service_exe("nvcontainer.exe"));
        assert!(is_background_service_exe("SteelSeriesSonar.exe"));
        assert!(is_background_service_exe("svchost.exe"));
        assert!(!is_background_service_exe("deadlock.exe"));
        assert!(!is_background_service_exe("discord.exe"));
        assert!(!is_background_service_exe("steam.exe"));
    }

    #[test]
    fn multi_device_deduplication_drops_expired_and_dormant_sessions() {
        let items = vec![
            SessionDedupeItem {
                index: 0,
                session_id: "dev1|chrome|1".to_string(),
                app_key: "chrome.exe".to_string(),
                device_id: "dev1".to_string(),
                state: SessionPlayState::Inactive,
                is_system_sounds: false,
            },
            SessionDedupeItem {
                index: 1,
                session_id: "dev2|chrome|1".to_string(),
                app_key: "chrome.exe".to_string(),
                device_id: "dev2".to_string(),
                state: SessionPlayState::Active,
                is_system_sounds: false,
            },
            SessionDedupeItem {
                index: 2,
                session_id: "dev1|discord|1".to_string(),
                app_key: "discord.exe".to_string(),
                device_id: "dev1".to_string(),
                state: SessionPlayState::Active,
                is_system_sounds: false,
            },
            SessionDedupeItem {
                index: 3,
                session_id: "dev3|discord|2".to_string(),
                app_key: "discord.exe".to_string(),
                device_id: "dev3".to_string(),
                state: SessionPlayState::Active,
                is_system_sounds: false,
            },
            SessionDedupeItem {
                index: 4,
                session_id: "dev2|dead|1".to_string(),
                app_key: "dead.exe".to_string(),
                device_id: "dev2".to_string(),
                state: SessionPlayState::Expired,
                is_system_sounds: false,
            },
            SessionDedupeItem {
                index: 5,
                session_id: "dev1|sys".to_string(),
                app_key: "__system_sounds__".to_string(),
                device_id: "dev1".to_string(),
                state: SessionPlayState::Inactive,
                is_system_sounds: true,
            },
            SessionDedupeItem {
                index: 6,
                session_id: "dev2|sys".to_string(),
                app_key: "__system_sounds__".to_string(),
                device_id: "dev2".to_string(),
                state: SessionPlayState::Inactive,
                is_system_sounds: true,
            },
        ];

        let kept = deduplicate_multi_device_sessions(&items, Some("dev1"), &HashMap::new());
        // Chrome keeps active dev2; Discord keeps BOTH active streams (dev1 + dev3); dead dropped; System Sounds keeps default dev1.
        assert_eq!(kept, vec![1, 2, 3, 5]);
    }

    #[test]
    fn scene_crossfade_interpolates_smoothly_over_200ms() {
        let mut fade = SceneFadeState {
            elapsed: Duration::ZERO,
            duration: Duration::from_millis(200),
            master_start: 1.0,
            master_target: 0.5,
            app_fades: HashMap::new(),
        };
        let (mid_master, mid_s, done_mid) = fade.sample(Duration::from_millis(100));
        assert!(!done_mid);
        assert!((mid_s - 0.5).abs() < 0.01);
        assert!((mid_master - 0.75).abs() < 0.01);

        let (end_master, end_s, done_end) = fade.sample(Duration::from_millis(100));
        assert!(done_end);
        assert!((end_s - 1.0).abs() < 1e-5);
        assert!((end_master - 0.5).abs() < 1e-5);
    }

    #[test]
    fn device_badge_formatting_is_concise() {
        assert_eq!(
            short_device_badge("SteelSeries Sonar - Media (SteelSeries Sonar Virtual Audio Device)"),
            "SONAR · MEDIA"
        );
        assert_eq!(
            short_device_badge("Наушники гарнитуры (G435 Wireless Gaming Headset)"),
            "G435 HEADSET"
        );
    }

    #[test]
    fn stereo_balance_gains_and_inverse_are_accurate() {
        assert_eq!(balance_to_stereo_gains(0.0), [1.0, 1.0]);
        assert_eq!(balance_to_stereo_gains(0.02), [1.0, 1.0]);
        let left_half = balance_to_stereo_gains(-0.5);
        assert!((left_half[0] - 1.0).abs() < 1e-5);
        assert!((left_half[1] - 0.5).abs() < 1e-5);
        let right_full = balance_to_stereo_gains(1.0);
        assert!((right_full[0] - 0.0).abs() < 1e-5);
        assert!((right_full[1] - 1.0).abs() < 1e-5);

        assert!((stereo_gains_to_balance(1.0, 0.5) - (-0.5)).abs() < 1e-5);
        assert!((stereo_gains_to_balance(0.25, 1.0) - 0.75).abs() < 1e-5);
        assert_eq!(stereo_gains_to_balance(1.0, 1.0), 0.0);
    }

    #[test]
    fn sleep_fade_counts_down_then_ramps_smoothly_to_mute() {
        let mut sleep = SleepFadeState::new(10, 0.8);
        assert_eq!(sleep.remaining_seconds(), 18);
        assert!(sleep.advance(Duration::from_secs(5), 0.8).is_none());
        assert_eq!(sleep.remaining_seconds(), 13);

        // Cross into the 8s ramp
        let mid = sleep.advance(Duration::from_secs(9), 0.8).unwrap();
        assert!(!mid.1);
        assert!((mid.0 - 0.4).abs() < 0.02);

        let end = sleep.advance(Duration::from_secs(4), 0.4).unwrap();
        assert!(end.1);
        assert!(end.0 < 1e-5);
    }

    #[test]
    fn dca_peer_volumes_preserve_relative_offset_and_bounds() {
        let peers = vec![
            ("discord.exe".to_string(), 0.60),
            ("music.exe".to_string(), 0.25),
        ];
        let next = compute_dca_peer_volumes(0.80, 0.70, &peers);
        assert!((next[0].1 - 0.50).abs() < 1e-5);
        assert!((next[1].1 - 0.15).abs() < 1e-5);

        let clamped_down = compute_dca_peer_volumes(0.80, 0.10, &peers);
        assert!((clamped_down[0].1 - 0.0).abs() < 1e-5);
        assert!((clamped_down[1].1 - 0.0).abs() < 1e-5);
    }

    #[test]
    fn should_apply_safe_ceiling_respects_pinned_and_active_scene_apps() {
        assert_eq!(should_apply_safe_ceiling(1.0, 0.65, false, false), Some(0.65));
        assert_eq!(should_apply_safe_ceiling(0.50, 0.65, false, false), None);
        assert_eq!(should_apply_safe_ceiling(1.0, 0.65, true, false), None);
        assert_eq!(should_apply_safe_ceiling(1.0, 0.65, false, true), None);
    }
}
