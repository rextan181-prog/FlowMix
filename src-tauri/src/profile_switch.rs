//! Serial profile ownership across UI, tray, hotkey, MIDI, remote, scheduler and game rules.
//! All automatic decisions are evaluated and applied under the same lock as
//! manual profile switches; no asynchronously captured profile can win later.
use crate::{
    audio_engine::ProfileRouteMode,
    models::{AppConfig, AudioSnapshot, DuckingConfig, TemporaryProfileRecovery},
    AppState, InnerAppState,
};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub(crate) struct Coordinator {
    pub(crate) serial: tokio::sync::Mutex<()>,
    /// A marker loaded from a previous process, or an explicitly failed restore
    /// in this process, blocks automation until a confirmed manual profile choice.
    recovery_pending: AtomicBool,
}

impl Coordinator {
    pub(crate) fn new(recovery_pending: bool) -> Self {
        Self { serial: Default::default(), recovery_pending: AtomicBool::new(recovery_pending) }
    }
    pub(crate) fn recovery_pending(&self) -> bool {
        self.recovery_pending.load(Ordering::Acquire)
    }
}

/// Caller holds the profile coordinator lock. The durable marker already exists
/// (temporary entry saved it); preserve it and prevent further automatic scenes.
pub(crate) fn pause_unconfirmed_restore_locked(st: &InnerAppState) {
    if st.store.lock().config.temporary_profile_recovery.is_some() {
        st.profile_switch.recovery_pending.store(true, Ordering::Release);
        tracing::warn!("Temporary restoration failed; automatic profile changes paused until explicit selection");
    }
}

pub(crate) async fn manual_from_app(
    app: &AppHandle,
    profile_id: &str,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let st = app.try_state::<AppState>().and_then(|state| state.try_get())
        .ok_or("FlowMix backend is not ready")?;
    manual(app, &st, profile_id).await
}

pub(crate) async fn manual(
    app: &AppHandle,
    st: &InnerAppState,
    profile_id: &str,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let _guard = st.profile_switch.serial.lock().await;
    if crate::shutdown_started() {
        return Err("FlowMix is closing".into());
    }
    // A typo, removed profile, or other invalid command must not revoke a real game/rule.
    if !st.store.lock().config.profiles.iter().any(|p| p.id == profile_id) {
        return Err(format!("Profile '{profile_id}' not found"));
    }
    permanent_choice_locked(app, st, profile_id, None).await
}

/// A failed persistence/apply must not revoke a temporary owner while its
/// scene is still selected. A confirmed manual/schedule target wins even when
/// an ancillary route command has failed.
pub(crate) async fn permanent_choice_locked(
    app: &AppHandle, st: &InnerAppState, profile_id: &str, expected_current: Option<&str>,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let mut progress = ApplyProgress::default();
    let result = apply_with_progress_locked(
        app, st, profile_id, None, expected_current, ProfileRouteMode::Permanent, &mut progress,
    ).await;
    if progress.profile_confirmed {
        // Even a re-selection of the SAME temporary profile is a confirmed
        // new manual choice. An ancillary route/recovery error is not proof
        // that the audio selection failed or permission to restore over it.
        st.auto_scenes.notify_manual_profile_switch();
        if result.is_err() && st.store.lock().config.temporary_profile_recovery.is_some() {
            st.profile_switch.recovery_pending.store(true, Ordering::Release);
            tracing::warn!("Explicit selection confirmed, temporary route recovery remains uncertain; automation paused");
        }
        st.auto_scenes.emit_game_status(app);
    }
    result
}

#[derive(Default)]
struct ApplyProgress {
    profile_confirmed: bool,
}

impl ApplyProgress {
    fn confirm_profile(&mut self, requested: &str, observed: Option<&str>) -> bool {
        let confirmed = observed == Some(requested);
        self.profile_confirmed |= confirmed;
        confirmed
    }
}

struct Prior {
    active_profile_id: Option<String>,
    ducking: DuckingConfig,
    active_rule_id: Option<String>,
    recovery: Option<TemporaryProfileRecovery>,
}

/// The caller must hold `st.profile_switch.serial`. Verify expected prior
/// profile against the current store, commit durable settings before applying,
/// then check engine acknowledgement. Restore only these owned config fields
/// (other concurrently saved user preferences must not be overwritten).
pub(crate) async fn apply_locked(
    app: &AppHandle,
    st: &InnerAppState,
    profile_id: &str,
    rule_id: Option<String>,
    expected_current: Option<&str>,
    route_mode: ProfileRouteMode,
) -> Result<(AudioSnapshot, AppConfig), String> {
    let mut progress = ApplyProgress::default();
    apply_with_progress_locked(app, st, profile_id, rule_id, expected_current, route_mode, &mut progress).await
}

async fn apply_with_progress_locked(
    app: &AppHandle,
    st: &InnerAppState,
    profile_id: &str,
    rule_id: Option<String>,
    expected_current: Option<&str>,
    route_mode: ProfileRouteMode,
    progress: &mut ApplyProgress,
) -> Result<(AudioSnapshot, AppConfig), String> {
    if crate::shutdown_started() {
        return Err("FlowMix is closing".into());
    }
    let automatic=expected_current.is_some()||rule_id.is_some()||matches!(route_mode,ProfileRouteMode::Temporary|ProfileRouteMode::Restore);
    if automatic&&!st.audio.recovery_allows_automatic_profile(){return Err("automatic profile paused while audio recovery requires review".into());}
    if let Some(expected) = expected_current {
        let live = st.audio.get_snapshot().await?;
        if live.active_profile_id.as_deref() != Some(expected) {
            return Err("Audio profile ownership changed before automatic transition".into());
        }
    }
    let (profile, prior, rollback_profile, intended_recovery) = {
        let mut store = st.store.lock();
        if expected_current.is_some() && store.config.active_profile_id.as_deref() != expected_current {
            return Err("Profile changed before automatic transition".into());
        }
        let mut profile = store.config.profiles.iter().find(|p| p.id == profile_id).cloned()
            .ok_or_else(|| format!("Profile '{profile_id}' not found"))?;
        let prior = Prior {
            active_profile_id: store.config.active_profile_id.clone(),
            ducking: store.config.ducking.clone(),
            active_rule_id: store.config.auto_scenes.active_rule_id.clone(),
            recovery: store.config.temporary_profile_recovery.clone(),
        };
        profile.ducking.inherit_current_consent(&prior.ducking);
        let rollback_profile = prior.active_profile_id.as_ref()
            .and_then(|id| store.config.profiles.iter().find(|p| &p.id == id)).cloned();
        if matches!(route_mode, ProfileRouteMode::Temporary) {
            let previous = prior.recovery.as_ref()
                .filter(|r| prior.active_profile_id.as_deref() == Some(r.owned_profile_id.as_str()))
                .map(|r| r.previous_profile_id.clone())
                .or_else(|| prior.active_profile_id.clone())
                .ok_or("Temporary profile has no previous profile")?;
            store.config.temporary_profile_recovery = Some(TemporaryProfileRecovery {
                previous_profile_id: previous, owned_profile_id: profile.id.clone(),
            });
        }
        let intended_recovery = store.config.temporary_profile_recovery.clone();
        store.config.active_profile_id = Some(profile.id.clone());
        store.config.ducking = profile.ducking.clone();
        store.config.auto_scenes.active_rule_id = rule_id.clone();
        if let Err(e) = store.save() {
            store.config.active_profile_id = prior.active_profile_id;
            store.config.ducking = prior.ducking;
            store.config.auto_scenes.active_rule_id = prior.active_rule_id;
            store.config.temporary_profile_recovery = prior.recovery;
            return Err(e);
        }
        (profile, prior, rollback_profile, intended_recovery)
    };
    let routes = profile.app_output_routes.iter().map(|route| {
        (route.app_key.clone(), route.output_device_id.clone())
    }).collect();
    let target_ducking = profile.ducking.clone();
    let prior_selected_target = prior.active_profile_id.as_deref() == Some(profile_id);
    let result = st.audio.apply_profile(profile,automatic).await;
    let snap = match result {
        Ok(snap) if progress.confirm_profile(profile_id, snap.active_profile_id.as_deref()) => snap,
        other => {
            let error = match other {
                Ok(_) => "Audio engine did not confirm the requested profile".to_string(),
                Err(e) => e,
            };
            let restored_settings = {
                let mut store = st.store.lock();
                store.config.active_profile_id = prior.active_profile_id;
                store.config.ducking = prior.ducking;
                store.config.auto_scenes.active_rule_id = prior.active_rule_id;
                store.config.temporary_profile_recovery = prior.recovery;
                store.save()
            };
            let rollback = if let Some(mut previous) = rollback_profile {
                let id = previous.id.clone();
                previous.ducking = st.store.lock().config.ducking.clone();
                st.audio.apply_profile(previous,true).await.and_then(|snap| {
                    if snap.active_profile_id.as_deref() == Some(id.as_str()) { Ok(snap) }
                    else { Err("Previous audio profile was not confirmed".into()) }
                })
            } else {
                Err("Previous profile is no longer available".into())
            };
            if rollback.is_err() {
                if let Ok(actual) = st.audio.get_snapshot().await {
                    if actual.active_profile_id.as_deref() == Some(profile_id) {
                        // The target may have partially applied. Preserve its
                        // actual identity and local recovery marker; do not
                        // report success or let automation lose ownership.
                        // A different confirmed actual target is also an
                        // explicit choice; do not infer a new same-ID choice
                        // merely from the unchanged ID after a failed apply.
                        if !prior_selected_target {
                            progress.confirm_profile(profile_id, actual.active_profile_id.as_deref());
                        }
                        let mut store = st.store.lock();
                        store.config.active_profile_id = Some(profile_id.to_owned());
                        store.config.ducking = target_ducking;
                        store.config.auto_scenes.active_rule_id = rule_id;
                        store.config.temporary_profile_recovery = intended_recovery;
                        if let Err(e) = store.save() { tracing::error!("Partial profile state not saved: {e}"); }
                    }
                    let _ = app.emit("audio://sessions", &actual);
                }
            }
            crate::eq_sync::sync(app).await;
            let cfg = st.sync_shared_config();
            if let Ok(ref recovered) = rollback {
                let _ = app.emit("audio://sessions", recovered);
            }
            let _ = app.emit("config://updated", &cfg);
            if let Err(e) = restored_settings {
                tracing::error!("Profile rollback settings failed: {e}");
                return Err(format!("{error}; previous settings could not be saved: {e}"));
            }
            if let Err(e) = rollback {
                tracing::error!("Profile rollback audio failed: {e}");
                return Err(format!("{error}; previous audio profile could not be restored: {e}"));
            }
            return Err(error);
        }
    };
    // The audio engine owns safe per-app route leases and reports pending or
    // indeterminate route changes separately. Do not claim a plan accepted if
    // the command channel itself failed after the profile was selected.
    let permanent = matches!(route_mode, ProfileRouteMode::Permanent);
    let restore = matches!(route_mode, ProfileRouteMode::Restore);
    let route_result = st.audio.set_profile_routes(routes, route_mode).await;
    let recovery_result = if route_result.is_ok() && permanent {
        clear_recovery_locked(st)
    } else {
        if route_result.is_ok() && restore {
            // A plan registration is not proof of restoration (late apps and
            // inconsistent Windows role values can be unresolved).
            if let Err(e) = maybe_clear_restored_locked(st).await {
                tracing::warn!("Temporary route restoration remains unconfirmed: {e}");
            }
        }
        Ok(())
    };
    crate::eq_sync::sync(app).await;
    let cfg = st.sync_shared_config();
    st.last_tray_master_pct.store(
        (snap.master_volume.clamp(0.0, 1.0) * 100.0).round() as u32,
        Ordering::Release,
    );
    crate::rebuild_tray_menu(app, &cfg, &snap.outputs);
    let _ = app.emit("audio://sessions", &snap);
    let _ = app.emit("config://updated", &cfg);
    route_result.map_err(|e| format!("Profile selected, routes not accepted: {e}"))?;
    recovery_result.map_err(|e| format!("Profile selected, recovery marker remains: {e}"))?;
    Ok((snap, cfg))
}

/// Editing one remembered route must not abandon other still-owned temporary
/// restores. Active temporary owners update their lease; the confirmed
/// baseline continues restore; uncertain recovery allows storage only.
pub(crate) fn route_edit_mode(
    cfg: &AppConfig, game_active: bool, recovery_pending: bool, live_profile: Option<&str>,
) -> Option<ProfileRouteMode> {
    if recovery_pending { return None; }
    let Some(marker) = &cfg.temporary_profile_recovery else {
        return (!game_active).then_some(ProfileRouteMode::UpdatePermanent);
    };
    let current = cfg.active_profile_id.as_deref()?;
    if live_profile != Some(current) { return None; }
    if game_active || cfg.auto_scenes.active_rule_id.is_some() {
        return (current == marker.owned_profile_id).then_some(ProfileRouteMode::Temporary);
    }
    (current == marker.previous_profile_id).then_some(ProfileRouteMode::Restore)
}

/// Reconcile the current explicitly remembered routes without reapplying volume
/// or silently changing default devices (configuration edit, create/import).
/// Caller holds the profile coordinator lock.
pub(crate) async fn refresh_routes_locked(st: &InnerAppState, mode: ProfileRouteMode) -> Result<(), String> {
    let routes = {
        let store = st.store.lock();
        store.config.active_profile_id.as_ref()
            .and_then(|id| store.config.profiles.iter().find(|p| &p.id == id))
            .map(|p| p.app_output_routes.iter().map(|r| (r.app_key.clone(), r.output_device_id.clone())).collect())
            .unwrap_or_default()
    };
    st.audio.set_profile_routes(routes, mode).await
}


/// Called after an explicit user profile choice. On error the marker remains
/// durable and automation remains paused after a crash.
pub(crate) fn clear_recovery_locked(st: &InnerAppState) -> Result<(), String> {
    let mut store = st.store.lock();
    let previous = store.config.temporary_profile_recovery.take();
    if previous.is_some() {
        if let Err(e) = store.save() {
            store.config.temporary_profile_recovery = previous;
            return Err(e);
        }
    }
    st.profile_switch.recovery_pending.store(false, Ordering::Release);
    Ok(())
}

fn routes_restored(status: &[crate::audio_engine::ProfileRouteStatus]) -> bool {
    // Successful restores leave the temporary journal. An explicit manual
    // change that suppressed restoration is also safe to leave alone.
    status.iter().all(|route| route.mode == "permanent"
        || (route.mode == "restore" && route.state == "suppressed"))
}

pub(crate) async fn maybe_clear_restored_locked(st: &InnerAppState) -> Result<(), String> {
    if st.profile_switch.recovery_pending() { return Ok(()); }
    let previous = {
        let store = st.store.lock();
        store.config.temporary_profile_recovery.as_ref().and_then(|marker| {
            (store.config.active_profile_id.as_deref() == Some(marker.previous_profile_id.as_str())
                && store.config.auto_scenes.active_rule_id.is_none())
                .then(|| marker.previous_profile_id.clone())
        })
    };
    let Some(previous) = previous else { return Ok(()); };
    if st.audio.get_snapshot().await?.active_profile_id.as_deref() != Some(previous.as_str()) {
        return Err("Previous audio profile has not been confirmed".into());
    }
    if !routes_restored(&st.audio.get_profile_route_status().await?) {
        return Err("Temporary app routes are still pending or unconfirmed".into());
    }
    clear_recovery_locked(st)
}

/// Shutdown runs on a non-async Windows event thread. Never wait for the UI
/// coordinator lock if another task is applying a profile: keep the marker and
/// let the audio worker perform its own safe route cleanup if possible.
pub(crate) async fn graceful_restore(app: &AppHandle, st: &InnerAppState) -> Result<(), String> {
    let _guard = st.profile_switch.serial.try_lock()
        .map_err(|_| "Profile transition still in progress at shutdown")?;
    let route_status = st.audio.restore_temporary_routes_for_shutdown().await?;
    if st.profile_switch.recovery_pending() {
        return Err("Temporary route recovery remains unconfirmed; choose a profile explicitly".into());
    }
    let (marker, current, active_rule_id, previous, owned) = {
        let store = st.store.lock();
        let Some(marker) = store.config.temporary_profile_recovery.clone() else {
            return if routes_restored(&route_status) { Ok(()) }
                else { Err("Temporary app routes remain unconfirmed".into()) };
        };
        let current = store.config.active_profile_id.clone();
        let active_rule_id = store.config.auto_scenes.active_rule_id.clone();
        let previous = store.config.profiles.iter().find(|p| p.id == marker.previous_profile_id).cloned();
        let owned = store.config.profiles.iter().find(|p| p.id == marker.owned_profile_id).cloned();
        (marker, current, active_rule_id, previous, owned)
    };
    let live = st.audio.get_snapshot().await?;
    if live.active_profile_id != current {
        return Err("Closing profile ownership could not be verified".into());
    }
    if current.as_deref() == Some(marker.owned_profile_id.as_str())
        && current.as_deref() != Some(marker.previous_profile_id.as_str())
    {
        if st.auto_scenes.owned_previous_profile(current.as_deref(), active_rule_id.as_deref())
            .as_deref() != Some(marker.previous_profile_id.as_str())
        {
            return Err("Temporary profile ownership was not confirmed at shutdown".into());
        }
        let mut previous = previous.ok_or("Previous profile no longer exists")?;
        let owned = owned.ok_or("Owned profile no longer exists")?;
        // Never force an unrelated global device on shutdown. Restore a
        // previously explicit output/input only if this temporary profile
        // explicitly selected the still-current device; otherwise preserve
        // the live default and do not write an unrelated master level.
        let owns_output = owned.output_device_id.is_some() &&
            (live.default_output_id == owned.output_device_id
             || (owned.fallback_output_device_id.is_some() && live.default_output_id == owned.fallback_output_device_id));
        if !owns_output {
            previous.output_device_id = None;
            previous.fallback_output_device_id = None;
            previous.master_volume = live.master_volume;
            previous.master_muted = live.master_muted;
        }
        if owned.input_device_id.is_none() || live.default_input_id != owned.input_device_id {
            previous.input_device_id = None;
        }
        // Keep an apparent manual master adjustment made while the game was
        // running; ordinary profile changes outside shutdown retain their
        // existing behavior.
        if (live.master_volume - owned.master_volume).abs() > 0.02 || live.master_muted != owned.master_muted {
            previous.master_volume = live.master_volume;
            previous.master_muted = live.master_muted;
        }
        previous.ducking.isolated_app_meter = false;
        let previous_ducking = previous.ducking.clone();
        let id = previous.id.clone();
        let restored = st.audio.apply_profile(previous,true).await?;
        if restored.active_profile_id.as_deref() != Some(id.as_str()) {
            return Err("Closing profile restore was not confirmed".into());
        }
        {
            let mut store = st.store.lock();
            store.config.active_profile_id = Some(id);
            store.config.ducking = previous_ducking;
            store.config.auto_scenes.active_rule_id = None;
            // Do not clear the marker until temporary-route restoration is known.
            store.save()?;
        }
        // Reset A/B and write the restored profile's EQ, without restarting
        // or showing any window while Windows is exiting.
        crate::eq_sync::run(app, st, crate::eq_sync::Change::ResetComparison).await?;
    } else if current.as_deref() != Some(marker.previous_profile_id.as_str()) {
        return Err("Closing profile had a newer choice; no automatic restore attempted".into());
    }
    if !routes_restored(&route_status) {
        return Err("Some temporary app routes could not be confirmed restored at shutdown".into());
    }
    clear_recovery_locked(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_same_profile_selection_survives_ancillary_failure() {
        let mut progress = ApplyProgress::default();
        // Pre-save/failed apply or a different observed profile must not revoke.
        assert!(!progress.profile_confirmed);
        assert!(!progress.confirm_profile("gaming", Some("normal")));
        assert!(!progress.profile_confirmed);
        assert!(!progress.confirm_profile("gaming", None));
        // Explicit reselect of the current temporary scene is still confirmed.
        assert!(progress.confirm_profile("gaming", Some("gaming")));
        // Later ancillary error does not erase the confirmed audio selection.
        assert!(!progress.confirm_profile("gaming", None));
        assert!(progress.profile_confirmed);
    }

    #[test]
    fn route_edit_preserves_pending_restore_and_rejects_unconfirmed_ownership() {
        let mut cfg = AppConfig {
            active_profile_id: Some("normal".into()),
            temporary_profile_recovery: Some(TemporaryProfileRecovery {
                previous_profile_id: "normal".into(), owned_profile_id: "gaming".into(),
            }),
            ..AppConfig::default()
        };
        assert_eq!(route_edit_mode(&cfg, false, false, Some("normal")), Some(ProfileRouteMode::Restore));
        assert_eq!(route_edit_mode(&cfg, false, false, None), None);
        assert_eq!(route_edit_mode(&cfg, false, true, Some("normal")), None);
        cfg.active_profile_id = Some("gaming".into());
        assert_eq!(route_edit_mode(&cfg, false, false, Some("gaming")), None);
        assert_eq!(route_edit_mode(&cfg, true, false, Some("gaming")), Some(ProfileRouteMode::Temporary));
        assert_eq!(route_edit_mode(&cfg, true, false, Some("normal")), None);
        cfg.temporary_profile_recovery = None;
        assert_eq!(route_edit_mode(&cfg, false, false, None), Some(ProfileRouteMode::UpdatePermanent));
    }
}
