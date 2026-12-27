//! Only a session can supply a peak. Endpoint measurements can veto a mirrored value.
use super::{DuckingEngine, LiveSession, SessionPlayState};
use crate::models::AppMeterState;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use windows::core::Interface;
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, AudioSessionStateExpired, AudioSessionStateInactive,
    IAudioSessionControl2,
};

/// windows-rs returns Ok(creator_pid) even for AUDCLNT_S_NO_SINGLE_PROCESS.
/// Keep the creator for the mixer, but never attribute a shared peak to it.
pub(super) fn session_pid(ctrl: &IAudioSessionControl2) -> (u32, bool) {
    let mut pid = 0;
    // SAFETY: the vtable belongs to this live control, and pid is a valid out parameter.
    let hr = unsafe { (ctrl.vtable().GetProcessId)(ctrl.as_raw(), &mut pid) };
    if hr.is_err() {
        return (0, false);
    }
    (pid, hr == S_OK && pid != 0)
}

// Sonar exposes the mic feed as both a capture endpoint and a virtual render bus.
// Match this specific bus, never generic headsets or Chat/Gaming outputs.
fn is_mic_feed(device: &str) -> bool {
    let name = device.split('(').next().unwrap_or(device).trim();
    name.eq_ignore_ascii_case("SteelSeries Sonar - Microphone")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProcessSource { Inactive, VerifiedExcludedActive, VerifiedActive }

fn active_process_source(verified: bool, system: bool, excluded: bool) -> Result<ProcessSource, ()> {
    if system || !verified { return Err(()); }
    // Exclusion means this session is not root eligibility evidence. It is
    // not in itself proof of a foreign process if fresh ownership is exact.
    Ok(if excluded { ProcessSource::VerifiedExcludedActive } else { ProcessSource::VerifiedActive })
}

#[derive(Clone)]
pub(super) struct SessionMeter {
    ctrl: IAudioSessionControl2,
    meter: Option<IAudioMeterInformation>,
    verified_owner: bool,
    mic_feed: bool,
}

impl SessionMeter {
    pub(super) fn new(ctrl: IAudioSessionControl2, verified_owner: bool, device: &str) -> Self {
        Self {
            meter: ctrl.cast::<IAudioMeterInformation>().ok(),
            ctrl,
            verified_owner,
            mic_feed: is_mic_feed(device),
        }
    }

    /// Source eligibility is independent of the unreliable numerical peak.
    /// A shared or unreadable active session cannot authorize process capture.
    pub(super) fn process_source(&self, pid: u32, system: bool) -> Result<ProcessSource, ()> {
        match unsafe { self.ctrl.GetState() } {
            Ok(s) if s == AudioSessionStateInactive || s == AudioSessionStateExpired => Ok(ProcessSource::Inactive),
            Ok(s) if s == AudioSessionStateActive => active_process_source(
                self.verified_owner && session_pid(&self.ctrl) == (pid, true),
                system, self.mic_feed,
            ),
            _ => Err(()),
        }
    }

    pub(super) fn read(&self, pid: u32, system: bool, muted: bool) -> Sample {
        let raw = self
            .meter
            .as_ref()
            .and_then(|m| unsafe { m.GetPeakValue() }.ok());
        // The topology cache can be 350–1000 ms old. Check positive readings against
        // the same COM object before allowing them to reach the detector.
        let state = match unsafe { self.ctrl.GetState() } {
            Ok(s) if s == AudioSessionStateActive => Some(SessionPlayState::Active),
            Ok(s) if s == AudioSessionStateInactive => Some(SessionPlayState::Inactive),
            Ok(s) if s == AudioSessionStateExpired => Some(SessionPlayState::Expired),
            _ => None,
        };
        let owner_ok = self.verified_owner
            && (system || raw == Some(0.0) || session_pid(&self.ctrl) == (pid, true));
        Sample {
            state,
            raw,
            owner_ok,
            muted,
            mic_feed: self.mic_feed,
        }
    }
}

pub(super) struct Sample {
    state: Option<SessionPlayState>,
    raw: Option<f32>,
    owner_ok: bool,
    muted: bool,
    mic_feed: bool,
}

impl Sample {
    fn accepted(&self) -> Result<f32, &'static str> {
        if !self.owner_ok {
            return Err("unverified_owner");
        }
        if self.mic_feed {
            return Err("sonar_mic_feed");
        }
        if self.state != Some(SessionPlayState::Active) {
            return Err("not_active");
        }
        if self.muted {
            return Err("muted");
        }
        self.raw
            .filter(|p| p.is_finite())
            .map(|p| p.clamp(0.0, 1.0))
            .ok_or("meter_error")
    }

    pub(super) fn peak(&self) -> f32 {
        self.accepted().unwrap_or(0.0)
    }

    pub(super) fn playback<'a>(
        &self,
        app: &str,
        before: Option<f32>,
        after: Option<f32>,
        mut same_output: impl Iterator<Item = (&'a str, f32)>,
    ) -> Result<f32, &'static str> {
        let peak = self.accepted()?;
        // A render-side monitor can report the mixed endpoint under its own PID.
        // The engine period may roll over between COM calls. Compare *exact* values
        // on either side of the read, never a tolerance, ratio or volume threshold.
        // A sole player at unity can legitimately equal the device. Require a
        // distinct, independently audible app on this same device, in this frame.
        if peak > 0.0
            && peak < 1.0
            && (before == Some(peak) || after == Some(peak))
            && same_output.any(|(key, other)| key != app && other > 0.0 && other != peak)
        {
            return Err("endpoint_copy");
        }
        Ok(peak)
    }

    pub(super) fn log(&self, session: &LiveSession, result: Result<f32, &'static str>) {
        // Windows instance IDs often contain the full path under the user's profile.
        let mut id = DefaultHasher::new();
        session.session_id.hash(&mut id);
        let exe = Path::new(&session.exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&session.app_key);
        tracing::debug!(pid = session.pid, exe_name = exe, app_key = %session.app_key,
            session_id = %format_args!("{:016x}", id.finish()), device = %session.device_name,
            session_state = ?self.state, raw_peak = ?self.raw, peak_value = result.unwrap_or_default(),
            reason = result.err().unwrap_or("ok"), "session meter");
    }
}

#[derive(Default)]
pub(super) struct SessionPeaks {
    pub(super) apps: HashMap<String, f32>,
    pub(super) sessions: HashMap<String, f32>,
    output_trigger: f32,
    isolated_trigger: Option<(String, f32)>,
}

impl SessionPeaks {
    pub(super) fn add(
        &mut self,
        duck: &DuckingEngine,
        app: &str,
        session: &str,
        device: &str,
        peak: f32,
    ) {
        self.sessions.insert(session.to_owned(), peak);
        let level = self.apps.entry(app.to_owned()).or_default();
        *level = level.max(peak);
        // A whole-device peak includes the very targets we would attenuate. Build
        // an output trigger from eligible sessions on that output only.
        if duck.config.trigger_app_key.strip_prefix("output::") == Some(device)
            && duck.output_trigger_eligible(app)
        {
            self.output_trigger = self.output_trigger.max(peak);
        }
    }

    /// The ONLY path for an app-source trigger. A scalar session peak can
    /// still be a display hint for other apps but is never app-source proof.
    pub(super) fn isolate_app(&mut self, key: &str, state: AppMeterState, peak: f32) {
        let level = if state == AppMeterState::Ready && peak.is_finite() { peak.clamp(0.0,1.0) } else { 0.0 };
        self.apps.insert(key.to_owned(), level);
        self.isolated_trigger = Some((key.to_owned(), level));
    }

    pub(super) fn trigger(&self, key: &str, mic: f32, inputs: &HashMap<String, f32>) -> f32 {
        match key {
            "__mic__" => mic,
            k if k.starts_with("input::") => inputs.get(k).copied().unwrap_or_default(),
            k if k.starts_with("output::") => self.output_trigger,
            k => self.isolated_trigger.as_ref().filter(|(app, _)| app == k).map_or(0.0, |(_,peak)| *peak),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DuckingConfig;
    use std::time::Duration;

    const CHAT: &str = "discord.exe";
    const MUSIC: &str = "Яндекс Музыка.exe";
    const MIC_BUS: &str = "SteelSeries Sonar - Microphone (SteelSeries Sonar Virtual Audio Device)";

    fn engine(trigger: &str) -> DuckingEngine {
        DuckingEngine::new(DuckingConfig {
            enabled: true,
            trigger_app_key: trigger.into(),
            isolated_app_meter: true,
            target_app_keys: vec![MUSIC.into()],
            threshold: 0.5,
            fade_ms: 250,
            release_hold_ms: 1000,
            ..Default::default()
        })
    }

    fn sample(device: &str, peak: f32) -> Sample {
        Sample {
            raw: Some(peak),
            state: Some(SessionPlayState::Active),
            muted: false,
            owner_ok: true,
            mic_feed: is_mic_feed(device),
        }
    }

    #[test]
    fn excluded_active_session_must_still_have_verified_nonsystem_owner() {
        assert_eq!(active_process_source(true,false,true),Ok(ProcessSource::VerifiedExcludedActive));
        assert_eq!(active_process_source(true,false,false),Ok(ProcessSource::VerifiedActive));
        assert!(active_process_source(false,false,true).is_err());
        assert!(active_process_source(false,false,false).is_err());
        assert!(active_process_source(true,true,true).is_err());
    }

    #[test]
    fn music_on_the_same_output_never_starts_or_sustains_ducking() {
        let mut duck = engine(CHAT);
        for (voice, expected) in [(0.0, false), (0.7, true), (0.0, false)] {
            let mut peaks = SessionPeaks::default();
            peaks.add(&duck, CHAT, "pid1-a", "G435", 0.0);
            peaks.add(&duck, MUSIC, "pid3", "G435", 0.97);
            peaks.add(&duck, CHAT, "pid2", "G435", voice);
            peaks.add(&duck, CHAT, "pid1-b", "G435", 0.0);
            assert_eq!(peaks.sessions["pid2"], voice);
            assert_eq!(peaks.apps[CHAT], voice);
            assert_eq!(peaks.apps[MUSIC], 0.97);
            assert_eq!(peaks.trigger(CHAT, 1.0, &HashMap::new()),0.0);
            peaks.isolate_app(CHAT, AppMeterState::Ready, voice);
            let trigger = peaks.trigger(CHAT, 1.0, &HashMap::new());
            assert_eq!(trigger, voice);
            for _ in 0..30 {
                duck.step(Duration::from_millis(50), trigger, [CHAT, MUSIC]);
            }
            assert_eq!(duck.is_app_ducked(MUSIC), expected);
            assert_eq!(duck.ducked_volume(MUSIC, 0.9).is_some(), expected);
        }
        assert_eq!(
            SessionPeaks::default().trigger(CHAT, 1.0, &HashMap::new()),
            0.0
        );
    }

    #[test]
    fn g435_mix_copy_is_vetoed_per_sample_without_losing_discord_speech() {
        let mut duck = engine(CHAT);
        duck.config.threshold = 0.01;
        for (mix, player, speech) in [
            (0.021899536, 0.26234013, 0.0),
            (0.63, 0.8, 0.0),
            (0.51, 0.7, 0.61),
        ] {
            let mut peaks = SessionPeaks::default();
            let sessions = [(CHAT, mix), (MUSIC, player), (CHAT, speech)];
            for ((app, value), id) in sessions.into_iter().zip(["observer", "player", "voice"]) {
                let signal =
                    sample("G435", value).playback(app, Some(mix), Some(mix), sessions.into_iter());
                peaks.add(&duck, app, id, "G435", signal.unwrap_or_default());
            }
            assert_eq!(peaks.sessions["observer"], 0.0);
            assert_eq!(peaks.apps[MUSIC], player);
            assert_eq!(peaks.apps[CHAT], speech);
            peaks.isolate_app(CHAT, AppMeterState::Ready, speech);
            let trigger = peaks.trigger(CHAT, 0.0, &HashMap::new());
            duck.step(Duration::from_millis(50), trigger, [CHAT, MUSIC]);
            assert_eq!(duck.is_app_ducked(MUSIC), speech > 0.0);
        }
    }

    #[test]
    fn mirrored_other_app_scalars_cannot_trigger_without_fresh_process_evidence() {
        let mut duck = engine(CHAT);
        duck.config.threshold = 0.18;
        for (state, isolated, expected) in [(AppMeterState::Ready,0.0,false),
            (AppMeterState::Unavailable,0.9,false),(AppMeterState::Ambiguous,0.9,false),
            (AppMeterState::Ready,0.9,true),(AppMeterState::Ready,0.0,false)] {
            for i in 0..201 {
                let mut peaks=SessionPeaks::default();
                // Synthetic varying equal cross-app values, deliberately not
                // equal to the bus. Mirrors the confirmed physical G435 case.
                let mirrored=0.28+(i%13) as f32 * 0.01;
                let sessions=[(CHAT,mirrored),(MUSIC,mirrored)];
                for ((app,raw),id) in sessions.into_iter().zip(["chat","music"]) {
                    let scalar=sample("G435",raw).playback(app,Some(0.6),None,sessions.into_iter()).unwrap();
                    peaks.add(&duck,app,id,"G435",scalar);
                }
                assert_eq!(peaks.trigger(CHAT,1.0,&HashMap::new()),0.0);
                peaks.isolate_app(CHAT,state,isolated);
                let trigger=peaks.trigger(CHAT,1.0,&HashMap::new());
                assert_eq!(trigger,if state==AppMeterState::Ready {isolated} else {0.0});
                assert_eq!(peaks.apps[CHAT],trigger);
                assert_eq!(peaks.sessions["chat"],mirrored);
                assert_eq!(peaks.apps[MUSIC],mirrored);
                duck.step(Duration::from_millis(20),trigger,[CHAT,MUSIC]);
            }
            assert_eq!(duck.is_app_ducked(MUSIC),expected);
        }
    }

    #[test]
    fn mix_veto_needs_exact_evidence_from_a_different_app() {
        let value = 0.25_f32;
        let read = |before, after, other, level| {
            sample("G435", value).playback(CHAT, before, after, [(other, level)].into_iter())
        };
        assert_eq!(
            read(Some(0.3), Some(value), MUSIC, 0.7),
            Err("endpoint_copy")
        );
        assert_eq!(
            read(Some(value), Some(0.3), MUSIC, 0.7),
            Err("endpoint_copy")
        );
        assert_eq!(read(Some(value), None, MUSIC, 0.0), Ok(value));
        assert_eq!(read(Some(value), None, CHAT, 0.7), Ok(value));
        assert_eq!(read(None, None, MUSIC, 0.7), Ok(value));
        assert_eq!(
            read(Some(f32::from_bits(value.to_bits() + 1)), None, MUSIC, 0.7),
            Ok(value)
        );
        assert_eq!(
            sample("G435", 1.0).playback(CHAT, Some(1.0), None, [(MUSIC, 0.7)].into_iter()),
            Ok(1.0)
        );
    }

    #[test]
    fn sonar_microphone_is_not_discord_playback() {
        let duck = engine(CHAT);
        let mut peaks = SessionPeaks::default();
        for (device, raw) in [
            ("SteelSeries Sonar - Chat", 0.0),
            (MIC_BUS, 0.585),
            ("SteelSeries Sonar - Gaming", 0.0014),
        ] {
            peaks.add(&duck, CHAT, device, device, sample(device, raw).peak());
        }
        assert_eq!(peaks.sessions[MIC_BUS], 0.0);
        assert_eq!(peaks.apps[CHAT], 0.0014);
        assert_eq!(peaks.trigger(CHAT, 0.258, &HashMap::new()), 0.0);
        peaks.isolate_app(CHAT, AppMeterState::Ready, 0.0014);
        assert_eq!(peaks.trigger(CHAT, 0.258, &HashMap::new()), 0.0014);
        assert_eq!(sample("Headphones (USB Microphone)", 0.7).peak(), 0.7);
        assert_eq!(sample("SteelSeries Sonar - Chat", 0.8).peak(), 0.8);
    }

    #[test]
    fn reject_inactive_missing_ambiguous_and_muted_meters() {
        for state in [
            None,
            Some(SessionPlayState::Inactive),
            Some(SessionPlayState::Expired),
        ] {
            assert_eq!(
                Sample {
                    state,
                    ..sample("G435", 0.9)
                }
                .peak(),
                0.0
            );
        }
        for raw in [None, Some(f32::NAN), Some(f32::INFINITY)] {
            assert_eq!(
                Sample {
                    raw,
                    ..sample("G435", 0.9)
                }
                .peak(),
                0.0
            );
        }
        assert_eq!(
            Sample {
                owner_ok: false,
                ..sample("G435", 0.9)
            }
            .peak(),
            0.0
        );
        assert_eq!(
            Sample {
                muted: true,
                ..sample("G435", 0.9)
            }
            .peak(),
            0.0
        );
    }

    #[test]
    fn output_trigger_excludes_targets_in_both_modes_and_respects_routing() {
        let source = "output::G435";
        for mode in ["targets", "all_except"] {
            let mut duck = engine(source);
            duck.config.duck_mode = mode.into();
            duck.config.whitelist_app_keys = vec![CHAT.into()];
            let mut peaks = SessionPeaks::default();
            peaks.add(&duck, MUSIC, "music", "G435", 0.9);
            peaks.add(&duck, CHAT, "elsewhere", "Pulsar", 1.0);
            assert_eq!(peaks.trigger(source, 0.8, &HashMap::new()), 0.0);
            peaks.add(&duck, CHAT, "here", "G435", 0.6);
            assert_eq!(peaks.trigger(source, 0.8, &HashMap::new()), 0.6);
            assert_eq!(peaks.apps[MUSIC], 0.9);
            assert_eq!(peaks.trigger("__mic__", 0.8, &HashMap::new()), 0.8);
            let inputs = HashMap::from([("input::mic".into(), 0.4)]);
            assert_eq!(peaks.trigger("input::mic", 0.8, &inputs), 0.4);
        }
    }

    #[test]
    fn all_except_empty_whitelist_output_has_no_eligible_source() {
        let source = "output::G435";
        let mut duck = engine(source);
        duck.config.duck_mode = "all_except".into();
        let mut peaks = SessionPeaks::default();
        for app in [CHAT, MUSIC, "__system_sounds__"] {
            peaks.add(&duck, app, app, "G435", 1.0);
        }
        assert_eq!(peaks.trigger(source, 0.0, &HashMap::new()), 0.0);
        duck.config.whitelist_app_keys = vec![CHAT.into()];
        let mut peaks = SessionPeaks::default();
        peaks.add(&duck, CHAT, "chat", "G435", 0.5);
        peaks.add(&duck, MUSIC, "music", "G435", 1.0);
        peaks.add(&duck, "__system_sounds__", "sys", "G435", 1.0);
        assert_eq!(peaks.trigger(source, 0.0, &HashMap::new()), 0.5);
    }

    #[test]
    #[ignore = "live Windows diagnostic; reads existing render sessions without changing volumes"]
    fn inspect_live_discord_meters() {
        use super::super::{
            CoCreateInstance, ComMtaGuard, MMDeviceEnumerator, WasapiRuntime, CLSCTX_ALL,
        };
        let _com = ComMtaGuard::init().unwrap();
        let _log = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::DEBUG)
                .with_target(false)
                .finish(),
        );
        let enumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.unwrap();
        let mut rt = WasapiRuntime::new(
            enumerator,
            Default::default(),
            vec![],
            DuckingConfig { isolated_app_meter:false, ..engine(CHAT).config },
            None,
            false,
            vec![],
            vec![],
            vec![],
            HashMap::new(),
            Default::default(),
            false,
            None,
            vec![],
            None,
            std::sync::Arc::new(parking_lot::Mutex::new(super::super::AppMeterContext::new(&DuckingConfig { isolated_app_meter:false, ..engine(CHAT).config }))),
            #[cfg(feature="recovery-v2-native")]
            std::sync::Arc::new(parking_lot::Mutex::new(crate::recovery_runtime::unavailable_review())),
            #[cfg(feature="recovery-v2-native")]
            false,
        );
        let mut raw_max = 0.0_f32;
        let mut trigger_max = 0.0_f32;
        let mut music_max = 0.0_f32;
        let mut music_frames = 0;
        let mut discord_frames = 0;
        let live = std::env::var_os("FLOWMIX_LIVE_VIEW").is_some_and(|v| v == "1");
        let frames = if live { 45000 } else { 150 };
        for i in 0..frames {
            if i % 18 == 17 {
                rt.refresh_devices_and_sessions();
            }
            if live && i % 3 == 0 { rt.next_meter_log = Some(std::time::Instant::now()); }
            let frame = rt.read_meter_frame();
            if live && i % 3 == 0 {
                let g435 = rt.outputs.iter().find(|d| d.name.to_ascii_lowercase().contains("g435"))
                    .and_then(|d| frame.output_peaks.get(&format!("output::{}", d.id)));
                println!("VIEW {}", serde_json::json!([g435, frame.app_peaks.get(MUSIC), frame.trigger_peak]));
            }
            let mut expected = 0.0_f32;
            for s in rt.sessions.iter().filter(|s| s.app_key == CHAT) {
                if s.meter.mic_feed {
                    let raw = s.meter.read(s.pid, false, s.muted).raw.unwrap_or_default();
                    raw_max = raw_max.max(raw);
                    assert_eq!(frame.sessions[&s.session_id], 0.0);
                } else {
                    expected = expected.max(frame.sessions[&s.session_id]);
                }
            }
            assert_eq!(
                frame.groups.get(CHAT).copied().unwrap_or_default(),
                expected
            );
            assert_eq!(frame.trigger_peak, expected);
            trigger_max = trigger_max.max(frame.trigger_peak);
            music_max = music_max.max(frame.app_peaks.get(MUSIC).copied().unwrap_or_default());
            music_frames += usize::from(frame.app_peaks.get(MUSIC).is_some_and(|v| *v > 0.0));
            discord_frames += usize::from(frame.trigger_peak > 0.0);
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("Nonzero frames / {frames}: Music {music_frames}, Discord {discord_frames}");
        println!("Discord sessions: {}, Sonar mic raw max: {raw_max}, trigger max: {trigger_max}, music max: {music_max}",
            rt.sessions.iter().filter(|s| s.app_key == CHAT).count());
    }
}
