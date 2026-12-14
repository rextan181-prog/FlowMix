use crate::models::DuckingConfig;
use std::collections::HashSet;
use std::time::Duration;

/// Auto-ducking state machine with smooth attack/release ramps and release-hold hysteresis.
///
/// The engine never writes session volumes itself: it only computes *what* a session's volume
/// should be given the user's own level (`ducked_volume`). The audio runtime owns the single write
/// path (user volume × ducking × peak guard), which keeps every attenuation reversible.
pub struct DuckingEngine {
    pub config: DuckingConfig,
    pub is_ducking: bool,
    pub manual_hold: bool,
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
            duck_progress: 0.0,
            silence_elapsed: Duration::ZERO,
            ducked_apps: HashSet::new(),
        }
    }

    pub fn set_manual_hold(&mut self, hold: bool) {
        self.manual_hold = hold;
    }

    pub fn update_config(&mut self, config: DuckingConfig) {
        self.config = config;
    }

    fn is_all_except(&self) -> bool {
        self.config.duck_mode == "all_except"
    }

    /// Whether `app_key` is a ducking target under the current config. The trigger source and
    /// system sounds are never ducked, so ducking can never silence the voice that triggers it.
    pub fn is_targeted(&self, app_key: &str) -> bool {
        if app_key == self.config.trigger_app_key || app_key == "__system_sounds__" {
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
        let has_targets = self.is_all_except() || !self.config.target_app_keys.is_empty();
        if (!self.config.enabled && !self.manual_hold) || !has_targets {
            return self.reset();
        }

        let prev_ducking = self.is_ducking;
        let threshold = self.config.threshold.clamp(0.005, 1.0);
        let fade_secs = (self.config.fade_ms.max(16) as f32) / 1000.0;
        let step = (dt.as_secs_f32() / fade_secs).clamp(0.0, 1.0);

        if self.manual_hold || (self.config.enabled && trigger_peak >= threshold) {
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
            self.ducked_apps = present_app_keys
                .into_iter()
                .filter(|k| self.is_targeted(k))
                .map(str::to_string)
                .collect();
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
    fn trigger_app_listed_as_target_is_never_ducked() {
        let cfg = DuckingConfig {
            enabled: true,
            trigger_app_key: "discord.exe".to_string(),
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
