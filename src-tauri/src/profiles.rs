use crate::icon_extractor::canonicalize_saved_key;
use crate::models::{
    AppConfig, AudioMirrorConfig, AudioProfile, AudioSnapshot, AutoSceneConfig, DuckingConfig,
    EqBandConfig, HiddenAppConfig, HoldDuckShortcut, HotkeyAction, HotkeyBinding, HudConfig,
    MidiAction, MidiConfig, PeakGuardConfig, PinnedAppConfig, ProfileAppSetting,
    RemoteServerConfig, ScheduleConfig, SidetoneConfig, ToggleDevicesConfig,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Atomic JSON persistence store for FlowMix profiles, pinned apps, ducking, and hotkeys.
pub struct ProfileStore {
    pub path: PathBuf,
    pub config: AppConfig,
    /// One-shot, user-facing message about config recovery (shown as a banner by the UI).
    pub notice: Option<String>,
    /// Set when `config.json` exists but could not be read: saving is disabled for this session
    /// so the user's file is never overwritten with defaults.
    persist_disabled: bool,
}

/// Parses a raw `config.json`, applying normalization and legacy-key migration.
/// Returns the config and the number of malformed list entries that were skipped.
pub fn parse_config(raw: &str) -> Result<(AppConfig, usize), String> {
    crate::models::reset_dropped_config_items();
    let mut parsed =
        serde_json::from_str::<AppConfig>(raw).map_err(|e| format!("Invalid config JSON: {e}"))?;
    let dropped = crate::models::dropped_config_items();
    normalize_config(&mut parsed);
    Ok((parsed, dropped))
}

fn normalize_config(cfg: &mut AppConfig) {
    if cfg.profiles.is_empty() {
        cfg.profiles = default_profiles();
    }
    let active_valid = cfg
        .active_profile_id
        .as_ref()
        .map(|aid| cfg.profiles.iter().any(|p| &p.id == aid))
        .unwrap_or(false);
    if !active_valid {
        cfg.active_profile_id = cfg.profiles.first().map(|p| p.id.clone());
    }
    cfg.config_version = crate::models::CONFIG_VERSION;
    migrate_legacy_keys(cfg);
}

fn unix_ts() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Copies (or, if `move_file`, renames) the user's config aside as `config.corrupt-<ts>.json`
/// so it is never lost. Returns the path of the preserved copy when it succeeded.
fn preserve_config_copy(path: &Path, move_file: bool) -> Option<PathBuf> {
    let target = path.with_file_name(format!("config.corrupt-{}.json", unix_ts()));
    let res = if move_file {
        fs::rename(path, &target)
    } else {
        fs::copy(path, &target).map(|_| ())
    };
    match res {
        Ok(()) => Some(target),
        Err(err) => {
            tracing::error!("config: failed to preserve {}: {err}", path.display());
            None
        }
    }
}

impl ProfileStore {
    pub fn load_or_default(app_data_dir: PathBuf) -> Self {
        let path = app_data_dir.join("config.json");
        let bak_path = path.with_extension("json.bak");

        let try_backup = |reason: &str| -> Option<AppConfig> {
            let raw = fs::read_to_string(&bak_path).ok()?;
            match parse_config(&raw) {
                Ok((cfg, _)) => {
                    tracing::warn!("config: {reason}; restored from {}", bak_path.display());
                    Some(cfg)
                }
                Err(err) => {
                    tracing::error!("config: backup is unusable too: {err}");
                    None
                }
            }
        };

        match fs::read_to_string(&path) {
            Ok(raw) => match parse_config(&raw) {
                Ok((config, dropped)) => {
                    let mut notice = None;
                    if dropped > 0 {
                        let copy = preserve_config_copy(&path, false);
                        tracing::warn!("config: skipped {dropped} malformed entries");
                        notice = Some(format!(
                            "Some settings in config.json were invalid and were skipped ({dropped}). Original file saved as {}",
                            copy.map(|p| p.display().to_string())
                                .unwrap_or_else(|| "(copy failed)".to_string())
                        ));
                    }
                    Self {
                        path,
                        config,
                        notice,
                        persist_disabled: false,
                    }
                }
                Err(err) => {
                    tracing::error!("config: {} is corrupted: {err}", path.display());
                    let copy = preserve_config_copy(&path, true);
                    let copy_label = copy
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "(copy failed)".to_string());
                    let (config, notice) = match try_backup("config.json was corrupted") {
                        Some(cfg) => (
                            cfg,
                            format!(
                                "config.json was damaged and has been restored from the last backup. Damaged file saved as {copy_label}"
                            ),
                        ),
                        None => (
                            AppConfig::default(),
                            format!(
                                "config.json was damaged and no backup was usable, so default settings were loaded. Damaged file saved as {copy_label}"
                            ),
                        ),
                    };
                    let store = Self {
                        path,
                        config,
                        notice: Some(notice),
                        persist_disabled: false,
                    };
                    let _ = store.save();
                    store
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let (config, notice) = match try_backup("config.json was missing") {
                    Some(cfg) => (
                        cfg,
                        Some("config.json was missing and has been restored from the last backup.".to_string()),
                    ),
                    None => {
                        // First run: speak the user's language from the very first screen.
                        let language = detect_windows_language();
                        tracing::info!("config: first run, UI language {language}");
                        (
                            AppConfig {
                                language: language.to_string(),
                                ..AppConfig::default()
                            },
                            None,
                        )
                    }
                };
                let store = Self {
                    path,
                    config,
                    notice,
                    persist_disabled: false,
                };
                let _ = store.save();
                store
            }
            Err(err) => {
                tracing::error!("config: cannot read {}: {err}", path.display());
                Self {
                    notice: Some(format!(
                        "config.json could not be read ({err}). Defaults are used for this session and changes will NOT be saved, so your file is not overwritten. Restart FlowMix to retry."
                    )),
                    path,
                    config: AppConfig::default(),
                    persist_disabled: true,
                }
            }
        }
    }

    /// Returns and clears the pending config recovery notice.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    pub fn save(&self) -> Result<(), String> {
        if self.persist_disabled {
            return Err("Settings are not saved this session because config.json could not be read".to_string());
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(&self.config)
            .map_err(|e| format!("Failed to serialize FlowMix config: {e}"))?;
        let tmp_path = self.path.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut f = fs::File::create(&tmp_path)
                .map_err(|e| format!("Failed to write temp config: {e}"))?;
            f.write_all(json.as_bytes())
                .and_then(|_| f.sync_all())
                .map_err(|e| format!("Failed to write temp config: {e}"))?;
        }
        if self.path.exists() {
            // Keep the previous good config as a rolling backup for crash/power-loss recovery.
            let _ = fs::copy(&self.path, self.path.with_extension("json.bak"));
        }
        fs::rename(&tmp_path, &self.path).map_err(|e| {
            tracing::error!("config: failed to commit {}: {e}", self.path.display());
            format!("Failed to commit config file: {e}")
        })?;
        Ok(())
    }

    pub fn create_profile_from_snapshot(
        &mut self,
        name: String,
        snapshot: &AudioSnapshot,
    ) -> Result<AudioProfile, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("Profile name cannot be empty".to_string());
        }
        let slug: String = trimmed
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let mut id = slug.trim_matches('-').to_string();
        if id.is_empty() {
            id = "custom".to_string();
        }
        let base_id = id.clone();
        let mut suffix = 2usize;
        while self.config.profiles.iter().any(|p| p.id == id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let profile = AudioProfile {
            id: id.clone(),
            name: trimmed.to_string(),
            is_builtin: false,
            output_device_id: snapshot.default_output_id.clone(),
            input_device_id: snapshot.default_input_id.clone(),
            master_volume: snapshot.master_volume,
            master_muted: snapshot.master_muted,
            app_settings: snapshot
                .groups
                .iter()
                .filter(|g| g.is_pinned || g.is_active)
                .map(|g| ProfileAppSetting {
                    app_key: g.app_key.clone(),
                    exe_path: g.exe_path.clone(),
                    app_name: g.app_name.clone(),
                    volume: g.volume,
                    muted: g.is_muted,
                    balance: g.balance,
                })
                .collect(),
            ducking: self.config.ducking.clone(),
            eq_apo_preset: None,
            eq_bands: Vec::new(),
            eq_auto_preamp: true,
        };

        self.config.profiles.push(profile.clone());
        self.config.active_profile_id = Some(id);
        self.save()?;
        Ok(profile)
    }

    pub fn update_profile_from_snapshot(
        &mut self,
        profile_id: &str,
        snapshot: &AudioSnapshot,
    ) -> Result<AudioProfile, String> {
        let idx = self
            .config
            .profiles
            .iter()
            .position(|p| p.id == profile_id)
            .ok_or_else(|| format!("Profile '{profile_id}' not found"))?;

        {
            let profile = &mut self.config.profiles[idx];
            profile.output_device_id = snapshot.default_output_id.clone();
            profile.input_device_id = snapshot.default_input_id.clone();
            profile.master_volume = snapshot.master_volume;
            profile.master_muted = snapshot.master_muted;
            profile.app_settings = snapshot
                .groups
                .iter()
                .filter(|g| g.is_pinned || g.is_active)
                .map(|g| ProfileAppSetting {
                    app_key: g.app_key.clone(),
                    exe_path: g.exe_path.clone(),
                    app_name: g.app_name.clone(),
                    volume: g.volume,
                    muted: g.is_muted,
                    balance: g.balance,
                })
                .collect();
            profile.ducking = self.config.ducking.clone();
        }
        let updated = self.config.profiles[idx].clone();
        self.save()?;
        Ok(updated)
    }

    pub fn delete_profile(&mut self, profile_id: &str) -> Result<(), String> {
        let Some(pos) = self.config.profiles.iter().position(|p| p.id == profile_id) else {
            return Err("Profile not found".to_string());
        };
        if self.config.profiles[pos].is_builtin {
            return Err("Built-in profiles cannot be deleted".to_string());
        }
        self.config.profiles.remove(pos);
        if self.config.active_profile_id.as_deref() == Some(profile_id) {
            self.config.active_profile_id = self.config.profiles.first().map(|p| p.id.clone());
        }
        self.save()
    }

    pub fn set_pinned_apps(&mut self, pinned: Vec<PinnedAppConfig>) -> Result<(), String> {
        self.config.pinned_apps = pinned;
        self.save()
    }

    pub fn set_ducking(&mut self, ducking: DuckingConfig) -> Result<(), String> {
        self.config.ducking = ducking;
        self.save()
    }

    pub fn set_hotkeys(&mut self, hotkeys: Vec<HotkeyBinding>) -> Result<(), String> {
        self.config.hotkeys = hotkeys;
        self.save()
    }

    pub fn set_toggle_devices(&mut self, devices: ToggleDevicesConfig) -> Result<(), String> {
        self.config.toggle_devices = devices;
        self.save()
    }

    pub fn set_auto_scenes(&mut self, auto_scenes: AutoSceneConfig) -> Result<(), String> {
        self.config.auto_scenes = auto_scenes;
        self.save()
    }

    pub fn set_hide_system_apps(&mut self, hide: bool) -> Result<(), String> {
        self.config.hide_system_apps = hide;
        self.save()
    }

    pub fn set_hidden_apps(&mut self, hidden: Vec<HiddenAppConfig>) -> Result<(), String> {
        self.config.hidden_apps = hidden;
        self.save()
    }

    pub fn set_locked_apps(&mut self, locked: Vec<String>) -> Result<(), String> {
        self.config.locked_apps = locked;
        self.save()
    }

    pub fn set_channel_order(&mut self, order: Vec<String>) -> Result<(), String> {
        self.config.channel_order = order;
        self.save()
    }

    pub fn set_preferences(
        &mut self,
        language: String,
        start_minimized: bool,
        device_aliases: HashMap<String, String>,
    ) -> Result<(), String> {
        self.config.language = if language == "ru" {
            "ru".to_string()
        } else {
            "en".to_string()
        };
        self.config.start_minimized = start_minimized;
        self.config.device_aliases = device_aliases
            .into_iter()
            .filter_map(|(k, v)| {
                let trimmed = v.trim().to_string();
                if trimmed.is_empty() {
                    None
                } else {
                    Some((k, trimmed))
                }
            })
            .collect();
        self.save()
    }

    pub fn set_midi_config(&mut self, midi: MidiConfig) -> Result<(), String> {
        self.config.midi = midi;
        self.save()
    }

    pub fn set_dca_groups(&mut self, dca_groups: HashMap<String, String>) -> Result<(), String> {
        self.config.dca_groups = dca_groups;
        self.save()
    }

    pub fn set_peak_guard(&mut self, peak_guard: PeakGuardConfig) -> Result<(), String> {
        self.config.peak_guard = peak_guard;
        self.save()
    }

    /// Remote control is reachable by anyone on the LAN, so it never runs without a PIN: an empty
    /// or too short PIN is replaced by a generated 6-digit one (shown in Settings).
    pub fn set_remote_config(&mut self, mut remote: RemoteServerConfig) -> Result<(), String> {
        remote.pin = remote.pin.trim().to_string();
        if remote.enabled && remote.pin.chars().count() < 4 {
            remote.pin = crate::remote_server::generate_pin();
        }
        self.config.remote = remote;
        self.save()
    }

    pub fn set_auto_restore_output(&mut self, enabled: bool) -> Result<(), String> {
        self.config.auto_restore_output = enabled;
        self.save()
    }

    pub fn set_mirror(&mut self, mirror: AudioMirrorConfig) -> Result<(), String> {
        self.config.mirror = mirror;
        self.save()
    }

    pub fn set_hold_duck(&mut self, hold_duck: HoldDuckShortcut) -> Result<(), String> {
        self.config.hold_duck = hold_duck;
        self.save()
    }

    pub fn set_schedule(&mut self, schedule: ScheduleConfig) -> Result<(), String> {
        self.config.schedule = schedule;
        self.save()
    }

    pub fn set_onboarding_completed(&mut self, completed: bool) -> Result<(), String> {
        self.config.onboarding_completed = completed;
        self.save()
    }

    pub fn set_sidetone(&mut self, sidetone: SidetoneConfig) -> Result<(), String> {
        self.config.sidetone = sidetone;
        self.save()
    }

    pub fn set_check_updates(&mut self, enabled: bool) -> Result<(), String> {
        self.config.check_updates = enabled;
        self.save()
    }

    pub fn set_doctor_ignored_apps(&mut self, apps: Vec<String>) -> Result<(), String> {
        self.config.doctor_ignored_apps = apps;
        self.save()
    }

    pub fn set_hud(&mut self, hud: HudConfig) -> Result<(), String> {
        self.config.hud = hud;
        self.save()
    }

    pub fn set_eq_apo_enabled(&mut self, enabled: bool) -> Result<(), String> {
        self.config.eq_apo_enabled = enabled;
        self.save()
    }

    pub fn set_profile_eq_preset(
        &mut self,
        profile_id: &str,
        preset: Option<String>,
    ) -> Result<AudioProfile, String> {
        let p = self
            .config
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("Profile '{profile_id}' not found"))?;
        p.eq_apo_preset = preset.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let updated = p.clone();
        self.save()?;
        Ok(updated)
    }

    pub fn set_profile_eq_bands(
        &mut self,
        profile_id: &str,
        bands: Vec<EqBandConfig>,
        auto_preamp: bool,
    ) -> Result<AudioProfile, String> {
        let p = self
            .config
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("Profile '{profile_id}' not found"))?;
        p.eq_bands = bands
            .into_iter()
            .map(|mut b| {
                b.freq_hz = b.freq_hz.clamp(20.0, 20000.0);
                b.gain_db = b.gain_db.clamp(-15.0, 15.0);
                b.q = b.q.clamp(0.3, 12.0);
                if b.kind != "LSC" && b.kind != "HSC" {
                    b.kind = "PK".to_string();
                }
                b
            })
            .collect();
        p.eq_auto_preamp = auto_preamp;
        let updated = p.clone();
        self.save()?;
        Ok(updated)
    }

    pub fn set_safe_new_app_ceiling(&mut self, ceiling: Option<f32>) -> Result<(), String> {
        self.config.safe_new_app_ceiling = ceiling.map(|c| c.clamp(0.10, 0.95));
        self.save()
    }

    /// Exports a portable single-scene JSON without machine-local endpoint GUIDs.
    pub fn export_single_profile(&self, profile_id: &str) -> Result<String, String> {
        let p = self
            .config
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("Profile '{profile_id}' not found"))?
            .clone();
        let portable = AudioProfile {
            id: p.id,
            name: p.name,
            is_builtin: false,
            output_device_id: None,
            input_device_id: None,
            master_volume: p.master_volume,
            master_muted: p.master_muted,
            app_settings: p.app_settings,
            ducking: p.ducking,
            eq_apo_preset: p.eq_apo_preset,
            eq_bands: p.eq_bands,
            eq_auto_preamp: p.eq_auto_preamp,
        };
        serde_json::to_string_pretty(&portable)
            .map_err(|e| format!("Failed to serialize scene: {e}"))
    }

    /// Imports a portable single-scene JSON, assigning a unique non-builtin ID.
    pub fn import_single_profile(&mut self, raw_json: &str) -> Result<AudioProfile, String> {
        let mut parsed = serde_json::from_str::<AudioProfile>(raw_json)
            .map_err(|e| format!("Invalid FlowMix scene JSON: {e}"))?;
        let trimmed: String = parsed.name.trim().chars().take(64).collect();
        if trimmed.is_empty() {
            return Err("Imported scene must have a name".to_string());
        }
        // Scenes arrive from other people (codes, .flowmix files): keep every value in range and
        // never carry machine-specific references.
        parsed.output_device_id = None;
        parsed.input_device_id = None;
        parsed.eq_apo_preset = None;
        parsed.master_volume = parsed.master_volume.clamp(0.0, 1.0);
        parsed.app_settings.truncate(128);
        for s in &mut parsed.app_settings {
            s.volume = s.volume.clamp(0.0, 1.0);
            s.balance = s.balance.clamp(-1.0, 1.0);
            s.app_name = s.app_name.chars().take(128).collect();
        }
        parsed.eq_bands.truncate(20);
        let d = &mut parsed.ducking;
        d.threshold = d.threshold.clamp(0.01, 1.0);
        d.duck_level = d.duck_level.clamp(0.0, 1.0);
        d.release_hold_ms = d.release_hold_ms.min(10_000);
        d.fade_ms = d.fade_ms.min(5_000);
        let slug: String = trimmed
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let base_id = slug.trim_matches('-').to_string();
        let base_id = if base_id.is_empty() {
            "imported".to_string()
        } else {
            base_id
        };
        let mut id = base_id.clone();
        let mut n = 2usize;
        while self.config.profiles.iter().any(|p| p.id == id) {
            id = format!("{base_id}-{n}");
            n += 1;
        }
        parsed.id = id;
        parsed.name = trimmed;
        parsed.is_builtin = false;
        parsed.ducking.trigger_app_key = canonicalize_saved_key(&parsed.ducking.trigger_app_key);
        for k in &mut parsed.ducking.target_app_keys {
            *k = canonicalize_saved_key(k);
        }
        for s in &mut parsed.app_settings {
            s.app_key = canonicalize_saved_key(&s.app_key);
        }
        if parsed.ducking.duck_mode.is_empty() {
            parsed.ducking.duck_mode = "targets".to_string();
        }
        for k in &mut parsed.ducking.whitelist_app_keys {
            *k = canonicalize_saved_key(k);
        }
        for b in &mut parsed.eq_bands {
            b.freq_hz = b.freq_hz.clamp(20.0, 20000.0);
            b.gain_db = b.gain_db.clamp(-15.0, 15.0);
            b.q = b.q.clamp(0.3, 12.0);
        }
        self.config.profiles.push(parsed.clone());
        self.save()?;
        Ok(parsed)
    }

    pub fn export_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&self.config)
            .map_err(|e| format!("Failed to export FlowMix config: {e}"))
    }

    pub fn import_json(&mut self, raw_json: &str) -> Result<(), String> {
        let (parsed, dropped) =
            parse_config(raw_json).map_err(|e| format!("Invalid FlowMix config JSON: {e}"))?;
        if dropped > 0 {
            tracing::warn!("config import: skipped {dropped} malformed entries");
        }
        self.config = parsed;
        self.save()
    }
}

fn migrate_legacy_keys(cfg: &mut AppConfig) {
    let mut seen_pins = HashSet::new();
    cfg.pinned_apps.retain_mut(|p| {
        p.app_key = canonicalize_saved_key(&p.app_key);
        seen_pins.insert(p.app_key.clone())
    });

    cfg.ducking.trigger_app_key = canonicalize_saved_key(&cfg.ducking.trigger_app_key);
    let mut seen_targets = HashSet::new();
    cfg.ducking.target_app_keys.retain_mut(|k| {
        *k = canonicalize_saved_key(k);
        seen_targets.insert(k.clone())
    });
    let mut seen_wl = HashSet::new();
    cfg.ducking.whitelist_app_keys.retain_mut(|k| {
        *k = canonicalize_saved_key(k);
        seen_wl.insert(k.clone())
    });
    if cfg.ducking.duck_mode.is_empty() {
        cfg.ducking.duck_mode = "targets".to_string();
    }

    for p in &mut cfg.profiles {
        p.ducking.trigger_app_key = canonicalize_saved_key(&p.ducking.trigger_app_key);
        let mut p_targets = HashSet::new();
        p.ducking.target_app_keys.retain_mut(|k| {
            *k = canonicalize_saved_key(k);
            p_targets.insert(k.clone())
        });
        let mut p_wl = HashSet::new();
        p.ducking.whitelist_app_keys.retain_mut(|k| {
            *k = canonicalize_saved_key(k);
            p_wl.insert(k.clone())
        });
        if p.ducking.duck_mode.is_empty() {
            p.ducking.duck_mode = "targets".to_string();
        }
        for s in &mut p.app_settings {
            s.app_key = canonicalize_saved_key(&s.app_key);
        }
    }

    for hk in &mut cfg.hotkeys {
        if let HotkeyAction::MuteApp { app_key, .. } = &mut hk.action {
            *app_key = canonicalize_saved_key(app_key);
        }
    }

    for binding in &mut cfg.midi.bindings {
        match &mut binding.action {
            MidiAction::AppVolume { app_key, .. } | MidiAction::MuteApp { app_key, .. } => {
                *app_key = canonicalize_saved_key(app_key);
            }
            _ => {}
        }
    }

    let mut seen_locked = HashSet::new();
    cfg.locked_apps.retain_mut(|k| {
        *k = canonicalize_saved_key(k);
        seen_locked.insert(k.clone())
    });

    let mut seen_order = HashSet::new();
    cfg.channel_order.retain_mut(|k| {
        *k = canonicalize_saved_key(k);
        seen_order.insert(k.clone())
    });

    let normalized_dca: HashMap<String, String> = cfg
        .dca_groups
        .iter()
        .filter(|(_, g)| *g == "A" || *g == "B")
        .map(|(k, g)| (canonicalize_saved_key(k), g.clone()))
        .collect();
    cfg.dca_groups = normalized_dca;

    let mut seen_guard = HashSet::new();
    cfg.peak_guard.app_keys.retain_mut(|k| {
        *k = canonicalize_saved_key(k);
        seen_guard.insert(k.clone())
    });
}

pub fn default_profiles() -> Vec<AudioProfile> {
    vec![
        AudioProfile {
            id: "gaming".to_string(),
            name: "Gaming".to_string(),
            is_builtin: true,
            output_device_id: None,
            input_device_id: None,
            master_volume: 1.0,
            master_muted: false,
            app_settings: Vec::new(),
            ducking: DuckingConfig {
                enabled: true,
                trigger_app_key: "__mic__".to_string(),
                target_app_keys: Vec::new(),
                duck_mode: "targets".to_string(),
                whitelist_app_keys: Vec::new(),
                threshold: 0.05,
                duck_level: 0.20,
                release_hold_ms: 1500,
                fade_ms: 250,
            },
            eq_apo_preset: None,
            eq_bands: Vec::new(),
            eq_auto_preamp: true,
        },
        AudioProfile {
            id: "focus".to_string(),
            name: "Focus".to_string(),
            is_builtin: true,
            output_device_id: None,
            input_device_id: None,
            master_volume: 0.65,
            master_muted: false,
            app_settings: Vec::new(),
            ducking: DuckingConfig::default(),
            eq_apo_preset: None,
            eq_bands: Vec::new(),
            eq_auto_preamp: true,
        },
        AudioProfile {
            id: "media".to_string(),
            name: "Media".to_string(),
            is_builtin: true,
            output_device_id: None,
            input_device_id: None,
            master_volume: 1.0,
            master_muted: false,
            app_settings: Vec::new(),
            ducking: DuckingConfig::default(),
            eq_apo_preset: None,
            eq_bands: Vec::new(),
            eq_auto_preamp: true,
        },
    ]
}

/// UI language for a fresh install, from the user's Windows language preferences
/// (Settings > Time & language) and regional format.
fn detect_windows_language() -> &'static str {
    let mut tags = read_hkcu_strings(r"Control Panel\International\User Profile", "Languages");
    tags.truncate(1);
    tags.extend(read_hkcu_strings(r"Control Panel\International", "LocaleName"));
    language_for_tags(&tags)
}

/// Russian UI for Russian and neighbouring-language users (the app ships English and Russian).
fn language_for_tags(tags: &[String]) -> &'static str {
    let cis = ["ru", "uk", "be", "kk"];
    let is_cis = tags.iter().any(|tag| {
        let primary = tag.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        cis.contains(&primary.as_str())
    });
    if is_cis {
        "ru"
    } else {
        "en"
    }
}

/// Reads a REG_SZ or REG_MULTI_SZ value under HKCU as a list of strings.
fn read_hkcu_strings(subkey: &str, value: &str) -> Vec<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ,
    };
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (subkey_w, value_w) = (wide(subkey), wide(value));
    let mut buf = vec![0u16; 2048];
    let mut size = (buf.len() * 2) as u32;
    let res = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if res.is_err() {
        return Vec::new();
    }
    let len = (size as usize / 2).min(buf.len());
    String::from_utf16_lossy(&buf[..len])
        .split('\0')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_run_language_follows_windows_preferences() {
        let tags = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(language_for_tags(&tags(&["ru", "ru-RU"])), "ru");
        assert_eq!(language_for_tags(&tags(&["en-US", "ru-RU"])), "ru");
        assert_eq!(language_for_tags(&tags(&["uk-UA"])), "ru");
        assert_eq!(language_for_tags(&tags(&["en-US", "en-GB"])), "en");
        assert_eq!(language_for_tags(&tags(&["de-DE"])), "en");
        assert_eq!(language_for_tags(&[]), "en");
    }

    #[test]
    fn profile_store_roundtrip_and_creation() {
        let tmp = std::env::temp_dir().join(format!(
            "flowmix-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut store = ProfileStore::load_or_default(tmp.clone());
        assert_eq!(store.config.profiles.len(), 3);
        assert_eq!(store.config.profiles[0].name, "Gaming");

        let snap = AudioSnapshot {
            outputs: Vec::new(),
            inputs: Vec::new(),
            default_output_id: Some("out-1".to_string()),
            default_input_id: None,
            master_volume: 0.72,
            master_muted: false,
            default_input_muted: false,
            groups: Vec::new(),
            active_profile_id: Some("gaming".to_string()),
            ducking_active: false,
            per_app_routing_supported: true,
            com_apartment: "MTA".to_string(),
            sleep_fade_remaining_sec: None,
        };

        let created = store
            .create_profile_from_snapshot("Stream Night".to_string(), &snap)
            .expect("create profile");
        assert_eq!(created.id, "stream-night");
        assert!((created.master_volume - 0.72).abs() < 0.001);

        let mut reloaded = ProfileStore::load_or_default(tmp.clone());
        assert_eq!(reloaded.config.profiles.len(), 4);
        assert_eq!(
            reloaded.config.active_profile_id.as_deref(),
            Some("stream-night")
        );

        // Export portable single profile and re-import as non-conflicting clone
        let single_json = reloaded
            .export_single_profile("stream-night")
            .expect("export single");
        let imported = reloaded
            .import_single_profile(&single_json)
            .expect("import single");
        assert_eq!(imported.id, "stream-night-2");
        assert!(!imported.is_builtin);
        assert!(imported.output_device_id.is_none());

        let _ = fs::remove_dir_all(tmp);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flowmix-cfg-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn corrupt_copies(dir: &Path) -> usize {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.corrupt-")
            })
            .count()
    }

    #[test]
    fn corrupted_config_is_preserved_and_restored_from_backup() {
        let dir = temp_dir("corrupt");
        {
            let mut store = ProfileStore::load_or_default(dir.clone());
            store.config.language = "ru".to_string();
            store.save().unwrap();
            // Second save rotates the first good file into config.json.bak.
            store.config.start_minimized = true;
            store.save().unwrap();
        }
        // Simulate a power loss that truncated config.json.
        fs::write(dir.join("config.json"), "{\"profiles\": [ {\"id\": \"ga").unwrap();

        let store = ProfileStore::load_or_default(dir.clone());
        assert_eq!(store.config.language, "ru", "must restore from backup, not defaults");
        assert!(store.notice.as_deref().unwrap_or("").contains("backup"));
        assert_eq!(corrupt_copies(&dir), 1, "damaged file must be kept aside");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_config_without_backup_falls_back_to_defaults_but_keeps_copy() {
        let dir = temp_dir("empty");
        fs::write(dir.join("config.json"), "").unwrap();
        let store = ProfileStore::load_or_default(dir.clone());
        assert_eq!(store.config.profiles.len(), 3);
        assert!(store.notice.is_some());
        assert_eq!(corrupt_copies(&dir), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn partial_legacy_config_keeps_user_data_and_defaults_missing_fields() {
        // No toggle_devices / hotkeys / ducking: must not wipe profiles.
        let raw = r#"{
            "active_profile_id": "night",
            "profiles": [
                {"id": "night", "name": "Night", "master_volume": 0.4},
                {"id": "broken"},
                {"id": "x", "name": "X", "app_settings": [{"app_key": "chrome.exe", "volume": 0.5}, 42]}
            ],
            "pinned_apps": []
        }"#;
        let (cfg, dropped) = parse_config(raw).unwrap();
        assert_eq!(dropped, 2, "one profile without name + one bad app setting");
        assert_eq!(cfg.profiles.len(), 2);
        assert_eq!(cfg.active_profile_id.as_deref(), Some("night"));
        assert!((cfg.profiles[0].master_volume - 0.4).abs() < 1e-6);
        assert_eq!(cfg.profiles[1].app_settings.len(), 1);
        assert!(cfg.onboarding_completed, "legacy configs stay onboarded");
        assert!(cfg.toggle_devices.device_a_id.is_none());
    }

    #[test]
    fn dangling_active_profile_is_repaired() {
        let raw = r#"{"active_profile_id": "deleted", "profiles": [{"id": "a", "name": "A"}]}"#;
        let (cfg, _) = parse_config(raw).unwrap();
        assert_eq!(cfg.active_profile_id.as_deref(), Some("a"));
    }
}
