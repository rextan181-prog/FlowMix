use crate::models::PeakGuardConfig;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Real-time soft peak limiter ("Anti-Scream / Peak Guard") operating per app_key.
///
/// The engine only computes a gain factor per app (`gain`). It never writes session volumes:
/// the audio runtime multiplies the user's own level by this gain, so manual fader moves and
/// other apps' levels can never be overwritten by the limiter.
pub struct PeakGuardEngine {
    pub config: PeakGuardConfig,
    app_gain: HashMap<String, f32>,
    hold_remaining: HashMap<String, Duration>,
    active_clamping_apps: HashSet<String>,
}

impl PeakGuardEngine {
    pub fn new(config: PeakGuardConfig) -> Self {
        Self {
            config,
            app_gain: HashMap::new(),
            hold_remaining: HashMap::new(),
            active_clamping_apps: HashSet::new(),
        }
    }

    pub fn update_config(&mut self, config: PeakGuardConfig) {
        self.config = config;
    }

    pub fn is_app_guarded(&self, app_key: &str) -> bool {
        self.config.enabled && self.config.app_keys.iter().any(|k| k == app_key)
    }

    pub fn any_clamping(&self) -> bool {
        self.config.enabled && !self.active_clamping_apps.is_empty()
    }

    pub fn is_app_clamping(&self, app_key: &str) -> bool {
        self.config.enabled && self.active_clamping_apps.contains(app_key)
    }

    /// Current limiter gain for `app_key` (`1.0` = untouched).
    pub fn gain(&self, app_key: &str) -> f32 {
        if !self.config.enabled {
            return 1.0;
        }
        self.app_gain.get(app_key).copied().unwrap_or(1.0)
    }

    /// Releases all limiting immediately. Returns `true` if any `GUARDED` badge changed.
    pub fn reset(&mut self) -> bool {
        let was_active = !self.active_clamping_apps.is_empty();
        self.app_gain.clear();
        self.hold_remaining.clear();
        self.active_clamping_apps.clear();
        was_active
    }

    /// Steps the limiter envelope by `dt` using the latest per-app peaks.
    /// Returns `true` if `GUARDED` badges changed.
    pub fn step(&mut self, dt: Duration, app_peaks: &HashMap<String, f32>) -> bool {
        if !self.config.enabled || self.config.app_keys.is_empty() {
            return self.reset();
        }

        let target_set: HashSet<&str> = self.config.app_keys.iter().map(String::as_str).collect();
        // Drop envelopes of apps that were removed from the guarded list.
        self.app_gain.retain(|k, _| target_set.contains(k.as_str()));
        self.hold_remaining.retain(|k, _| target_set.contains(k.as_str()));

        let ceiling = self.config.ceiling.clamp(0.40, 0.96);
        let prev_active = std::mem::take(&mut self.active_clamping_apps);

        let dt_sec = dt.as_secs_f32().clamp(0.001, 0.25);
        let attack_coeff = 1.0 - (-dt_sec / 0.025).exp();
        let release_coeff = 1.0 - (-dt_sec / 0.70).exp();

        for key in &target_set {
            let peak = app_peaks.get(*key).copied().unwrap_or(0.0);
            let cur_gain = self.app_gain.get(*key).copied().unwrap_or(1.0);

            let desired_gain = if peak > ceiling && peak > 0.01 {
                (ceiling / peak).clamp(0.25, 1.0)
            } else {
                1.0
            };

            let next_gain = if desired_gain < cur_gain {
                self.hold_remaining
                    .insert((*key).to_string(), Duration::from_millis(550));
                cur_gain + (desired_gain - cur_gain) * attack_coeff
            } else {
                let holding = match self.hold_remaining.get_mut(*key) {
                    Some(rem) if *rem > Duration::ZERO => {
                        *rem = rem.saturating_sub(dt);
                        true
                    }
                    _ => false,
                };
                if holding {
                    cur_gain
                } else {
                    let g = cur_gain + (1.0 - cur_gain) * release_coeff;
                    if g > 0.985 {
                        1.0
                    } else {
                        g
                    }
                }
            };

            if next_gain < 0.985 {
                self.app_gain.insert((*key).to_string(), next_gain);
                self.active_clamping_apps.insert((*key).to_string());
            } else {
                self.app_gain.remove(*key);
                self.hold_remaining.remove(*key);
            }
        }

        prev_active != self.active_clamping_apps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard(ceiling: f32, apps: &[&str]) -> PeakGuardEngine {
        PeakGuardEngine::new(PeakGuardConfig {
            enabled: true,
            ceiling,
            app_keys: apps.iter().map(|s| s.to_string()).collect(),
        })
    }

    #[test]
    fn peak_guard_attenuates_spike_and_recovers_cleanly() {
        let mut g = guard(0.70, &["discord.exe"]);
        let mut peaks = HashMap::new();
        peaks.insert("discord.exe".to_string(), 0.98);

        for _ in 0..8 {
            g.step(Duration::from_millis(20), &peaks);
        }
        assert!(g.is_app_clamping("discord.exe"));
        let gain = g.gain("discord.exe");
        assert!((0.25..0.84).contains(&gain), "gain {gain}");

        peaks.insert("discord.exe".to_string(), 0.25);
        for _ in 0..140 {
            g.step(Duration::from_millis(20), &peaks);
        }
        assert!(!g.is_app_clamping("discord.exe"));
        assert!((g.gain("discord.exe") - 1.0).abs() < 1e-6);
    }

    #[test]
    fn limiting_one_app_leaves_other_apps_at_unity_gain() {
        let mut g = guard(0.65, &["game.exe", "opera.exe"]);
        let mut peaks = HashMap::new();
        peaks.insert("game.exe".to_string(), 0.95);
        peaks.insert("opera.exe".to_string(), 0.30);
        for _ in 0..6 {
            g.step(Duration::from_millis(20), &peaks);
        }
        assert!(g.gain("game.exe") < 0.9);
        assert!((g.gain("opera.exe") - 1.0).abs() < 1e-6);
        assert!((g.gain("spotify.exe") - 1.0).abs() < 1e-6);
        assert!(!g.is_app_clamping("opera.exe"));
    }

    #[test]
    fn disabling_or_reset_releases_all_gain() {
        let mut g = guard(0.65, &["opera.exe"]);
        let mut peaks = HashMap::new();
        peaks.insert("opera.exe".to_string(), 0.95);
        for _ in 0..6 {
            g.step(Duration::from_millis(20), &peaks);
        }
        assert!(g.gain("opera.exe") < 0.9);
        g.config.enabled = false;
        assert!((g.gain("opera.exe") - 1.0).abs() < 1e-6);
        assert!(g.step(Duration::from_millis(20), &peaks));
        assert!(!g.is_app_clamping("opera.exe"));
    }
}
