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

#[derive(Default)]
pub(crate) struct Runtime {
    pub(crate) before_for: Option<String>,
    write_error: Option<String>,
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
    let dir = eq_apo::default_eq_apo_dir();
    let probe = || eq_apo::probe_eq_apo_dir_for_device(&dir, output.as_deref());
    let mut status = if write && dir.join("config.txt").exists() {
        match eq_apo::apply_profile_if_latest(
            revision,
            &dir,
            plan.preset.as_deref(),
            &plan.bands,
            plan.auto_preamp,
            output.as_deref(),
            plan.correction.as_ref(),
        ) {
            Ok(Some(s)) => s,
            Ok(None) => probe(),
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
    let output = st.audio.default_output().await?;
    let was_before = output.is_some() && runtime.before_for == output;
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
    let write = !matches!(
        change,
        Change::Probe | Change::Headphones(_, HeadphoneAction::Dismiss)
    );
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
    runtime.before_for = status.output_id.clone().filter(|_| status.before);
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
