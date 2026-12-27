//! Audio Doctor: finds common Windows sound problems and offers one-click fixes.
//!
//! `run_checks` is a pure function over a snapshot plus a few system facts (no COM, no registry),
//! so every rule is unit-tested on synthetic snapshots. The UI localizes the text from `id`,
//! `subject` and `target`; Rust only supplies names and the fix to run.

use crate::models::{AudioDevice, AudioSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;

/// Bluetooth Hands-Free (call) mode: mSBC is 16 kHz mono, LC3-SWB 24/32 kHz mono, CVSD 8 kHz.
const HFP_MAX_RATE_HZ: u32 = 24_000;
/// App volume at or below this (UI scale 0..1) counts as "accidentally silent".
const STUCK_APP_VOLUME: f32 = 0.10;

/// Number of `Problem` findings from the last run, for the tray menu label.
pub static PROBLEM_COUNT: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Counted in the red badge.
    Problem,
    /// Shown in the list only: may well be intentional.
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DoctorFix {
    DisableWindowsDucking,
    SetCommunicationsInput { expected_id: String, device_id: String },
    RestoreAppVolume { app_key: String },
    RaiseMaster,
    OpenEqApoConfigurator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorFinding {
    /// Check id: `master_silent`, `win_comms_ducking`, `bt_hands_free`, `eq_apo_not_attached`,
    /// `stuck_app_volume`.
    ///
    /// There is deliberately no "communications device differs from the default output" check:
    /// mixers such as SteelSeries Sonar, Voicemeeter or Wave Link set them apart on purpose
    /// (Gaming vs Chat), and Doctor cannot tell which of the two the user actually hears.
    pub id: String,
    /// Unique per finding (one check can fire for several apps).
    pub key: String,
    pub severity: Severity,
    /// Device or app name (or the Windows ducking setting) the text is about.
    pub subject: String,
    /// Name of the device the fix switches to, when there is one.
    pub target: Option<String>,
    pub fix: Option<DoctorFix>,
    /// Text variant for checks without a fix, e.g. `pick_mic_in_app`.
    pub hint: Option<String>,
    /// `app_key` the user can silence with "don't remind me".
    pub ignore_key: Option<String>,
}

pub struct DoctorInputs<'a> {
    pub snapshot: &'a AudioSnapshot,
    /// Actual default eCommunications capture endpoint, not the Console microphone.
    pub communications_input_id: Option<&'a str>,
    pub aliases: &'a HashMap<String, String>,
    pub ignored_apps: &'a [String],
    /// `windows_audio_settings::CommsDucking::as_str()`: "mute", "reduce80", "reduce50" or "off".
    pub windows_ducking: &'a str,
    pub flowmix_ducking_enabled: bool,
    pub eq_enabled: bool,
    /// `Some(false)`: Equalizer APO is installed but not attached to the default output.
    pub eq_device_attached: Option<bool>,
}

pub fn problem_count(findings: &[DoctorFinding]) -> usize {
    findings.iter().filter(|f| f.severity == Severity::Problem).count()
}

fn display_name(dev: &AudioDevice, aliases: &HashMap<String, String>) -> String {
    aliases
        .get(&dev.id)
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| crate::icon_extractor::clean_device_display_name(&dev.name))
}

/// Same physical headset across its endpoints: "Headset (WH-1000XM4 Hands-Free AG Audio)",
/// "Headphones (WH-1000XM4 Stereo)" and the capture "Headset (WH-1000XM4 Hands-Free AG Audio)"
/// all map to "wh-1000xm4".
fn hardware_key(name: &str) -> String {
    let inner = match (name.find('('), name.rfind(')')) {
        (Some(a), Some(b)) if b > a => &name[a + 1..b],
        _ => name,
    };
    inner
        .to_lowercase()
        .split_whitespace()
        .filter(|w| !matches!(*w, "hands-free" | "handsfree" | "ag" | "audio" | "stereo" | "hands" | "free"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_hands_free_format(dev: &AudioDevice) -> bool {
    dev.sample_rate_hz > 0 && dev.sample_rate_hz <= HFP_MAX_RATE_HZ && dev.channels == 1
}

pub fn run_checks(inp: &DoctorInputs) -> Vec<DoctorFinding> {
    let snap = inp.snapshot;
    let mut out = Vec::new();
    let finding = |id: &str, key: String, severity: Severity, subject: String| DoctorFinding {
        id: id.to_string(),
        key,
        severity,
        subject,
        target: None,
        fix: None,
        hint: None,
        ignore_key: None,
    };
    let default_out = snap
        .default_output_id
        .as_deref()
        .and_then(|id| snap.outputs.iter().find(|d| d.id == id));

    // Master muted or at zero: nothing plays at all. Info: the master bar already shows it, and
    // a deliberate mute must not light the red badge.
    if let Some(dev) = default_out {
        if snap.master_muted || snap.master_volume <= 0.01 {
            let mut f = finding("master_silent", "master_silent".into(), Severity::Info, display_name(dev, inp.aliases));
            f.fix = Some(DoctorFix::RaiseMaster);
            out.push(f);
        }
    }

    // Windows' own "reduce other sounds during calls" fights FlowMix Auto-Ducking.
    if inp.windows_ducking != "off" {
        let severity = if inp.flowmix_ducking_enabled { Severity::Problem } else { Severity::Info };
        let mut f = finding("win_comms_ducking", "win_comms_ducking".into(), severity, inp.windows_ducking.to_string());
        f.fix = Some(DoctorFix::DisableWindowsDucking);
        out.push(f);
    }

    // Bluetooth headset stuck in Hands-Free (call) mode while music plays through it.
    for dev in snap.outputs.iter().filter(|d| is_hands_free_format(d)) {
        let is_default = snap.default_output_id.as_deref() == Some(dev.id.as_str());
        let apps_playing = snap
            .groups
            .iter()
            .any(|g| g.is_active && g.device_id == dev.id && g.sessions.iter().any(|s| s.is_active_session));
        if !is_default && !apps_playing {
            continue;
        }
        let key = hardware_key(&dev.name);
        let headset_mic = |d: &AudioDevice| hardware_key(&d.name) == key;
        let other_mic = snap.inputs.iter().find(|d| !headset_mic(d));
        let current_headset_mic = inp.communications_input_id
            .and_then(|id| snap.inputs.iter().find(|d| d.id == id))
            .filter(|d| headset_mic(d));
        let mut f = finding("bt_hands_free", format!("bt_hands_free:{}", dev.id), Severity::Problem, display_name(dev, inp.aliases));
        match (other_mic, current_headset_mic) {
            (Some(mic), Some(current)) => {
                f.target = Some(display_name(mic, inp.aliases));
                f.fix = Some(DoctorFix::SetCommunicationsInput { expected_id: current.id.clone(), device_id: mic.id.clone() });
            }
            (Some(_), None) => f.hint = Some("pick_mic_in_app".into()),
            (None, _) => f.hint = Some("no_other_mic".into()),
        }
        out.push(f);
    }

    // EQ is on in FlowMix, but Equalizer APO is not attached to the device that plays.
    if inp.eq_enabled && inp.eq_device_attached == Some(false) {
        if let Some(dev) = default_out {
            let mut f = finding("eq_apo_not_attached", "eq_apo_not_attached".into(), Severity::Problem, display_name(dev, inp.aliases));
            f.fix = Some(DoctorFix::OpenEqApoConfigurator);
            out.push(f);
        }
    }

    // An app left muted or near zero. Skip apps FlowMix itself is turning down right now.
    let any_solo = snap.groups.iter().any(|g| g.is_soloed);
    for g in &snap.groups {
        let silent = g.is_muted || g.volume <= STUCK_APP_VOLUME;
        let ours = g.is_ducked || g.peak_guard_active || (any_solo && !g.is_soloed);
        if !g.is_active
            || g.is_system_service
            || g.is_locked
            || g.app_key == "__system_sounds__"
            || !silent
            || ours
            || inp.ignored_apps.iter().any(|k| k == &g.app_key)
        {
            continue;
        }
        let mut f = finding("stuck_app_volume", format!("stuck_app_volume:{}", g.app_key), Severity::Info, g.app_name.clone());
        f.hint = Some(if g.is_muted { "muted" } else { "low" }.into());
        f.fix = Some(DoctorFix::RestoreAppVolume { app_key: g.app_key.clone() });
        f.ignore_key = Some(g.app_key.clone());
        out.push(f);
    }

    out.sort_by_key(|f| f.severity == Severity::Info);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AppChannelGroup, AudioSessionItem, DeviceFlow};

    fn dev(id: &str, name: &str, flow: DeviceFlow, rate: u32, ch: u16) -> AudioDevice {
        AudioDevice {
            id: id.into(),
            name: name.into(),
            flow,
            is_default: false,
            volume: 1.0,
            muted: false,
            sample_rate_hz: rate,
            bits_per_sample: 16,
            is_float: false,
            channels: ch,
        }
    }

    fn group(key: &str, device_id: &str, volume: f32, muted: bool) -> AppChannelGroup {
        AppChannelGroup {
            group_id: key.into(),
            app_key: key.into(),
            exe_path: String::new(),
            app_name: key.trim_end_matches(".exe").into(),
            icon_base64: None,
            device_id: device_id.into(),
            device_name: String::new(),
            short_device_name: String::new(),
            device_count: 1,
            is_default_device: true,
            is_active: true,
            is_pinned: false,
            is_locked: false,
            is_system_service: false,
            is_muted: muted,
            is_soloed: false,
            is_ducked: false,
            dca_group: None,
            is_peak_guarded: false,
            peak_guard_active: false,
            volume,
            balance: 0.0,
            sessions: vec![AudioSessionItem {
                session_id: format!("s-{key}"),
                pid: 1,
                display_name: key.into(),
                volume,
                muted,
                is_ducked: false,
                is_system_sounds: false,
                device_id: device_id.into(),
                device_name: String::new(),
                short_device_name: String::new(),
                is_active_session: true,
            }],
        }
    }

    /// Speakers default, everything healthy.
    fn healthy() -> AudioSnapshot {
        AudioSnapshot {
            runtime_audio_revision: None,
            outputs: vec![
                dev("spk", "Speakers (Realtek(R) Audio)", DeviceFlow::Render, 48_000, 2),
                dev("bt-a2dp", "Headphones (WH-1000XM4 Stereo)", DeviceFlow::Render, 44_100, 2),
                dev("bt-hfp", "Headset (WH-1000XM4 Hands-Free AG Audio)", DeviceFlow::Render, 16_000, 1),
            ],
            inputs: vec![
                dev("bt-mic", "Headset (WH-1000XM4 Hands-Free AG Audio)", DeviceFlow::Capture, 16_000, 1),
                dev("usb-mic", "Microphone (Blue Yeti)", DeviceFlow::Capture, 48_000, 2),
            ],
            default_output_id: Some("spk".into()),
            default_input_id: Some("usb-mic".into()),
            master_volume: 0.6,
            master_muted: false,
            default_input_muted: false,
            groups: vec![group("spotify.exe", "spk", 0.8, false), group("discord.exe", "spk", 1.0, false)],
            active_profile_id: None,
            ducking_active: false,
            per_app_routing_supported: true,
            com_apartment: "MTA".into(),
            sleep_fade_remaining_sec: None,
        }
    }

    fn check(snap: &AudioSnapshot) -> Vec<DoctorFinding> {
        check_with(snap, &[], "off", false, None)
    }

    fn check_with(
        snap: &AudioSnapshot,
        ignored: &[String],
        win_duck: &str,
        eq_enabled: bool,
        eq_attached: Option<bool>,
    ) -> Vec<DoctorFinding> {
        let aliases = HashMap::new();
        run_checks(&DoctorInputs {
            snapshot: snap,
            communications_input_id: snap.default_input_id.as_deref(),
            aliases: &aliases,
            ignored_apps: ignored,
            windows_ducking: win_duck,
            flowmix_ducking_enabled: true,
            eq_enabled,
            eq_device_attached: eq_attached,
        })
    }

    fn ids(f: &[DoctorFinding]) -> Vec<&str> {
        f.iter().map(|x| x.id.as_str()).collect()
    }

    #[test]
    fn healthy_system_has_no_findings() {
        assert!(check(&healthy()).is_empty());
    }

    #[test]
    fn hardware_key_matches_all_endpoints_of_one_headset() {
        assert_eq!(hardware_key("Headset (WH-1000XM4 Hands-Free AG Audio)"), "wh-1000xm4");
        assert_eq!(hardware_key("Headphones (WH-1000XM4 Stereo)"), "wh-1000xm4");
        assert_ne!(hardware_key("Microphone (Realtek(R) Audio)"), hardware_key("Speakers (Blue Yeti)"));
    }

    #[test]
    fn hands_free_threshold_is_24khz_mono() {
        assert!(is_hands_free_format(&dev("a", "x", DeviceFlow::Render, 16_000, 1)));
        assert!(is_hands_free_format(&dev("a", "x", DeviceFlow::Render, 24_000, 1)));
        assert!(!is_hands_free_format(&dev("a", "x", DeviceFlow::Render, 32_000, 1)));
        assert!(!is_hands_free_format(&dev("a", "x", DeviceFlow::Render, 16_000, 2)));
        assert!(!is_hands_free_format(&dev("a", "x", DeviceFlow::Render, 0, 1)), "unknown format is not HFP");
    }

    #[test]
    fn idle_hands_free_endpoint_is_not_reported() {
        // The HFP endpoint always exists for a BT headset; only flag it when sound goes there.
        assert!(check(&healthy()).iter().all(|f| f.id != "bt_hands_free"));
    }

    #[test]
    fn hands_free_default_with_headset_mic_offers_other_mic() {
        let mut s = healthy();
        s.default_output_id = Some("bt-hfp".into());
        s.default_input_id = Some("bt-mic".into());
        let f = check(&s);
        let bt = f.iter().find(|x| x.id == "bt_hands_free").expect("reported");
        assert_eq!(bt.severity, Severity::Problem);
        assert_eq!(bt.fix, Some(DoctorFix::SetCommunicationsInput { expected_id: "bt-mic".into(), device_id: "usb-mic".into() }));
        assert_eq!(bt.target.as_deref(), Some("Microphone (Blue Yeti)"));
    }

    #[test]
    fn hands_free_fix_uses_communications_role_even_when_console_differs() {
        let mut s = healthy();
        s.default_output_id = Some("bt-hfp".into());
        // Console uses USB already. Communications may still use the headset.
        let aliases = HashMap::new();
        let find = |communications_input_id| run_checks(&DoctorInputs {
            snapshot: &s, communications_input_id, aliases: &aliases,
            ignored_apps: &[], windows_ducking: "off", flowmix_ducking_enabled: true,
            eq_enabled: false, eq_device_attached: None,
        }).into_iter().find(|f| f.id == "bt_hands_free").unwrap();
        assert!(matches!(find(Some("bt-mic")).fix, Some(DoctorFix::SetCommunicationsInput { .. })));
        assert!(find(Some("usb-mic")).fix.is_none());
        assert!(find(None).fix.is_none());
        assert!(find(Some("unplugged")).fix.is_none());
    }

    #[test]
    fn hands_free_without_another_mic_gives_hint_not_fix() {
        let mut s = healthy();
        s.default_output_id = Some("bt-hfp".into());
        s.inputs.retain(|d| d.id == "bt-mic");
        s.default_input_id = Some("bt-mic".into());
        let bt = check(&s).into_iter().find(|x| x.id == "bt_hands_free").unwrap();
        assert_eq!(bt.fix, None);
        assert_eq!(bt.hint.as_deref(), Some("no_other_mic"));
    }

    #[test]
    fn hands_free_while_default_mic_is_already_other_points_to_the_app() {
        let mut s = healthy();
        s.groups.push(group("discord.exe", "bt-hfp", 1.0, false));
        let bt = check(&s).into_iter().find(|x| x.id == "bt_hands_free").expect("app plays on HFP");
        assert_eq!(bt.fix, None);
        assert_eq!(bt.hint.as_deref(), Some("pick_mic_in_app"));
    }

    #[test]
    fn master_muted_or_zero_is_reported_without_badge() {
        let mut s = healthy();
        s.master_muted = true;
        let f = check(&s);
        assert_eq!(ids(&f), vec!["master_silent"]);
        assert_eq!(problem_count(&f), 0);
        let mut s = healthy();
        s.master_volume = 0.0;
        assert_eq!(check(&s)[0].fix, Some(DoctorFix::RaiseMaster));
    }

    #[test]
    fn windows_ducking_is_problem_only_when_flowmix_ducks_too() {
        let s = healthy();
        let f = check_with(&s, &[], "reduce80", false, None);
        assert_eq!(f[0].id, "win_comms_ducking");
        assert_eq!(f[0].severity, Severity::Problem);
        assert_eq!(f[0].subject, "reduce80");
        let aliases = HashMap::new();
        let f = run_checks(&DoctorInputs {
            snapshot: &s,
            communications_input_id: s.default_input_id.as_deref(),
            aliases: &aliases,
            ignored_apps: &[],
            windows_ducking: "mute",
            flowmix_ducking_enabled: false,
            eq_enabled: false,
            eq_device_attached: None,
        });
        assert_eq!(f[0].severity, Severity::Info);
    }

    #[test]
    fn stuck_app_is_info_ignorable_and_skips_flowmix_attenuation() {
        let mut s = healthy();
        s.groups[0].volume = 0.05;
        let f = check(&s);
        assert_eq!(ids(&f), vec!["stuck_app_volume"]);
        assert_eq!(f[0].severity, Severity::Info);
        assert_eq!(problem_count(&f), 0, "info findings stay out of the red badge");
        assert_eq!(f[0].ignore_key.as_deref(), Some("spotify.exe"));

        assert!(check_with(&s, &["spotify.exe".into()], "off", false, None).is_empty());

        s.groups[0].is_ducked = true;
        assert!(check(&s).is_empty(), "ducked by FlowMix right now");
        s.groups[0].is_ducked = false;
        s.groups[1].is_soloed = true;
        assert!(check(&s).is_empty(), "silenced by another app's solo");
    }

    #[test]
    fn muted_app_is_reported_but_locked_and_inactive_are_not() {
        let mut s = healthy();
        s.groups[1].is_muted = true;
        assert_eq!(ids(&check(&s)), vec!["stuck_app_volume"]);
        s.groups[1].is_locked = true;
        assert!(check(&s).is_empty());
        s.groups[1].is_locked = false;
        s.groups[1].is_active = false;
        assert!(check(&s).is_empty());
    }

    #[test]
    fn eq_not_attached_needs_eq_enabled_and_known_detach() {
        let s = healthy();
        assert_eq!(ids(&check_with(&s, &[], "off", true, Some(false))), vec!["eq_apo_not_attached"]);
        assert!(check_with(&s, &[], "off", true, None).is_empty());
        assert!(check_with(&s, &[], "off", false, Some(false)).is_empty());
    }

    #[test]
    fn problems_sort_before_info() {
        let mut s = healthy();
        s.groups[0].volume = 0.0;
        s.master_muted = true;
        let f = check_with(&s, &[], "reduce80", false, None);
        assert_eq!(ids(&f), vec!["win_comms_ducking", "master_silent", "stuck_app_volume"]);
        assert_eq!(f[2].hint.as_deref(), Some("low"));
    }

    #[test]
    fn old_config_without_ignore_list_still_loads() {
        let cfg: crate::models::AppConfig = serde_json::from_str(r#"{"config_version": 3}"#).unwrap();
        assert!(cfg.doctor_ignored_apps.is_empty());
    }

    #[test]
    fn fix_round_trips_through_json_for_the_ui() {
        let fix = DoctorFix::SetCommunicationsInput { expected_id: "bt-mic".into(), device_id: "usb-mic".into() };
        let json = serde_json::to_string(&fix).unwrap();
        assert_eq!(json, r#"{"kind":"set_communications_input","expected_id":"bt-mic","device_id":"usb-mic"}"#);
        assert_eq!(serde_json::from_str::<DoctorFix>(&json).unwrap(), fix);
    }
}
