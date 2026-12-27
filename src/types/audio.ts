export type DeviceFlow = "render" | "capture";

export interface AudioDevice {
  id: string;
  name: string;
  flow: DeviceFlow;
  is_default: boolean;
  volume: number;
  muted: boolean;
  sample_rate_hz?: number;
  bits_per_sample?: number;
  is_float?: boolean;
  channels?: number;
}

export interface AudioSessionItem {
  session_id: string;
  pid: number;
  display_name: string;
  volume: number;
  muted: boolean;
  is_ducked: boolean;
  is_system_sounds: boolean;
  device_id: string;
  device_name: string;
  short_device_name: string;
  is_active_session: boolean;
}

export interface AppChannelGroup {
  group_id: string;
  app_key: string;
  exe_path: string;
  app_name: string;
  icon_base64: string | null;
  device_id: string;
  device_name: string;
  short_device_name: string;
  device_count: number;
  is_default_device: boolean;
  is_active: boolean;
  is_pinned: boolean;
  is_locked: boolean;
  is_system_service: boolean;
  is_muted: boolean;
  is_soloed: boolean;
  is_ducked: boolean;
  dca_group?: string | null;
  is_peak_guarded?: boolean;
  peak_guard_active?: boolean;
  volume: number;
  balance: number;
  sessions: AudioSessionItem[];
}

export interface AudioSnapshot {
  /** Monotonic process-local capture revision; assigned by the audio thread, not the UI. */
  runtime_audio_revision?: string;
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  default_output_id: string | null;
  default_input_id: string | null;
  master_volume: number;
  master_muted: boolean;
  default_input_muted: boolean;
  groups: AppChannelGroup[];
  active_profile_id: string | null;
  ducking_active: boolean;
  per_app_routing_supported: boolean;
  com_apartment: string;
  sleep_fade_remaining_sec?: number | null;
}

export type AppMeterState = "consent_required" | "waiting_for_app" | "acquiring" | "ready" | "ambiguous" | "unavailable";

export interface AppMeterStatus {
  app_key: string;
  state: AppMeterState;
  /** Decimal u64 from the authoritative active settings and process-measurement lease. */
  config_generation: string;
  generation: string;
}

export interface MeterFrame {
  /** Only the explicitly selected enabled app trigger; null when disabled or a device source. */
  app_meter_status?: AppMeterStatus | null;
  master_peak: number;
  mic_peak: number;
  trigger_peak: number;
  ducking_active: boolean;
  groups: Record<string, number>;
  app_peaks: Record<string, number>;
  output_peaks: Record<string, number>;
  input_peaks: Record<string, number>;
  sessions: Record<string, number>;
}

export interface DuckingConfig {
  enabled: boolean;
  trigger_app_key: string;
  /** Local opt-in to scoped process peak measurement. Legacy/missing means false. */
  isolated_app_meter?: boolean;
  target_app_keys: string[];
  duck_mode?: "targets" | "all_except";
  whitelist_app_keys?: string[];
  threshold: number;
  duck_level: number;
  release_hold_ms: number;
  fade_ms: number;
}

export type HotkeyAction =
  | { type: "mute_app"; app_key: string; app_name?: string | null }
  | { type: "active_window_mute" }
  | { type: "active_window_volume_delta"; delta: number }
  | { type: "toggle_output_device" }
  | { type: "toggle_mic_mute" }
  | { type: "apply_profile"; profile_id: string };

export interface HotkeyBinding {
  id: string;
  modifiers: number;
  vk: number;
  shortcut_label: string;
  action: HotkeyAction;
  enabled: boolean;
  registration_error?: string | null;
}

export interface PinnedAppConfig {
  app_key: string;
  exe_path: string;
  app_name: string;
  volume: number;
  muted: boolean;
  icon_base64: string | null;
}

export interface ProfileAppSetting {
  app_key: string;
  exe_path: string;
  app_name: string;
  volume: number;
  muted: boolean;
  balance?: number;
}

export interface PeakGuardConfig {
  enabled: boolean;
  ceiling: number;
  app_keys: string[];
}

export interface RemoteServerConfig {
  enabled: boolean;
  port: number;
  pin: string;
}

export interface RemoteStatus {
  running: boolean;
  port: number;
  urls: string[];
  pin_required: boolean;
  error?: string | null;
  qr_svgs?: Record<string, string>;
}

export interface AudioMirrorConfig {
  enabled: boolean;
  source_device_id: string | null;
  target_device_id: string | null;
  gain: number;
}

export interface AudioMirrorStatus {
  config_generation?: string | null;
  applied_generation?: string | null;
  pending?: boolean;
  active: boolean;
  error?: string | null;
}

export interface HoldDuckShortcut {
  enabled: boolean;
  modifiers: number;
  vk: number;
  shortcut_label: string;
}

export interface ScheduleRule {
  id: string;
  time_hhmm: string;
  profile_id: string;
  enabled: boolean;
}

export interface ScheduleConfig {
  enabled: boolean;
  rules: ScheduleRule[];
}

export interface SidetoneConfig {
  enabled: boolean;
  input_device_id: string | null;
  output_device_id: string | null;
  gain: number;
  gate_threshold: number;
}

export interface SidetoneStatus {
  config_generation?: string | null;
  applied_generation?: string | null;
  pending?: boolean;
  active: boolean;
  gate_open: boolean;
  error?: string | null;
}

export interface HudConfig {
  enabled: boolean;
  x?: number | null;
  y?: number | null;
  opacity: number;
  click_through: boolean;
}

export interface EqBandConfig {
  kind: "LSC" | "PK" | "HSC";
  freq_hz: number;
  gain_db: number;
  q: number;
  enabled: boolean;
}

export interface HeadphoneCorrection {
  model: string;
  source: string;
  preamp_db: number;
  bands: EqBandConfig[];
  enabled: boolean;
}

export interface HeadphoneModel {
  name: string;
  presets: HeadphoneCorrection[];
}

/** Opaque references from an explicitly requested online AutoEq results lookup.
 * A source_id expires on the next lookup. No arbitrary URL goes over IPC. */
export interface AutoEqOnlineSource {
  source_id: string;
  model: string;
  source: string;
  recommended: boolean;
}

export interface AutoEqOnlineSources {
  sources: AutoEqOnlineSource[];
  truncated: boolean;
}

export type HeadphoneAction =
  | { kind: "apply"; correction: HeadphoneCorrection }
  | { kind: "enable"; enabled: boolean }
  | { kind: "compare"; before: boolean }
  | { kind: "dismiss" | "forget" };

export interface EqApoStatus {
  installed: boolean;
  writable: boolean;
  config_path: string;
  presets: string[];
  active_preset?: string | null;
  active_device_apo_enabled?: boolean | null;
  output_id?: string | null;
  before?: boolean;
  revision?: number;
  preamp_db?: number | null;
  correction_written?: boolean;
  error?: string | null;
}

export type EqScope = "legacy_global" | "per_output";

export interface OutputEq {
  enabled: boolean;
  bands: EqBandConfig[];
  auto_preamp: boolean;
}

export interface OutputEqMigration {
  copy_manual: { profile_id: string; output_ids: string[]; without_legacy_preset: boolean }[];
  activate_corrections: string[];
}

export interface DeviceEqStatus {
  device_id: string;
  name?: string | null;
  available: boolean;
  apo_attached: boolean | null;
  manual_enabled: boolean;
  correction_saved: boolean;
  correction_enabled: boolean;
  before: boolean;
  manual_written: boolean;
  correction_written: boolean;
  preamp_db: number | null;
  pending: boolean;
  error?: string | null;
}

export interface OutputEqStatus {
  revision: number;
  scope: EqScope;
  profile_id: string | null;
  enabled: boolean;
  installed: boolean;
  writable: boolean;
  error?: string | null;
  file_verified: boolean;
  outputs: Record<string, DeviceEqStatus>;
}

export interface EqApoActionResult {
  action: string;
  target: string;
}

/** A separately remembered, machine-local per-app output. Null explicitly means system default. */
export interface ProfileAppRoute {
  app_key: string;
  output_device_id: string | null;
}

export type ProfileRouteMode = "permanent" | "temporary" | "restore";
export type ProfileRouteState =
  | "pending" | "already_set" | "applied" | "restore_pending" | "suppressed"
  | "apply_failed" | "restore_failed" | "indeterminate" | "unsupported";

/** Policy readback, not a measurement of audible output. Null is SystemDefault only
 * when the associated value is known; observed_known distinguishes unknown. */
export interface ProfileRouteStatus {
  app_key: string;
  mode: ProfileRouteMode;
  state: ProfileRouteState;
  requested_output_id: string | null;
  effective_output_id: string | null;
  effective_known: boolean;
  observed_output_id: string | null;
  observed_known: boolean;
}

export interface AudioProfile {
  /** Per-machine, per-profile manual EQ overrides, keyed by canonical render endpoint ID. */
  output_eq?: Record<string, OutputEq>;
  id: string;
  name: string;
  is_builtin: boolean;
  output_device_id: string | null;
  fallback_output_device_id?: string | null;
  app_output_routes?: ProfileAppRoute[];
  input_device_id: string | null;
  master_volume: number;
  master_muted: boolean;
  app_settings: ProfileAppSetting[];
  ducking: DuckingConfig;
  eq_apo_preset?: string | null;
  eq_bands?: EqBandConfig[];
  eq_auto_preamp?: boolean;
}

export interface ToggleDevicesConfig {
  device_a_id: string | null;
  device_b_id: string | null;
}

export interface AutoSceneRule {
  id: string;
  exe_name: string;
  profile_id: string;
  enabled: boolean;
}

export interface GameModeConfig {
  enabled: boolean;
  profile_id: string | null;
  excluded_exes: string[];
}

export interface GameProcessStatus {
  pid: number;
  /** Win32 FILETIME encoded as a string, never coerced to Number. */
  started_at: string;
  exe_name: string;
}

export type GameModePhase = "idle" | "pending" | "entering" | "active" | "restoring" | "suppressed";
export type GameModeReason =
  | "idle" | "disabled" | "profile_missing" | "no_candidate" | "confirming"
  | "detected" | "already_selected" | "process_exited" | "user_excluded"
  | "preference_changed" | "higher_priority" | "manual_override"
  | "previous_profile_missing" | "apply_failed" | "restore_failed" | "restored" | "recovery_pending";

export interface GameModeStatus {
  phase: GameModePhase;
  reason: GameModeReason;
  process: GameProcessStatus | null;
  profile_id: string | null;
  elapsed_ms: number;
}

export interface AutoSceneConfig {
  enabled: boolean;
  rules: AutoSceneRule[];
  active_rule_id: string | null;
  game_mode?: GameModeConfig;
}

export interface RunningProcessInfo {
  exe_name: string;
  display_name: string;
}

export interface HiddenAppConfig {
  app_key: string;
  app_name: string;
}

export type AppLanguage = "en" | "ru";

export type MidiKind = "cc" | "note";

export type MidiAction =
  | { type: "app_volume"; app_key: string; app_name?: string | null }
  | { type: "active_window_volume" }
  | { type: "master_volume" }
  | { type: "mute_app"; app_key: string; app_name?: string | null }
  | { type: "toggle_mic_mute" }
  | { type: "apply_profile"; profile_id: string };

export interface MidiBinding {
  id: string;
  device_name?: string | null;
  channel: number;
  kind: MidiKind;
  number: number;
  action: MidiAction;
  enabled: boolean;
}

export interface MidiConfig {
  enabled: boolean;
  bindings: MidiBinding[];
}

export interface MidiDeviceInfo {
  id: number;
  name: string;
}

export interface MidiActivityEvent {
  device_name: string;
  channel: number;
  kind: MidiKind;
  number: number;
  value: number;
  timestamp_ms: number;
}

export interface AppConfig {
  eq_scope?: EqScope;
  output_eq_corrections?: string[];
  /** Runtime-only meter context; never persisted or shared in scene codes. */
  app_meter_config_generation?: string;
  /** Monotonic runtime config publication revision (not persisted). */
  runtime_config_revision?: string;
  active_profile_id: string | null;
  profiles: AudioProfile[];
  pinned_apps: PinnedAppConfig[];
  ducking: DuckingConfig;
  hotkeys: HotkeyBinding[];
  toggle_devices: ToggleDevicesConfig;
  auto_scenes: AutoSceneConfig;
  hide_system_apps: boolean;
  hidden_apps: HiddenAppConfig[];
  locked_apps: string[];
  channel_order: string[];
  language?: AppLanguage;
  start_minimized?: boolean;
  device_aliases?: Record<string, string>;
  midi?: MidiConfig;
  dca_groups?: Record<string, string>;
  peak_guard?: PeakGuardConfig;
  remote?: RemoteServerConfig;
  auto_restore_output?: boolean;
  mirror?: AudioMirrorConfig;
  /** Runtime CAS generation, never a persisted preference. */
  mirror_config_generation?: string | null;
  hold_duck?: HoldDuckShortcut;
  schedule?: ScheduleConfig;
  onboarding_completed?: boolean;
  sidetone?: SidetoneConfig;
  /** Runtime CAS generation, never a persisted preference. */
  sidetone_config_generation?: string | null;
  hud?: HudConfig;
  eq_apo_enabled?: boolean;
  headphone_eq?: Record<string, HeadphoneCorrection>;
  autoeq_dismissed?: string[];
  safe_new_app_ceiling?: number | null;
  doctor_ignored_apps?: string[];
  /** Look for a new release on GitHub at startup and once a day (default on). */
  check_updates?: boolean;
}

export type DoctorSeverity = "problem" | "info";

export type DoctorFix =
  | { kind: "disable_windows_ducking" }
  | { kind: "set_communications_input"; expected_id: string; device_id: string }
  | { kind: "restore_app_volume"; app_key: string }
  | { kind: "raise_master" }
  | { kind: "open_eq_apo_configurator" };

export interface DoctorFinding {
  id:
    | "master_silent"
    | "win_comms_ducking"
    | "bt_hands_free"
    | "eq_apo_not_attached"
    | "stuck_app_volume";
  key: string;
  severity: DoctorSeverity;
  subject: string;
  target: string | null;
  fix: DoctorFix | null;
  hint: string | null;
  ignore_key: string | null;
}

export interface DoctorReport {
  findings: DoctorFinding[];
  problems: number;
  ignored_apps: number;
}

export interface OsdPayload {
  title: string;
  subtitle: string;
  volume: number;
  muted: boolean;
  show_bar: boolean;
  icon_base64: string | null;
  kind: string;
  timestamp_ms: number;
}

/** A newer FlowMix release found on GitHub (`check_for_update`, `update://available`). */
export interface UpdateInfo {
  version: string;
  current_version: string;
  date: string | null;
  url: string;
}
