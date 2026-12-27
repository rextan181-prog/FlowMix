use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use crate::output_eq::{EqScope, OutputEq};

/// Current on-disk `config.json` schema version (bumped on breaking migrations).
pub const CONFIG_VERSION: u32 = 2;

thread_local! {
    static DROPPED_CONFIG_ITEMS: Cell<usize> = const { Cell::new(0) };
}

/// Resets the per-thread counter of config list entries skipped by [`lenient_vec`].
pub fn reset_dropped_config_items() {
    DROPPED_CONFIG_ITEMS.with(|c| c.set(0));
}

/// Number of config list entries skipped by [`lenient_vec`] since the last reset on this thread.
pub fn dropped_config_items() -> usize {
    DROPPED_CONFIG_ITEMS.with(|c| c.get())
}

pub(crate) fn note_dropped_config_item() {
    DROPPED_CONFIG_ITEMS.with(|c| c.set(c.get() + 1));
}

/// Deserializes a list while skipping individual malformed entries (instead of failing the whole
/// `config.json`). Skipped entries are counted so the loader can keep a copy of the original file.
pub fn lenient_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = serde_json::Value::deserialize(deserializer)?;
    let items = match raw {
        serde_json::Value::Array(items) => items,
        serde_json::Value::Null => return Ok(Vec::new()),
        other => {
            tracing::warn!("config: expected a list, got {other}; using an empty list");
            DROPPED_CONFIG_ITEMS.with(|c| c.set(c.get() + 1));
            return Ok(Vec::new());
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match serde_json::from_value::<T>(item) {
            Ok(v) => out.push(v),
            Err(err) => {
                tracing::warn!("config: skipped malformed entry: {err}");
                DROPPED_CONFIG_ITEMS.with(|c| c.set(c.get() + 1));
            }
        }
    }
    Ok(out)
}

/// Keep each profile's original JSON until its typed decoder has run. The generic
/// lenient_vec uses Value, which collapses duplicate endpoint keys before the
/// independent EQ reader can quarantine conflicting curves.
fn read_audio_profiles<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<AudioProfile>, D::Error> {
    use serde_json::value::RawValue;
    let field = Box::<RawValue>::deserialize(deserializer)?;
    let raw = field.get().trim();
    if raw == "null" {
        return Ok(Vec::new());
    }
    if !raw.starts_with('[') {
        note_dropped_config_item();
        return Ok(Vec::new());
    }
    // Borrow items from this single raw field, rather than copying all profiles.
    let items = serde_json::from_str::<Vec<&RawValue>>(raw).map_err(serde::de::Error::custom)?;
    let mut profiles = Vec::with_capacity(items.len());
    for item in items {
        match serde_json::from_str::<AudioProfile>(item.get()) {
            Ok(profile) => profiles.push(profile),
            Err(err) => {
                tracing::warn!("config: skipped malformed profile: {err}");
                note_dropped_config_item();
            }
        }
    }
    Ok(profiles)
}

fn default_one() -> f32 {
    1.0
}

fn default_eq_kind() -> String {
    "PK".to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeviceFlow {
    Render,
    Capture,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub flow: DeviceFlow,
    pub is_default: bool,
    pub volume: f32,
    pub muted: bool,
    #[serde(default)]
    pub sample_rate_hz: u32,
    #[serde(default)]
    pub bits_per_sample: u16,
    #[serde(default)]
    pub is_float: bool,
    #[serde(default)]
    pub channels: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioSessionItem {
    pub session_id: String,
    pub pid: u32,
    pub display_name: String,
    pub volume: f32,
    pub muted: bool,
    pub is_ducked: bool,
    pub is_system_sounds: bool,
    pub device_id: String,
    pub device_name: String,
    #[serde(default)]
    pub short_device_name: String,
    pub is_active_session: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppChannelGroup {
    /// Canonical channel key (`app_key` for active cross-device apps, `app_key::pinned` when offline)
    pub group_id: String,
    pub app_key: String,
    pub exe_path: String,
    pub app_name: String,
    pub icon_base64: Option<String>,
    pub device_id: String,
    pub device_name: String,
    pub short_device_name: String,
    #[serde(default)]
    pub device_count: usize,
    pub is_default_device: bool,
    pub is_active: bool,
    pub is_pinned: bool,
    #[serde(default)]
    pub is_locked: bool,
    #[serde(default)]
    pub is_system_service: bool,
    pub is_muted: bool,
    pub is_soloed: bool,
    pub is_ducked: bool,
    #[serde(default)]
    pub dca_group: Option<String>,
    #[serde(default)]
    pub is_peak_guarded: bool,
    #[serde(default)]
    pub peak_guard_active: bool,
    pub volume: f32,
    #[serde(default)]
    pub balance: f32,
    pub sessions: Vec<AudioSessionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioSnapshot {
    /// Decimal, process-local monotonic capture revision. Never config data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_audio_revision: Option<String>,
    pub outputs: Vec<AudioDevice>,
    pub inputs: Vec<AudioDevice>,
    pub default_output_id: Option<String>,
    pub default_input_id: Option<String>,
    pub master_volume: f32,
    pub master_muted: bool,
    #[serde(default)]
    pub default_input_muted: bool,
    pub groups: Vec<AppChannelGroup>,
    pub active_profile_id: Option<String>,
    pub ducking_active: bool,
    pub per_app_routing_supported: bool,
    pub com_apartment: String,
    #[serde(default)]
    pub sleep_fade_remaining_sec: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeterFrame {
    pub master_peak: f32,
    pub mic_peak: f32,
    pub trigger_peak: f32,
    pub ducking_active: bool,
    /// Selected app-source measurement readiness; absent for disabled, mic/input/output.
    #[serde(default)]
    pub app_meter_status: Option<AppMeterStatus>,
    /// Keyed by `group_id` for channel strip peak meters
    pub groups: HashMap<String, f32>,
    /// Keyed by `app_key`
    pub app_peaks: HashMap<String, f32>,
    /// Keyed by `output::{device_id}`
    #[serde(default)]
    pub output_peaks: HashMap<String, f32>,
    /// Keyed by `input::{device_id}`
    #[serde(default)]
    pub input_peaks: HashMap<String, f32>,
    /// Keyed by `session_id`
    pub sessions: HashMap<String, f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppMeterState {
    ConsentRequired,
    WaitingForApp,
    Acquiring,
    Ready,
    Ambiguous,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppMeterStatus {
    pub app_key: String,
    pub state: AppMeterState,
    /// Decimal u64 strings: no precision loss across the JS boundary.
    pub config_generation: String,
    pub generation: String,
}

fn default_duck_mode() -> String {
    "targets".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DuckingConfig {
    pub enabled: bool,
    /// "__mic__", "input::{device_id}", "output::{device_id}", or canonical app_key
    pub trigger_app_key: String,
    /// Explicit local consent for peak-only process-loopback, never imported.
    #[serde(default)]
    pub isolated_app_meter: bool,
    pub target_app_keys: Vec<String>,
    /// "targets" (only selected apps) | "all_except" (duck all except trigger, system sounds & whitelist)
    #[serde(default = "default_duck_mode")]
    pub duck_mode: String,
    #[serde(default)]
    pub whitelist_app_keys: Vec<String>,
    /// Linear peak threshold (0.01..=1.0), default 0.05 (5%)
    pub threshold: f32,
    /// Target perceptual volume during ducking (0.0..=1.0), default 0.20 (20%)
    pub duck_level: f32,
    /// Release hold time after trigger drops below threshold (ms), default 1500
    pub release_hold_ms: u64,
    /// Smooth fade duration (ms), default 250
    pub fade_ms: u64,
}

impl DuckingConfig {
    pub(crate) fn has_app_source(&self) -> bool {
        let key = self.trigger_app_key.as_str();
        !key.trim().is_empty() && !key.starts_with("__")
            && !key.starts_with("input::") && !key.starts_with("output::")
    }

    /// Generic preference writes can revoke, but cannot grant consent (a
    /// stale slider/flyout may still be carrying an obsolete true value).
    pub(crate) fn restrict_consent(&mut self, previous: &Self) {
        self.isolated_app_meter &= previous.isolated_app_meter
            && previous.trigger_app_key == self.trigger_app_key && self.has_app_source();
    }

    /// Saved scenes are preferences, never a grant. Only an authorization
    /// that is *currently* present for the exact same source may survive.
    pub(crate) fn inherit_current_consent(&mut self, previous: &Self) {
        self.isolated_app_meter = previous.isolated_app_meter
            && previous.trigger_app_key == self.trigger_app_key && self.has_app_source();
    }
}

impl Default for DuckingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            trigger_app_key: "__mic__".to_string(),
            isolated_app_meter: false,
            target_app_keys: Vec::new(),
            duck_mode: "targets".to_string(),
            whitelist_app_keys: Vec::new(),
            threshold: 0.05,
            duck_level: 0.20,
            release_hold_ms: 1500,
            fade_ms: 250,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HotkeyAction {
    MuteApp { app_key: String, app_name: Option<String> },
    ActiveWindowMute,
    ActiveWindowVolumeDelta { delta: i32 },
    ToggleOutputDevice,
    ToggleMicMute,
    ApplyProfile { profile_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotkeyBinding {
    pub id: String,
    /// Modifiers bitmask: 1=ALT, 2=CTRL, 4=SHIFT, 8=WIN
    #[serde(default)]
    pub modifiers: u32,
    /// Win32 virtual key code
    pub vk: u32,
    /// Human-readable combo label, e.g. "Alt + M"
    #[serde(default)]
    pub shortcut_label: String,
    pub action: HotkeyAction,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub registration_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedAppConfig {
    pub app_key: String,
    #[serde(default)]
    pub exe_path: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default = "default_one")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub icon_base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HiddenAppConfig {
    pub app_key: String,
    #[serde(default)]
    pub app_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileAppSetting {
    pub app_key: String,
    #[serde(default)]
    pub exe_path: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default = "default_one")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub balance: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PeakGuardConfig {
    pub enabled: bool,
    pub ceiling: f32,
    #[serde(default)]
    pub app_keys: Vec<String>,
}

impl Default for PeakGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ceiling: 0.82,
            app_keys: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteServerConfig {
    pub enabled: bool,
    pub port: u16,
    #[serde(default)]
    pub pin: String,
}

impl Default for RemoteServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 7420,
            pin: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteStatus {
    pub running: bool,
    pub port: u16,
    pub urls: Vec<String>,
    pub pin_required: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub qr_svgs: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AudioMirrorConfig {
    pub enabled: bool,
    #[serde(default)]
    pub source_device_id: Option<String>,
    #[serde(default)]
    pub target_device_id: Option<String>,
    #[serde(default = "default_mirror_gain")]
    pub gain: f32,
}

fn default_mirror_gain() -> f32 {
    1.0
}

impl Default for AudioMirrorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            source_device_id: None,
            target_device_id: None,
            gain: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AudioMirrorStatus {
    #[serde(default)] pub config_generation: Option<String>,
    #[serde(default)] pub applied_generation: Option<String>,
    #[serde(default)] pub pending: bool,
    pub active: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct HoldDuckShortcut {
    pub enabled: bool,
    pub modifiers: u32,
    pub vk: u32,
    #[serde(default)]
    pub shortcut_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduleRule {
    pub id: String,
    pub time_hhmm: String,
    pub profile_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ScheduleConfig {
    pub enabled: bool,
    #[serde(deserialize_with = "lenient_vec")]
    pub rules: Vec<ScheduleRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EqBandConfig {
    #[serde(default = "default_eq_kind")]
    pub kind: String, // "LSC" | "PK" | "HSC"
    pub freq_hz: f32,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default = "default_one")]
    pub q: f32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Independent of the six hand-edited profile bands. Only the full settings backup
/// includes these device bindings; shared scenes must remain portable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeadphoneCorrection {
    pub model: String,
    pub source: String,
    pub preamp_db: f32,
    pub bands: Vec<EqBandConfig>,
    pub enabled: bool,
}

impl HeadphoneCorrection {
    pub fn is_valid(&self) -> bool {
        let valid_label = |s: &str| {
            !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
        };
        valid_label(&self.model)
            && valid_label(&self.source)
            && (-48.0..=0.0).contains(&self.preamp_db)
            && (1..=32).contains(&self.bands.len())
            && self.bands.iter().all(|b| {
                b.enabled
                    && matches!(b.kind.as_str(), "LSC" | "HSC" | "PK")
                    && (10.0..=22000.0).contains(&b.freq_hz)
                    && (-24.0..=24.0).contains(&b.gain_db)
                    && (0.1..=20.0).contains(&b.q)
            })
    }
}

/// Reject a broken set of filters as a unit. Omitting just one filter can change
/// the gain substantially. Keep other devices and the rest of the user's settings.
fn read_corrections<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<HashMap<String, HeadphoneCorrection>, D::Error> {
    use serde::de::{MapAccess, Visitor};
    use serde_json::value::RawValue;

    struct Corrections;
    impl<'de> Visitor<'de> for Corrections {
        type Value = HashMap<String, HeadphoneCorrection>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a map of output IDs to headphone corrections")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
            let mut valid = HashMap::new();
            // The original spelling matters to legacy code; use folded IDs
            // only for detecting conflicts. A bare legacy GUID is never
            // promoted into a full independent render endpoint.
            let mut seen: HashMap<String, String> = HashMap::new();
            while let Some((id, raw)) = entries.next_entry::<String, &RawValue>()? {
                if crate::eq_apo::endpoint_guid(&id).is_none() {
                    note_dropped_config_item();
                    continue;
                }
                let identity = id.to_ascii_lowercase();
                if let Some(first) = seen.get(&identity) {
                    valid.remove(first);
                    note_dropped_config_item();
                    continue;
                }
                seen.insert(identity, id.clone());
                match serde_json::from_str::<HeadphoneCorrection>(raw.get()) {
                    Ok(correction) if correction.is_valid() => {
                        valid.insert(id, correction);
                    }
                    _ => note_dropped_config_item(),
                }
            }
            Ok(valid)
        }
    }

    let field = Box::<RawValue>::deserialize(deserializer)?;
    let raw = field.get().trim();
    if raw == "null" {
        return Ok(HashMap::new());
    }
    if !raw.starts_with('{') {
        note_dropped_config_item();
        return Ok(HashMap::new());
    }
    serde_json::Deserializer::from_str(raw)
        .deserialize_map(Corrections)
        .map_err(serde::de::Error::custom)
}

/// An intentional app route, not a route observed in a Windows mixer snapshot.
/// None is explicitly "System default"; an absent entry leaves the app alone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileAppRoute {
    pub app_key: String,
    #[serde(deserialize_with = "read_explicit_output")]
    pub output_device_id: Option<String>,
}

fn read_explicit_output<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub is_builtin: bool,
    #[serde(default)]
    pub output_device_id: Option<String>,
    /// Used only when a configured primary output is not available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_output_device_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec", skip_serializing_if = "Vec::is_empty")]
    pub app_output_routes: Vec<ProfileAppRoute>,
    #[serde(default)]
    pub input_device_id: Option<String>,
    #[serde(default = "default_one")]
    pub master_volume: f32,
    #[serde(default)]
    pub master_muted: bool,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub app_settings: Vec<ProfileAppSetting>,
    #[serde(default)]
    pub ducking: DuckingConfig,
    #[serde(default)]
    pub eq_apo_preset: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub eq_bands: Vec<EqBandConfig>,
    #[serde(default = "default_true")]
    pub eq_auto_preamp: bool,
    /// Machine-local independent manual EQ. Never included in portable scenes.
    #[serde(default, deserialize_with = "crate::output_eq::read_output_eq_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub output_eq: BTreeMap<String, OutputEq>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SidetoneConfig {
    pub enabled: bool,
    #[serde(default)]
    pub input_device_id: Option<String>,
    #[serde(default)]
    pub output_device_id: Option<String>,
    #[serde(default = "default_sidetone_gain")]
    pub gain: f32,
    #[serde(default = "default_sidetone_gate")]
    pub gate_threshold: f32,
}

fn default_sidetone_gain() -> f32 {
    0.55
}

fn default_sidetone_gate() -> f32 {
    0.025
}

impl Default for SidetoneConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            input_device_id: None,
            output_device_id: None,
            gain: 0.55,
            gate_threshold: 0.025,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SidetoneStatus {
    #[serde(default)] pub config_generation: Option<String>,
    #[serde(default)] pub applied_generation: Option<String>,
    #[serde(default)] pub pending: bool,
    pub active: bool,
    pub gate_open: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HudConfig {
    pub enabled: bool,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default = "default_hud_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub click_through: bool,
}

fn default_hud_opacity() -> f32 {
    0.94
}

impl Default for HudConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            x: None,
            y: None,
            opacity: 0.94,
            click_through: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EqApoStatus {
    pub installed: bool,
    pub writable: bool,
    pub config_path: String,
    pub presets: Vec<String>,
    pub active_preset: Option<String>,
    #[serde(default)]
    pub active_device_apo_enabled: Option<bool>,
    pub error: Option<String>,
    #[serde(default)]
    pub output_id: Option<String>,
    #[serde(default)]
    pub before: bool,
    /// Sum of the Preamp lines in FlowMix's block for this output, excluding Includes.
    #[serde(default)]
    pub preamp_db: Option<f32>,
    #[serde(default)]
    pub correction_written: bool,
    #[serde(default)]
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ToggleDevicesConfig {
    pub device_a_id: Option<String>,
    pub device_b_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoSceneRule {
    pub id: String,
    pub exe_name: String,
    pub profile_id: String,
    pub enabled: bool,
}

/// Game detection is separately opt-in, even on installations where the
/// existing explicitly configured AutoScene rules are already enabled.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GameModeConfig {
    pub enabled: bool,
    pub profile_id: Option<String>,
    #[serde(deserialize_with = "lenient_vec")]
    pub excluded_exes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GameProcessStatus {
    pub pid: u32,
    /// String avoids JavaScript precision loss for Win32 FILETIME.
    pub started_at: String,
    pub exe_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GameModeStatus {
    pub phase: String,
    pub reason: String,
    pub process: Option<GameProcessStatus>,
    pub profile_id: Option<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoSceneConfig {
    pub enabled: bool,
    #[serde(deserialize_with = "lenient_vec")]
    pub rules: Vec<AutoSceneRule>,
    #[serde(default)]
    pub active_rule_id: Option<String>,
    #[serde(default)]
    pub game_mode: GameModeConfig,
}

impl Default for AutoSceneConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rules: Vec::new(),
            active_rule_id: None,
            game_mode: GameModeConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningProcessInfo {
    pub exe_name: String,
    pub display_name: String,
}

fn default_true() -> bool {
    true
}

fn default_lang() -> String {
    "en".to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MidiKind {
    Cc,
    Note,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MidiAction {
    AppVolume {
        app_key: String,
        app_name: Option<String>,
    },
    ActiveWindowVolume,
    MasterVolume,
    MuteApp {
        app_key: String,
        app_name: Option<String>,
    },
    ToggleMicMute,
    ApplyProfile {
        profile_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiBinding {
    pub id: String,
    #[serde(default)]
    pub device_name: Option<String>,
    pub channel: u8,
    pub kind: MidiKind,
    pub number: u8,
    pub action: MidiAction,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MidiConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub bindings: Vec<MidiBinding>,
}

impl Default for MidiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bindings: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiDeviceInfo {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MidiActivityEvent {
    pub device_name: String,
    pub channel: u8,
    pub kind: MidiKind,
    pub number: u8,
    pub value: u8,
    pub timestamp_ms: u64,
}

/// Local crash marker, not a portable scene or backup setting. It records
/// only which profile we intended to own temporarily, never route snapshots.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TemporaryProfileRecovery {
    pub previous_profile_id: String,
    pub owned_profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub config_version: u32,
    /// Only filled in the authoritative runtime DTO. Ignored on import/load
    /// and never set on the stored config.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub app_meter_config_generation: Option<String>,
    /// Per-process publication order, never stored or accepted from imports.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub runtime_config_revision: Option<String>,
    pub active_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temporary_profile_recovery: Option<TemporaryProfileRecovery>,
    #[serde(deserialize_with = "read_audio_profiles")]
    pub profiles: Vec<AudioProfile>,
    #[serde(deserialize_with = "lenient_vec")]
    pub pinned_apps: Vec<PinnedAppConfig>,
    pub ducking: DuckingConfig,
    #[serde(deserialize_with = "lenient_vec")]
    pub hotkeys: Vec<HotkeyBinding>,
    pub toggle_devices: ToggleDevicesConfig,
    #[serde(default)]
    pub auto_scenes: AutoSceneConfig,
    #[serde(default = "default_true")]
    pub hide_system_apps: bool,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub hidden_apps: Vec<HiddenAppConfig>,
    #[serde(default)]
    pub locked_apps: Vec<String>,
    #[serde(default)]
    pub channel_order: Vec<String>,
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default)]
    pub start_minimized: bool,
    #[serde(default)]
    pub device_aliases: HashMap<String, String>,
    #[serde(default)]
    pub midi: MidiConfig,
    #[serde(default)]
    pub dca_groups: HashMap<String, String>,
    #[serde(default)]
    pub peak_guard: PeakGuardConfig,
    #[serde(default)]
    pub remote: RemoteServerConfig,
    #[serde(default = "default_true")]
    pub auto_restore_output: bool,
    #[serde(default)]
    pub mirror: AudioMirrorConfig,
    #[serde(default,skip_deserializing,skip_serializing_if="Option::is_none")]
    pub mirror_config_generation: Option<String>,
    #[serde(default)]
    pub hold_duck: HoldDuckShortcut,
    #[serde(default)]
    pub schedule: ScheduleConfig,
    #[serde(default = "default_true")]
    pub onboarding_completed: bool,
    #[serde(default)]
    pub sidetone: SidetoneConfig,
    #[serde(default,skip_deserializing,skip_serializing_if="Option::is_none")]
    pub sidetone_config_generation: Option<String>,
    #[serde(default)]
    pub hud: HudConfig,
    #[serde(default)]
    pub eq_apo_enabled: bool,
    /// Existing settings stay global until the user explicitly opts in.
    #[serde(default)]
    pub eq_scope: EqScope,
    /// Explicit independent-mode activation. Distinct from legacy enabled flags.
    #[serde(default, deserialize_with = "crate::output_eq::read_output_eq_corrections", skip_serializing_if = "BTreeSet::is_empty")]
    pub output_eq_corrections: BTreeSet<String>,
    #[serde(default, deserialize_with = "read_corrections")]
    pub headphone_eq: HashMap<String, HeadphoneCorrection>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub autoeq_dismissed: Vec<String>,
    #[serde(default)]
    pub safe_new_app_ceiling: Option<f32>,
    /// `app_key`s whose low volume Audio Doctor should not mention ("don't remind me").
    #[serde(default)]
    pub doctor_ignored_apps: Vec<String>,
    /// Look for a new release on GitHub at startup and once a day. On by default; the user can
    /// turn it off in Settings ("Check for updates").
    #[serde(default = "default_true")]
    pub check_updates: bool,
}

impl Default for AppConfig {
    /// Fresh-install configuration. Note: `onboarding_completed` keeps its field-level
    /// `default_true` for legacy files that predate onboarding, while fresh installs start `false`.
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            app_meter_config_generation: None,
            runtime_config_revision: None,
            active_profile_id: Some("gaming".to_string()),
            temporary_profile_recovery: None,
            profiles: crate::profiles::default_profiles(),
            pinned_apps: Vec::new(),
            ducking: DuckingConfig::default(),
            hotkeys: Vec::new(),
            toggle_devices: ToggleDevicesConfig::default(),
            auto_scenes: AutoSceneConfig::default(),
            hide_system_apps: true,
            hidden_apps: Vec::new(),
            locked_apps: Vec::new(),
            channel_order: Vec::new(),
            language: "en".to_string(),
            start_minimized: false,
            device_aliases: HashMap::new(),
            midi: MidiConfig::default(),
            dca_groups: HashMap::new(),
            peak_guard: PeakGuardConfig::default(),
            remote: RemoteServerConfig::default(),
            auto_restore_output: true,
            mirror: AudioMirrorConfig::default(),
            mirror_config_generation: None,
            hold_duck: HoldDuckShortcut::default(),
            schedule: ScheduleConfig::default(),
            onboarding_completed: false,
            sidetone: SidetoneConfig::default(),
            sidetone_config_generation: None,
            hud: HudConfig::default(),
            eq_apo_enabled: false,
            eq_scope: EqScope::LegacyGlobal,
            output_eq_corrections: BTreeSet::new(),
            headphone_eq: HashMap::new(),
            autoeq_dismissed: Vec::new(),
            safe_new_app_ceiling: None,
            doctor_ignored_apps: Vec::new(),
            check_updates: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OsdPayload {
    pub title: String,
    pub subtitle: String,
    pub volume: f32,
    pub muted: bool,
    pub show_bar: bool,
    pub icon_base64: Option<String>,
    pub kind: String,
    pub timestamp_ms: u64,
}

#[cfg(test)]
mod eq_config_boundary_tests {
    use super::*;
    use crate::output_eq::{independent_plan, EqScope};
    use crate::profiles::parse_config;

    const A: &str = "{0.0.0.00000000}.{12345678-90ab-cdef-1234-567890abcdef}";
    const B: &str = "{0.0.0.00000000}.{87654321-4321-4321-4321-0987654321ab}";
    const MANUAL: &str = r#"{"enabled":true,"bands":[{"freq_hz":1000,"gain_db":2}]}"#;
    const CORRECTION: &str = r#"{"model":"test","source":"fixture","preamp_db":-3,"enabled":false,"bands":[{"freq_hz":1000,"gain_db":1}]}"#;

    #[test]
    fn production_config_quarantines_duplicate_curves_without_losing_sibling_or_profile() {
        for alias in [A.to_string(), A.to_ascii_uppercase()] {
            let raw = format!(r#"{{
                "eq_scope":"per_output","eq_apo_enabled":true,"active_profile_id":"p",
                "profiles":[{{"id":"p","name":"Custom","output_eq":{{
                    "{A}":{MANUAL},"{alias}":{{"enabled":true}},"{B}":{MANUAL}
                }}}},null,{{"id":"other","name":"Other"}}]
            }}"#);
            let (cfg, dropped) = parse_config(&raw).unwrap();
            assert!(dropped >= 2); // ambiguous output plus unrelated malformed profile
            assert_eq!(cfg.profiles.len(), 2);
            assert_eq!(cfg.active_profile_id.as_deref(), Some("p"));
            assert_eq!(cfg.profiles[0].output_eq.keys().map(String::as_str).collect::<Vec<_>>(), vec![B]);
            assert!(independent_plan(&cfg, &BTreeSet::new()).unwrap().outputs.contains_key(B));
            assert!(!independent_plan(&cfg, &BTreeSet::new()).unwrap().outputs.contains_key(A));
            let (restored, second_drop) = parse_config(&serde_json::to_string(&cfg).unwrap()).unwrap();
            assert_eq!(second_drop, 0);
            assert_eq!(restored.profiles[0].output_eq.len(), 1);
        }
    }

    #[test]
    fn full_config_rejects_conflicting_corrections_even_when_one_is_malformed() {
        for alias in [A.to_string(), A.to_ascii_uppercase()] {
            for (first, second) in [(CORRECTION, CORRECTION), ("null", CORRECTION), (CORRECTION, "null")] {
                let b_upper = B.to_ascii_uppercase();
                let raw = format!(r#"{{
                    "eq_scope":"per_output","eq_apo_enabled":true,
                    "output_eq_corrections":["{A}","{B}"],
                    "headphone_eq":{{"{A}":{first},"{alias}":{second},"{b_upper}":{CORRECTION}}}
                }}"#);
                let (cfg, dropped) = parse_config(&raw).unwrap();
                assert!(dropped > 0);
                assert_eq!(cfg.headphone_eq.len(), 1);
                assert!(cfg.headphone_eq.contains_key(&b_upper)); // retain legacy spelling
                let plan = independent_plan(&cfg, &BTreeSet::new()).unwrap();
                assert!(plan.unresolved_corrections.contains(A));
                assert!(!plan.outputs.contains_key(A));
                assert!(plan.outputs[B].correction.is_some());
            }
        }
    }

    #[test]
    fn importing_a_full_backup_never_turns_duplicate_output_curves_into_audio() {
        use crate::profiles::ProfileStore;
        use std::{fs, time::{SystemTime, UNIX_EPOCH}};
        let dir = std::env::temp_dir().join(format!("flowmix-raw-eq-{}-{}",
            std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        // Prepopulate a valid primary: no HKCU/first-run device detection.
        fs::write(dir.join("config.json"), r#"{"language":"en"}"#).unwrap();
        let mut store = ProfileStore::load_or_default(dir.clone());
        let raw = format!(r#"{{
            "eq_scope":"per_output","eq_apo_enabled":true,"active_profile_id":"p",
            "profiles":[{{"id":"p","name":"P","output_eq":{{"{A}":{MANUAL},"{A}":{MANUAL},"{B}":{MANUAL}}}}}],
            "output_eq_corrections":["{A}","{B}"],
            "headphone_eq":{{"{A}":{CORRECTION},"{A}":{CORRECTION},"{B}":{CORRECTION}}}
        }}"#);
        store.import_json(&raw).unwrap();
        let exported = store.export_json().unwrap();
        let (exported, dropped) = parse_config(&exported).unwrap();
        assert_eq!(dropped, 0);
        let reopened = ProfileStore::load_or_default(dir.clone());
        for cfg in [&store.config, &exported, &reopened.config] {
            let plan = independent_plan(cfg, &BTreeSet::new()).unwrap();
            assert!(plan.unresolved_corrections.contains(A));
            assert!(!plan.outputs.contains_key(A));
            assert!(plan.outputs[B].manual_enabled);
            assert!(plan.outputs[B].correction.is_some());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn raw_profile_boundary_preserves_lenient_recovery_and_value_input() {
        let (nulls, dropped) = parse_config(r#"{"profiles":null,"headphone_eq":null}"#).unwrap();
        assert_eq!(dropped, 0);
        assert_eq!(nulls.eq_scope, EqScope::LegacyGlobal);
        assert!(!nulls.profiles.is_empty()); // normal recovery supplies built-ins
        let (bad, dropped) = parse_config(r#"{"profiles":{},"headphone_eq":[]}"#).unwrap();
        assert_eq!(dropped, 2);
        assert!(bad.headphone_eq.is_empty());
        let value = serde_json::json!({"profiles":[{"id":"one","name":"One"}],"headphone_eq":{}});
        let value_input: AppConfig = serde_json::from_value(value).unwrap();
        assert_eq!(value_input.profiles[0].id, "one");
    }
}
