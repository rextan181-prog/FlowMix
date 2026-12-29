//! All profile, device and editor changes converge here. The small async lock orders
//! EQ operations; ordinary fader writes release the settings lock before APO I/O.
//! Explicit correction edits use a blocking transaction with the settings save.
use crate::{
    eq_apo,
    models::{AppConfig, EqApoStatus, EqBandConfig, HeadphoneCorrection},
    profiles::ProfileStore,
    AppState, InnerAppState,
};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager};

#[path = "eq_independent.rs"]
mod independent;
pub(crate) use independent::{Mutation as IndependentMutation, OutputEqStatus};

#[derive(Default)]
pub(crate) struct Runtime {
    pub(crate) before_for: Option<String>,
    write_error: Option<String>,
    legacy_reset_pending: bool,
    independent: independent::Runtime,
}

impl Runtime {
    pub(crate) fn has_comparison(&self) -> bool {
        self.before_for.is_some() || self.legacy_reset_pending || !self.independent.before.is_empty()
            || self.independent.restore_pending
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum HeadphoneAction {
    Apply { correction: HeadphoneCorrection },
    Enable { enabled: bool },
    Compare { before: bool },
    Forget,
    Dismiss,
}

pub(crate) enum Change {
    Probe,
    Sync,
    ResetComparison,
    Master(bool),
    Preset(String, Option<String>),
    Bands(String, Vec<EqBandConfig>, bool),
    Headphones(String, HeadphoneAction),
}

impl Change {
    // All changes to the EQ scope/master and all imports take the EQ mutex.
    // Marker presence and a writable shared config are not proof that this
    // profile owns anything. A background refresh is not a request to disable.
    fn for_sync_state(self, enabled: bool, restoring_comparison: bool) -> Self {
        match self {
            Self::Sync | Self::ResetComparison if !enabled && !restoring_comparison => Self::Probe,
            other => other,
        }
    }

    fn writes_legacy_plan(&self) -> bool {
        !matches!(self, Self::Probe | Self::Headphones(_, HeadphoneAction::Dismiss))
    }

    fn persists(&self) -> bool {
        !matches!(
            self,
            Self::Probe
                | Self::Sync
                | Self::ResetComparison
                | Self::Headphones(_, HeadphoneAction::Compare { .. })
        )
    }

    fn apply(
        self,
        store: &mut ProfileStore,
        output: Option<&str>,
        before: &mut bool,
    ) -> Result<(), String> {
        match self {
            Self::Sync | Self::Probe => Ok(()),
            Self::ResetComparison => {
                *before = false;
                Ok(())
            }
            Self::Master(enabled) => {
                *before = false;
                store.set_eq_apo_enabled(enabled)
            }
            Self::Preset(id, preset) => store.set_profile_eq_preset(&id, preset).map(|_| ()),
            Self::Bands(id, bands, auto) => {
                store.set_profile_eq_bands(&id, bands, auto).map(|_| ())
            }
            Self::Headphones(id, action) => {
                let persists = !matches!(action, HeadphoneAction::Compare { .. });
                apply_headphone(&mut store.config, output, id, action, before)?;
                if persists { store.save()?; }
                Ok(())
            }
        }
    }
}

fn apply_headphone(
    cfg: &mut AppConfig,
    output: Option<&str>,
    id: String,
    action: HeadphoneAction,
    before: &mut bool,
) -> Result<(), String> {
    if output != Some(id.as_str()) { return Err("output_changed:0".into()); }
    if eq_apo::endpoint_guid(&id).is_none() { return Err("invalid_output:0".into()); }
    match action {
        HeadphoneAction::Compare { before: target } => {
            if !cfg.eq_apo_enabled || !cfg.headphone_eq.get(&id).is_some_and(|c| c.enabled) {
                return Err("correction_off:0".into());
            }
            *before = target;
        }
        HeadphoneAction::Apply { mut correction } => {
            if !cfg.eq_apo_enabled { return Err("correction_off:0".into()); }
            if !correction.is_valid() { return Err("invalid_correction:0".into()); }
            correction.enabled = true;
            cfg.headphone_eq.insert(id, correction);
            *before = false;
        }
        HeadphoneAction::Enable { enabled } => {
            if enabled && !cfg.eq_apo_enabled { return Err("correction_off:0".into()); }
            cfg.headphone_eq.get_mut(&id).ok_or("correction_off:0")?.enabled = enabled;
            *before = false;
        }
        HeadphoneAction::Forget => {
            cfg.headphone_eq.remove(&id);
            *before = false;
        }
        HeadphoneAction::Dismiss => {
            if !cfg.autoeq_dismissed.contains(&id) { cfg.autoeq_dismissed.push(id); }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Plan {
    preset: Option<String>,
    bands: Vec<EqBandConfig>,
    auto_preamp: bool,
    correction: Option<HeadphoneCorrection>,
    before: bool,
}

impl Plan {
    fn from_config(cfg: &AppConfig, output: Option<&str>, before: bool) -> Self {
        if !cfg.eq_apo_enabled {
            return Self::default();
        }
        let profile = cfg
            .active_profile_id
            .as_ref()
            .and_then(|id| cfg.profiles.iter().find(|p| &p.id == id));
        let correction = output
            .and_then(|id| cfg.headphone_eq.get(id))
            .filter(|c| c.enabled);
        Self {
            preset: profile.and_then(|p| p.eq_apo_preset.clone()),
            bands: profile.map(|p| p.eq_bands.clone()).unwrap_or_default(),
            auto_preamp: profile.is_none_or(|p| p.eq_auto_preamp),
            correction: correction.filter(|_| !before).cloned(),
            before: before && correction.is_some(),
        }
    }
}

fn prepare(
    store: &mut ProfileStore,
    output: Option<&str>,
    change: Change,
    mut before: bool,
) -> Result<Plan, String> {
    let previous = change.persists().then(|| store.config.clone());
    if let Err(e) = change.apply(store, output, &mut before) {
        if let Some(cfg) = previous {
            store.config = cfg;
        }
        return Err(e);
    }
    Ok(Plan::from_config(&store.config, output, before))
}

fn write_and_probe(revision: u64, output: Option<String>, plan: Plan, write: bool) -> EqApoStatus {
    write_and_probe_in(&eq_apo::default_eq_apo_dir(), revision, output, plan, write)
}

fn write_and_probe_in(dir: &std::path::Path, revision: u64, output: Option<String>, plan: Plan, write: bool) -> EqApoStatus {
    let probe = || eq_apo::probe_eq_apo_dir_for_device(dir, output.as_deref());
    let present = if write { dir.join("config.txt").try_exists() } else { Ok(false) };
    let mut status = if let Err(error) = &present {
        let mut status = probe();
        status.error = Some(format!("Cannot verify Equalizer APO config: {error}"));
        status
    } else if matches!(present, Ok(true)) {
        match eq_apo::apply_profile_if_latest(
            revision,
            dir,
            plan.preset.as_deref(),
            &plan.bands,
            plan.auto_preamp,
            output.as_deref(),
            plan.correction.as_ref(),
        ) {
            Ok(Some(s)) => s,
            Ok(None) => {
                let mut status = probe();
                status.error = Some("Equalizer APO update superseded; retry".into());
                status
            },
            Err(e) => {
                tracing::warn!("Equalizer APO write failed: {e}");
                let mut s = probe();
                s.error = Some(e);
                s
            }
        }
    } else {
        probe()
    };
    status.output_id = output;
    status.revision = revision;
    status.before = plan.before;
    status
}

/// A completed reset means an exact readback or a positively absent config,
/// not simply a successful probe. Keep the existing owner on any failure.
fn reset_legacy_file(revision: u64, output: Option<&str>, plan: &Plan, dir: &std::path::Path) -> Result<EqApoStatus, String> {
    let present = dir.join("config.txt").try_exists().map_err(|e| format!("Cannot verify Equalizer APO config: {e}"))?;
    if !present {
        eq_apo::ensure_current_generation(revision)?;
        let status = eq_apo::probe_eq_apo_dir_for_device(dir, output);
        if status.installed || !matches!(dir.join("config.txt").try_exists(), Ok(false)) {
            return Err("Equalizer APO configuration appeared during reset; retry".into());
        }
        eq_apo::ensure_current_generation(revision)?;
        return Ok(status);
    }
    eq_apo::apply_legacy_reset(eq_apo::CorrectionTransaction {
        generation: revision, config_dir: dir, preset_rel: plan.preset.as_deref(),
        bands: &plan.bands, auto_preamp: plan.auto_preamp, active_output_id: output,
        correction: plan.correction.as_ref(), require_attached: false,
    })
}

fn finish_legacy_reset(runtime: &mut Runtime, status: &mut EqApoStatus, error: Option<String>) -> Result<(), String> {
    if let Some(error) = error {
        runtime.legacy_reset_pending = true;
        status.before = status.output_id.is_some() && status.output_id == runtime.before_for;
        status.error = Some(error.clone());
        runtime.write_error = Some(error.clone());
        Err(error)
    } else {
        runtime.legacy_reset_pending = false;
        runtime.before_for = None;
        runtime.write_error = None;
        status.before = false;
        Ok(())
    }
}

/// Read the current store *after* any asynchronous device lookup. A delayed hotkey,
/// scene or tray task must never write a profile captured before a later edit.
pub(crate) async fn run(
    app: &AppHandle,
    st: &InnerAppState,
    change: Change,
) -> Result<EqApoStatus, String> {
    let mut runtime = st.eq.lock().await;
    if crate::shutdown_started() && !matches!(change, Change::ResetComparison) {
        return Err("FlowMix is closing".into());
    }
    // The old entry points must never produce a Device: all overlay while
    // independent mode is selected, including background resyncs and shutdown.
    let (scope, enabled) = {
        let store = st.store.lock();
        (store.config.eq_scope, store.config.eq_apo_enabled)
    };
    // A strict mode transition can be indeterminate while saved scope is
    // still legacy. Never let a subsequent legacy sync overwrite that file.
    let disputed = runtime.independent.blocked_error().map(str::to_owned);
    if scope == crate::output_eq::EqScope::PerOutput || disputed.is_some() {
        let operation = match change {
            Change::Probe => independent::Operation::Probe,
            Change::Sync => independent::Operation::Sync,
            Change::ResetComparison => independent::Operation::ResetComparison,
            _ => return Err(disputed.unwrap_or_else(|| "independent_eq_requires_device".into())),
        };
        let status = independent::execute(app, st, &mut runtime.independent, operation).await?;
        let legacy = {
            let _store = st.store.lock();
            status.legacy_status()
        };
        let _ = app.emit("eq://status", &legacy);
        return Ok(legacy);
    }
    let change = change.for_sync_state(enabled,
        runtime.before_for.is_some() || runtime.legacy_reset_pending);
    let strict_reset = matches!(&change, Change::ResetComparison)
        || (runtime.legacy_reset_pending && matches!(&change, Change::Sync));
    if runtime.legacy_reset_pending && !strict_reset && !matches!(&change, Change::Probe) {
        return Err("Equalizer APO comparison restoration pending; recheck EQ before editing".into());
    }
    if strict_reset {
        runtime.legacy_reset_pending = true;
        if let Some(error) = runtime.write_error.as_ref().filter(|e| e.contains(eq_apo::EQ_STATE_UNCONFIRMED)) {
            return Err(error.clone());
        }
        // The current default may disappear while an A/B comparison is owned.
        // Restore its exact saved device GUID instead of dropping the correction
        // merely because the device is disconnected; receipt remains file-only.
        let output = st.audio.default_output().await?.or_else(|| runtime.before_for.clone());
        let (revision, plan) = {
            let store = st.store.lock();
            (eq_apo::next_write_generation(), Plan::from_config(&store.config, output.as_deref(), false))
        };
        let (mut status, error) = tokio::task::spawn_blocking(move || {
            let dir = eq_apo::default_eq_apo_dir();
            let (mut status, error) = match reset_legacy_file(revision, output.as_deref(), &plan, &dir) {
                Ok(status) => (status, None),
                Err(error) => (eq_apo::probe_eq_apo_dir_for_device(&dir, output.as_deref()), Some(error)),
            };
            status.output_id = output;
            status.revision = revision;
            (status, error)
        }).await.map_err(|e| e.to_string())?;
        let completed = finish_legacy_reset(&mut runtime, &mut status, error);
        let _ = app.emit("eq://status", &status);
        completed?;
        return Ok(status);
    }
    let output = st.audio.default_output().await?;
    let was_before = !runtime.legacy_reset_pending && output.is_some() && runtime.before_for == output;
    if matches!(&change, Change::Master(false)) {
        let store = st.store.clone();
        let (mut status, failure) = tokio::task::spawn_blocking(move || {
            let mut store = store.lock();
            let mut proposed = store.config.clone();
            proposed.eq_apo_enabled = false;
            let dir = eq_apo::default_eq_apo_dir();
            match independent::commit_legacy_disable(&mut store, proposed, &dir, output.as_deref()) {
                Ok(status) => (status, None),
                Err(error) => {
                    let mut status = eq_apo::probe_eq_apo_dir_for_device(&dir, output.as_deref());
                    status.output_id = output;
                    status.revision = eq_apo::next_write_generation();
                    status.before = was_before;
                    (status, Some(error))
                }
            }
        }).await.map_err(|e| e.to_string())?;
        if let Some(error) = failure {
            let error = runtime.independent.record_failure(error);
            runtime.write_error = Some(error.clone());
            status.error = Some(error.clone());
            let _ = app.emit("eq://status", &status);
            return Err(error);
        }
        runtime.before_for = None;
        runtime.write_error.clone_from(&status.error);
        let _ = app.emit("eq://status", &status);
        return Ok(status);
    }
    // Explicit, infrequent correction edits use one transaction, including the settings
    // save. Holding the store only during this blocking job prevents another config edit
    // from committing an unverified correction. Audio and shared-config workers are separate.
    if matches!(&change, Change::Headphones(_, HeadphoneAction::Apply { .. } |
        HeadphoneAction::Enable { .. } | HeadphoneAction::Forget | HeadphoneAction::Compare { .. })) {
        let Change::Headphones(id, action) = change else { unreachable!() };
        let comparing = matches!(action, HeadphoneAction::Compare { .. });
        let store = st.store.clone();
        let (status, error) = tokio::task::spawn_blocking(move || {
            let mut store = store.lock();
            let mut proposed = store.config.clone();
            let mut before = was_before;
            apply_headphone(&mut proposed, output.as_deref(), id, action, &mut before)?;
            let plan = Plan::from_config(&proposed, output.as_deref(), before);
            let revision = eq_apo::next_write_generation();
            let dir = eq_apo::default_eq_apo_dir();
            let outcome = eq_apo::apply_correction_transaction(
                eq_apo::CorrectionTransaction {
                    generation: revision, config_dir: &dir, preset_rel: plan.preset.as_deref(),
                    bands: &plan.bands, auto_preamp: plan.auto_preamp, active_output_id: output.as_deref(),
                    correction: plan.correction.as_ref(), require_attached: comparing || plan.correction.is_some(),
                },
                || {
                    if comparing { return Ok(()); } // Before/After is temporary
                    let old = std::mem::replace(&mut store.config, proposed);
                    if let Err(e) = store.save() {
                        store.config = old;
                        return Err(e);
                    }
                    Ok(())
                },
            );
            let (mut status, error) = match outcome {
                Ok(status) => (status, None),
                Err(e) => {
                    tracing::warn!("AutoEq transaction failed: {e}");
                    let mut status = eq_apo::probe_eq_apo_dir_for_device(&dir, output.as_deref());
                    status.error = Some(e.clone());
                    (status, Some(e))
                }
            };
            status.output_id = output;
            status.revision = revision;
            status.before = if error.is_some() { was_before } else { plan.before };
            Ok::<_, String>((status, error))
        }).await.map_err(|e| e.to_string())??;
        runtime.write_error.clone_from(&status.error);
        runtime.before_for = status.output_id.clone().filter(|_| status.before);
        let _ = app.emit("eq://status", &status);
        return match error { Some(e) => Err(e), None => Ok(status) };
    }
    let write = change.writes_legacy_plan();
    let (revision, plan) = {
        let mut store = st.store.lock();
        let plan = prepare(&mut store, output.as_deref(), change, was_before)?;
        (eq_apo::next_write_generation(), plan)
    };
    let mut status =
        tokio::task::spawn_blocking(move || write_and_probe(revision, output, plan, write))
            .await
            .map_err(|e| e.to_string())?;
    if write {
        runtime.write_error.clone_from(&status.error);
    } else if status.installed && status.error.is_none() {
        status.error.clone_from(&runtime.write_error);
    }
    // A read-only probe never changes the owner. A failed write that would
    // end the prior comparison schedules a strict After retry instead.
    if write && status.error.is_none() {
        runtime.before_for = status.output_id.clone().filter(|_| status.before);
    } else if write && runtime.before_for.is_some() && !status.before {
        runtime.legacy_reset_pending = true;
        status.before = status.output_id.is_some() && status.output_id == runtime.before_for;
    }
    if runtime.legacy_reset_pending && status.error.is_none() {
        status.error = Some("Equalizer APO comparison restoration pending; recheck EQ".into());
    }
    let _ = app.emit("eq://status", &status);
    Ok(status)
}

pub(crate) async fn edit(
    app: &AppHandle,
    st: &InnerAppState,
    change: Change,
) -> Result<(AppConfig, EqApoStatus), String> {
    let status = run(app, st, change).await?;
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok((cfg, status))
}

pub(crate) async fn output_status(
    app: &AppHandle,
    st: &InnerAppState,
    resync: bool,
) -> Result<OutputEqStatus, String> {
    let mut runtime = st.eq.lock().await;
    if crate::shutdown_started() {
        return Err("FlowMix is closing".into());
    }
    let operation = if resync { independent::Operation::Sync } else { independent::Operation::Probe };
    independent::execute(app, st, &mut runtime.independent, operation).await
}

pub(crate) async fn edit_independent(
    app: &AppHandle,
    st: &InnerAppState,
    mutation: IndependentMutation,
) -> Result<(AppConfig, OutputEqStatus), String> {
    let mut runtime = st.eq.lock().await;
    if crate::shutdown_started() {
        return Err("FlowMix is closing".into());
    }
    if runtime.legacy_reset_pending {
        return Err("Equalizer APO comparison restoration pending; recheck EQ before changing scope".into());
    }
    let status = independent::execute(
        app, st, &mut runtime.independent, independent::Operation::Mutate(mutation),
    ).await?;
    // A successful explicit mode transition replaced the complete APO
    // block; legacy A/B can no longer be in force.
    runtime.before_for = None;
    // Keep other EQ edits serialized through the config/status response.
    let cfg = st.sync_shared_config();
    let _ = app.emit("config://updated", &cfg);
    Ok((cfg, status))
}

pub(crate) async fn import_config(
    app: &AppHandle,
    st: &InnerAppState,
    raw_json: String,
) -> Result<AppConfig, String> {
    let mut runtime = st.eq.lock().await;
    if crate::shutdown_started() {
        return Err("FlowMix is closing".into());
    }
    if runtime.legacy_reset_pending {
        return Err("Equalizer APO comparison restoration pending; recheck EQ before importing settings".into());
    }
    let cfg = independent::import_config(app, st, &mut runtime.independent, raw_json).await?;
    if cfg.eq_scope == crate::output_eq::EqScope::PerOutput || !cfg.eq_apo_enabled {
        runtime.before_for = None;
    }
    if !cfg.eq_apo_enabled {
        runtime.write_error = None;
    }
    Ok(cfg)
}

pub(crate) async fn sync(app: &AppHandle) {
    if let Some(st) = app.try_state::<AppState>().and_then(|s| s.try_get()) {
        if let Err(e) = run(app, &st, Change::Sync).await {
            tracing::warn!("EQ synchronization failed: {e}");
        }
    }
}

pub(crate) fn output_changed(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { sync(&app).await });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{autoeq::import_parametric_eq_file, profiles::parse_config};
    const A: &str = "{0.0.0.00000000}.{11111111-1111-1111-1111-111111111111}";
    const B: &str = "{0.0.0.00000000}.{22222222-2222-2222-2222-222222222222}";

    fn correction() -> HeadphoneCorrection {
        import_parametric_eq_file(
            "Preamp: -3 dB\nFilter 1: ON PK Fc 1500 Hz Gain -6 dB Q 0.80".into(),
            "Test.txt".into(),
        )
        .unwrap()
    }

    #[test]
    fn disabled_background_is_not_an_explicit_master_off() {
        let _generation_guard = eq_apo::generation_test_guard();
        let dir = std::env::temp_dir().join(format!("flowmix-disabled-sync-{}-{}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("config.txt");
        std::fs::write(dir.join("night.txt"), "# fixture").unwrap();
        let user = "\u{feff}# pre-existing user configuration\r\n";
        std::fs::write(&file, user).unwrap();
        let apply = |change: Change, enabled, preset: Option<&str>| {
            let change = change.for_sync_state(enabled, false);
            let revision = eq_apo::next_write_generation();
            let plan = Plan { preset: preset.map(str::to_owned), ..Plan::default() };
            let status = write_and_probe_in(&dir, revision, None, plan, change.writes_legacy_plan());
            assert!(status.error.is_none(), "{:?}", status.error);
        };
        // Same user explicitly enables a preset; a fresh disabled observer
        // must not erase that result on startup, endpoint changes or idle reset.
        apply(Change::Master(true), false, Some("night.txt"));
        let mine = std::fs::read(&file).unwrap();
        assert_ne!(mine, user.as_bytes());
        // Non-default timestamp detects replacing the file with identical bytes too.
        let stamped = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1577836800);
        std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_modified(stamped).unwrap();
        for change in [Change::Sync, Change::Sync, Change::ResetComparison] {
            apply(change, false, None);
            assert_eq!(std::fs::read(&file).unwrap(), mine);
            assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), stamped);
        }
        // An enabled owner's restart can still reconcile its saved plan,
        // and a deliberate disable may still remove its own block.
        assert!(matches!(Change::Sync.for_sync_state(true, false), Change::Sync));
        assert!(matches!(Change::ResetComparison.for_sync_state(false, true), Change::ResetComparison));
        std::fs::write(dir.join("day.txt"), "# second fixture").unwrap();
        apply(Change::Sync, true, Some("day.txt"));
        assert!(std::fs::read_to_string(&file).unwrap().contains("Include: day.txt"));
        apply(Change::Master(false), true, None);
        assert_eq!(std::fs::read(&file).unwrap(), user.as_bytes());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_reset_error_retains_exact_owner_and_after_retry() {
        let mut runtime = Runtime { before_for: Some(A.into()), ..Default::default() };
        let mut status = EqApoStatus { output_id: Some(A.into()), ..Default::default() };
        assert!(finish_legacy_reset(&mut runtime, &mut status, Some("read-only mock".into())).is_err());
        assert!(runtime.has_comparison() && runtime.legacy_reset_pending && status.before);
        assert_eq!(runtime.before_for.as_deref(), Some(A));
        assert_eq!(status.error.as_deref(), Some("read-only mock"));
        status.output_id = Some(B.into());
        assert!(finish_legacy_reset(&mut runtime, &mut status, Some("superseded".into())).is_err());
        assert!(!status.before); // Never attribute another device's comparison to B.
        assert_eq!(runtime.before_for.as_deref(), Some(A));
        status.error = None;
        finish_legacy_reset(&mut runtime, &mut status, None).unwrap();
        assert!(!runtime.has_comparison() && !status.before);
    }

    #[test]
    fn layers_follow_actual_device_and_master_bypass() {
        let mut cfg = AppConfig {
            eq_apo_enabled: true,
            ..Default::default()
        };
        cfg.profiles[0].eq_bands = vec![correction().bands[0].clone(); 6];
        cfg.profiles[0].eq_auto_preamp = false;
        cfg.profiles[0].output_device_id = Some(B.into());
        cfg.headphone_eq.insert(A.into(), correction());
        for (id, before, active) in [
            (Some(A), false, true),
            (Some(A), true, false),
            (Some(B), false, false),
            (None, false, false),
        ] {
            let plan = Plan::from_config(&cfg, id, before);
            assert_eq!(plan.bands.len(), 6);
            assert!(!plan.auto_preamp);
            assert_eq!(plan.correction.is_some(), active);
            assert_eq!(plan.before, before);
        }
        cfg.active_profile_id = Some(cfg.profiles[1].id.clone());
        let plan = Plan::from_config(&cfg, Some(A), false);
        assert!(plan.bands.is_empty() && plan.correction.is_some());
        cfg.eq_apo_enabled = false;
        let plan = Plan::from_config(&cfg, Some(A), false);
        assert!(plan.bands.is_empty() && plan.correction.is_none() && !plan.before);
    }

    #[test]
    fn bad_correction_never_discards_other_devices_or_profiles() {
        let (old, dropped) = parse_config(r#"{"language":"ru","eq_apo_enabled":true}"#).unwrap();
        assert!(old.headphone_eq.is_empty() && old.autoeq_dismissed.is_empty());
        assert_eq!(dropped, 0);
        let mut raw = serde_json::to_value(old).unwrap();
        raw["headphone_eq"][A] = serde_json::to_value(correction()).unwrap();
        raw["headphone_eq"][B] = serde_json::to_value(correction()).unwrap();
        raw["headphone_eq"][B]["bands"][0]["q"] = 0.into();
        let (cfg, dropped) = parse_config(&raw.to_string()).unwrap();
        assert_eq!(dropped, 1);
        assert_eq!(cfg.language, "ru");
        assert!(cfg.eq_apo_enabled && cfg.headphone_eq.contains_key(A));
        assert!(!cfg.headphone_eq.contains_key(B));
        assert_eq!(cfg.profiles.len(), 3);
    }

    #[test]
    fn compare_is_temporary_and_sharing_excludes_bindings() {
        let path = std::env::temp_dir().join(format!("flowmix-correction-{}", std::process::id()));
        let mut store = ProfileStore::load_or_default(path.clone());
        store.config.eq_apo_enabled = true;
        let change = |action| Change::Headphones(A.into(), action);
        let apply = || {
            change(HeadphoneAction::Apply {
                correction: correction(),
            })
        };
        assert!(prepare(&mut store, Some(B), apply(), false).is_err());
        assert!(store.config.headphone_eq.is_empty());
        prepare(&mut store, Some(A), apply(), false).unwrap();
        let before = prepare(
            &mut store,
            Some(A),
            change(HeadphoneAction::Compare { before: true }),
            false,
        )
        .unwrap();
        assert!(before.before && before.correction.is_none());
        let exported = store.export_json().unwrap();
        assert!(exported.contains(A) && !exported.contains("before_for"));
        assert!(!store.export_single_profile("gaming").unwrap().contains(A));
        let mut store = ProfileStore::load_or_default(path.clone());
        assert!(Plan::from_config(&store.config, Some(A), false)
            .correction
            .is_some());
        prepare(
            &mut store,
            Some(A),
            change(HeadphoneAction::Enable { enabled: false }),
            true,
        )
        .unwrap();
        assert!(
            !ProfileStore::load_or_default(path.clone())
                .config
                .headphone_eq[A]
                .enabled
        );
        prepare(&mut store, Some(A), change(HeadphoneAction::Dismiss), false).unwrap();
        prepare(&mut store, Some(A), change(HeadphoneAction::Forget), false).unwrap();
        assert!(store.config.headphone_eq.is_empty());
        assert_eq!(store.config.autoeq_dismissed, vec![A]);
        store.import_json(&exported).unwrap();
        assert!(store.config.headphone_eq[A].enabled);
        // Use a directory as the target to simulate a settings write failure.
        store.path = path.clone();
        assert!(prepare(&mut store, Some(A), change(HeadphoneAction::Forget), false).is_err());
        assert!(store.config.headphone_eq.contains_key(A));
        let _ = std::fs::remove_file(path.with_extension("json.tmp"));
        let _ = std::fs::remove_dir_all(path);
    }
}
