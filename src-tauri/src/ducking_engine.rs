use crate::models::DuckingConfig;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// UI gestures renew a short lease; global keyboard holds have their own watchdog.
const UI_HOLD_LEASE: Duration = Duration::from_millis(1800);
#[derive(Clone, Copy, Debug)]
pub enum UiDuckHoldSource { Main, Hud }

/// Auto-ducking state machine with smooth attack/release ramps and release-hold hysteresis.
///
/// The engine never writes session volumes itself: it only computes *what* a session's volume
/// should be given the user's own level (`ducked_volume`). The audio runtime owns the single write
/// path (user volume × ducking × peak guard), which keeps every attenuation reversible.
pub struct DuckingEngine {
    pub config: DuckingConfig,
    pub is_ducking: bool,
    pub manual_hold: bool,
    hotkey_hold: bool,
    main_hold_until: Option<Instant>,
    hud_hold_until: Option<Instant>,
    duck_progress: f32,
    silence_elapsed: Duration,
    ducked_apps: HashSet<String>,
}

impl DuckingEngine {
    pub fn new(config: DuckingConfig) -> Self {
        Self {
            config,
            is_ducking: false,
            manual_hold: false,
            hotkey_hold: false,
            main_hold_until: None,
            hud_hold_until: None,
            duck_progress: 0.0,
            silence_elapsed: Duration::ZERO,
            ducked_apps: HashSet::new(),
        }
    }

    pub fn set_manual_hold(&mut self, hold: bool) {
        self.hotkey_hold = hold;
        self.refresh_manual_hold(Instant::now());
    }

    pub fn set_ui_manual_hold(&mut self, source: UiDuckHoldSource, hold: bool, issued_at: Instant) {
        let slot = match source { UiDuckHoldSource::Main=>&mut self.main_hold_until, UiDuckHoldSource::Hud=>&mut self.hud_hold_until };
        // If a stalled engine receives an old renewal, its deadline is already
        // in the past; the late packet cannot create a fresh hold.
        *slot = hold.then(|| issued_at + UI_HOLD_LEASE);
        self.refresh_manual_hold(Instant::now());
    }

    fn refresh_manual_hold(&mut self, now: Instant) {
        for slot in [&mut self.main_hold_until, &mut self.hud_hold_until] {
            if slot.is_some_and(|until| now >= until) { *slot=None; }
        }
        self.manual_hold = self.hotkey_hold || self.main_hold_until.is_some() || self.hud_hold_until.is_some();
    }

    pub fn update_config(&mut self, config: DuckingConfig) {
        let selection_changed = self.config.trigger_app_key != config.trigger_app_key
            || self.config.isolated_app_meter != config.isolated_app_meter
            || self.config.duck_mode != config.duck_mode
            || self.config.target_app_keys != config.target_app_keys
            || self.config.whitelist_app_keys != config.whitelist_app_keys;
        self.config = config;
        // Never carry a stale automatic hold/gain onto a new target/source set.
        if selection_changed || (!self.config.enabled && !self.manual_hold) { self.reset(); }
    }

    fn eligible_app(app_key: &str) -> bool {
        !app_key.trim().is_empty() && app_key != "__system_sounds__" && app_key != "__mic__"
            && !app_key.starts_with("input::") && !app_key.starts_with("output::")
    }

    fn automatic_source_configured(&self) -> bool {
        let source = &self.config.trigger_app_key;
        if let Some(device) = source.strip_prefix("output::") {
            return !device.is_empty() && (!self.is_all_except()
                || self.config.whitelist_app_keys.iter().any(|k| Self::eligible_app(k)));
        }
        if let Some(device) = source.strip_prefix("input::") { return !device.is_empty(); }
        source == "__mic__" || (self.config.isolated_app_meter && Self::eligible_app(source))
    }

    /// Output triggers use ONLY actual non-target sessions. In all-except mode the
    /// whitelist is therefore the explicit source list, never the attenuated audio mix.
    pub fn output_trigger_eligible(&self, app_key: &str) -> bool {
        Self::eligible_app(app_key) && !self.is_targeted(app_key)
    }

    fn is_all_except(&self) -> bool {
        self.config.duck_mode == "all_except"
    }

    /// Whether `app_key` is a ducking target under the current config. The trigger source and
    /// system sounds are never ducked, so ducking can never silence the voice that triggers it.
    pub fn is_targeted(&self, app_key: &str) -> bool {
        if !Self::eligible_app(app_key) || app_key == self.config.trigger_app_key {
            return false;
        }
        if self.is_all_except() {
            !self.config.whitelist_app_keys.iter().any(|k| k == app_key)
        } else {
            self.config.target_app_keys.iter().any(|k| k == app_key)
        }
    }

    pub fn is_app_ducked(&self, app_key: &str) -> bool {
        self.is_ducking && self.ducked_apps.contains(app_key)
    }

    /// Volume to apply for a session whose user-chosen level is `base`, or `None` when the app is
    /// not currently attenuated by ducking.
    pub fn ducked_volume(&self, app_key: &str, base: f32) -> Option<f32> {
        if self.duck_progress <= 0.001 || !self.is_targeted(app_key) {
            return None;
        }
        let base = base.clamp(0.0, 1.0);
        let target = base.min(self.config.duck_level.clamp(0.0, 1.0));
        Some(base + (target - base) * self.duck_progress)
    }

    /// Releases ducking immediately. Returns `true` if the ducked badge state changed.
    pub fn reset(&mut self) -> bool {
        let was = self.is_ducking;
        self.duck_progress = 0.0;
        self.silence_elapsed = Duration::ZERO;
        self.ducked_apps.clear();
        self.is_ducking = false;
        was
    }

    /// Advances the controller by `dt`. `present_app_keys` are apps that currently have audio
    /// sessions. Returns `true` if the ducked badge state changed.
    pub fn step<'a>(
        &mut self,
        dt: Duration,
        trigger_peak: f32,
        present_app_keys: impl IntoIterator<Item = &'a str>,
    ) -> bool {
        self.refresh_manual_hold(Instant::now());
        let has_targets = self.is_all_except() || self.config.target_app_keys.iter().any(|k| self.is_targeted(k));
        if (!self.config.enabled && !self.manual_hold) || !has_targets {
            return self.reset();
        }

        let threshold = self.config.threshold.clamp(0.005, 1.0);
        let automatic = self.config.enabled && self.automatic_source_configured() && trigger_peak >= threshold;
        if !self.manual_hold && !automatic && self.duck_progress <= 0.001 {
            return self.reset();
        }
        let targets: HashSet<_> = present_app_keys.into_iter().filter(|k| self.is_targeted(k)).map(str::to_string).collect();
        if targets.is_empty() { return self.reset(); }
        let prev_ducking = self.is_ducking;
        let fade_secs = (self.config.fade_ms.max(16) as f32) / 1000.0;
        let step = (dt.as_secs_f32() / fade_secs).clamp(0.0, 1.0);

        if self.manual_hold || automatic {
            self.silence_elapsed = Duration::ZERO;
            self.duck_progress = (self.duck_progress + step).min(1.0);
        } else if self.duck_progress > 0.0 {
            self.silence_elapsed = self.silence_elapsed.saturating_add(dt);
            let hold = Duration::from_millis(self.config.release_hold_ms);
            if self.silence_elapsed >= hold {
                self.duck_progress = (self.duck_progress - step).max(0.0);
            }
        }

        if self.duck_progress > 0.001 {
            self.ducked_apps = targets;
            self.is_ducking = !self.ducked_apps.is_empty();
        } else {
            self.duck_progress = 0.0;
            self.ducked_apps.clear();
            self.is_ducking = false;
        }

        prev_ducking != self.is_ducking
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(engine: &mut DuckingEngine, ticks: usize, peak: f32, apps: &[&str]) {
        for _ in 0..ticks {
            engine.step(Duration::from_millis(20), peak, apps.iter().copied());
        }
    }

    #[test]
    fn momentary_ui_holds_are_independent_and_expire_without_release() {
        let mut engine=DuckingEngine::new(DuckingConfig::default());
        let start=Instant::now();
        engine.set_manual_hold(true);
        engine.set_ui_manual_hold(UiDuckHoldSource::Main,true,start);
        engine.set_ui_manual_hold(UiDuckHoldSource::Hud,true,start);
        engine.set_ui_manual_hold(UiDuckHoldSource::Main,false,start);
        assert!(engine.manual_hold);
        engine.set_manual_hold(false);
        assert!(engine.manual_hold,"releasing hotkey must not release HUD lease");
        engine.refresh_manual_hold(start+UI_HOLD_LEASE);
        assert!(!engine.manual_hold,"lost HUD release auto-expires");
        engine.set_ui_manual_hold(UiDuckHoldSource::Main,true,start);
        engine.refresh_manual_hold(start+UI_HOLD_LEASE-Duration::from_millis(1));
        assert!(engine.manual_hold);
        // Renewing once extends the deadline, then release still works.
        engine.set_ui_manual_hold(UiDuckHoldSource::Main,true,start+Duration::from_millis(500));
        engine.refresh_manual_hold(start+UI_HOLD_LEASE);
        assert!(engine.manual_hold);
        engine.set_ui_manual_hold(UiDuckHoldSource::Main,false,start);
        assert!(!engine.manual_hold);
        engine.set_ui_manual_hold(UiDuckHoldSource::Hud,true,Instant::now()-UI_HOLD_LEASE);
        assert!(!engine.manual_hold,"a delayed renewal cannot restart ducking");
    }

    #[test]
    fn ducking_attack_hold_and_release_cycle() {
        let cfg = DuckingConfig {
            enabled: true,
            trigger_app_key: "__mic__".to_string(),
            target_app_keys: vec!["chrome.exe".to_string()],
            threshold: 0.05,
            duck_level: 0.20,
            release_hold_ms: 500,
            fade_ms: 100,
            ..DuckingConfig::default()
        };
        let mut engine = DuckingEngine::new(cfg);
        let apps = ["chrome.exe"];

        // Voice above threshold for 120ms -> fully ducked to 0.20
        run(&mut engine, 6, 0.15, &apps);
        assert!(engine.is_ducking);
        assert!(engine.is_app_ducked("chrome.exe"));
        assert!((engine.ducked_volume("chrome.exe", 0.80).unwrap() - 0.20).abs() < 0.01);

        // Silence for 300ms (< 500ms hold) -> must remain ducked
        run(&mut engine, 15, 0.01, &apps);
        assert!(engine.is_ducking);
        assert!((engine.ducked_volume("chrome.exe", 0.80).unwrap() - 0.20).abs() < 0.01);

        // Silence past hold + fade -> fully released
        run(&mut engine, 20, 0.01, &apps);
        assert!(!engine.is_ducking);
        assert!(engine.ducked_volume("chrome.exe", 0.80).is_none());
    }

    #[test]
    fn quiet_apps_below_duck_level_are_never_raised() {
        let cfg = DuckingConfig {
            enabled: true,
            target_app_keys: vec!["spotify.exe".to_string()],
            duck_level: 0.30,
            fade_ms: 50,
            ..DuckingConfig::default()
        };
        let mut engine = DuckingEngine::new(cfg);
        run(&mut engine, 5, 0.5, &["spotify.exe"]);
        assert!((engine.ducked_volume("spotify.exe", 0.10).unwrap() - 0.10).abs() < 1e-6);
    }

    #[test]
    fn disabling_ducking_releases_immediately() {
        let cfg = DuckingConfig {
            enabled: true,
            target_app_keys: vec!["spotify.exe".to_string()],
            duck_level: 0.15,
            release_hold_ms: 1500,
            fade_ms: 100,
            ..DuckingConfig::default()
        };
        let mut engine = DuckingEngine::new(cfg);
        run(&mut engine, 6, 0.30, &["spotify.exe"]);
        assert!(engine.ducked_volume("spotify.exe", 0.9).is_some());

        engine.config.enabled = false;
        let changed = engine.step(Duration::from_millis(20), 0.30, ["spotify.exe"]);
        assert!(changed);
        assert!(!engine.is_ducking);
        assert!(engine.ducked_volume("spotify.exe", 0.9).is_none());
    }

    #[test]
    fn manual_hold_ducks_even_when_auto_trigger_disabled_and_releases() {
        let cfg = DuckingConfig {
            enabled: false,
            target_app_keys: vec!["spotify.exe".to_string()],
            threshold: 0.15,
            duck_level: 0.20,
            release_hold_ms: 0,
            fade_ms: 50,
            ..DuckingConfig::default()
        };
        let mut engine = DuckingEngine::new(cfg);
        engine.set_manual_hold(true);
        run(&mut engine, 4, 0.0, &["spotify.exe"]);
        assert!(engine.is_ducking);
        assert!((engine.ducked_volume("spotify.exe", 0.85).unwrap() - 0.20).abs() < 0.01);

        engine.set_manual_hold(false);
        run(&mut engine, 4, 0.0, &["spotify.exe"]);
        assert!(!engine.is_ducking);
        assert!(engine.ducked_volume("spotify.exe", 0.85).is_none());
    }

    #[test]
    fn all_except_mode_preserves_trigger_system_and_whitelist() {
        let cfg = DuckingConfig {
            enabled: true,
            trigger_app_key: "discord.exe".to_string(),
            isolated_app_meter: true,
            target_app_keys: Vec::new(),
            duck_mode: "all_except".to_string(),
            whitelist_app_keys: vec!["cs2.exe".to_string()],
            threshold: 0.05,
            duck_level: 0.20,
            release_hold_ms: 500,
            fade_ms: 80,
        };
        let mut engine = DuckingEngine::new(cfg);
        let apps = ["discord.exe", "cs2.exe", "__system_sounds__", "chrome.exe"];
        run(&mut engine, 5, 0.25, &apps);
        assert!(engine.is_ducking);
        assert!(engine.ducked_volume("discord.exe", 1.0).is_none());
        assert!(engine.ducked_volume("cs2.exe", 0.85).is_none());
        assert!(engine.ducked_volume("__system_sounds__", 1.0).is_none());
        assert!((engine.ducked_volume("chrome.exe", 0.90).unwrap() - 0.20).abs() < 0.01);
    }

    #[test]
    fn all_except_output_requires_exempt_source_but_manual_hold_can_duck() {
        let mut engine = DuckingEngine::new(DuckingConfig {
            enabled: true, trigger_app_key: "output::G435".into(), duck_mode: "all_except".into(),
            fade_ms: 20, ..Default::default()
        });
        let apps = ["chat.exe", "music.exe", "__system_sounds__"];
        assert!(!engine.output_trigger_eligible("music.exe"));
        assert!(!engine.output_trigger_eligible("__system_sounds__"));
        run(&mut engine, 5, 1.0, &apps);
        assert!(!engine.is_ducking);
        engine.set_manual_hold(true);
        run(&mut engine, 5, 0.0, &apps);
        assert!(engine.ducked_volume("music.exe", 0.9).is_some());
        engine.set_manual_hold(false);
        let mut cfg = engine.config.clone();
        cfg.whitelist_app_keys = vec!["chat.exe".into()];
        engine.update_config(cfg.clone());
        assert!(engine.output_trigger_eligible("chat.exe"));
        assert!(!engine.output_trigger_eligible("music.exe"));
        run(&mut engine, 5, 0.9, &apps);
        assert!(engine.is_ducking);
        assert!(engine.ducked_volume("chat.exe", 1.0).is_none());
        assert!(engine.ducked_volume("music.exe", 0.9).is_some());
        cfg.whitelist_app_keys.clear();
        engine.update_config(cfg);
        assert!(engine.ducked_volume("music.exe", 0.9).is_none());
        run(&mut engine, 5, 0.9, &apps);
        assert!(!engine.is_ducking);
    }

    #[test]
    fn clearing_selected_targets_releases_gain_even_during_manual_hold() {
        let mut engine = DuckingEngine::new(DuckingConfig {
            enabled: true, target_app_keys: vec!["music.exe".into()], fade_ms: 20, ..Default::default()
        });
        engine.set_manual_hold(true);
        run(&mut engine, 5, 1.0, &["music.exe"]);
        assert!(engine.is_ducking);
        let mut cfg = engine.config.clone();
        cfg.target_app_keys.clear();
        engine.update_config(cfg);
        assert!(engine.ducked_volume("music.exe", 1.0).is_none());
        run(&mut engine, 5, 1.0, &["music.exe"]);
        assert!(!engine.is_ducking);
    }

    #[test]
    fn app_trigger_requires_consent_but_manual_hold_works() {
        let mut engine = DuckingEngine::new(DuckingConfig {
            enabled: true, trigger_app_key: "voice.exe".into(), target_app_keys: vec!["music.exe".into()], fade_ms: 20,
            ..Default::default()
        });
        run(&mut engine, 5, 1.0, &["music.exe"]);
        assert!(!engine.is_ducking);
        engine.set_manual_hold(true);
        run(&mut engine, 5, 0.0, &["music.exe"]);
        assert!(engine.is_ducking);
        engine.set_manual_hold(false);
        let mut cfg = engine.config.clone();
        cfg.isolated_app_meter = true;
        engine.update_config(cfg.clone());
        assert!(!engine.is_ducking);
        run(&mut engine, 5, 1.0, &["music.exe"]);
        assert!(engine.is_ducking);
        cfg.isolated_app_meter = false;
        engine.update_config(cfg);
        assert!(!engine.is_ducking);
        run(&mut engine, 5, 1.0, &["music.exe"]);
        assert!(!engine.is_ducking);
    }

    #[test]
    fn trigger_app_listed_as_target_is_never_ducked() {
        let cfg = DuckingConfig {
            enabled: true,
            trigger_app_key: "discord.exe".to_string(),
            isolated_app_meter: true,
            target_app_keys: vec!["discord.exe".to_string(), "spotify.exe".to_string()],
            fade_ms: 50,
            ..DuckingConfig::default()
        };
        let mut engine = DuckingEngine::new(cfg);
        run(&mut engine, 5, 0.5, &["discord.exe", "spotify.exe"]);
        assert!(engine.ducked_volume("discord.exe", 1.0).is_none());
        assert!(engine.ducked_volume("spotify.exe", 1.0).is_some());
    }
}
