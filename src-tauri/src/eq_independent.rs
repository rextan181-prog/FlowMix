//! Independent EQ coordinator. All audible operations serialize behind the
//! existing EQ mutex and atomically replace the complete managed APO plan.
use super::{HeadphoneAction, Plan};
use crate::{
    eq_apo,
    models::{AppConfig, AudioSnapshot, DeviceFlow, EqApoStatus},
    output_eq::{self, EqScope, OutputEq, OutputEqMigration},
    profiles::ProfileStore,
    InnerAppState,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tauri::{AppHandle, Emitter};

#[derive(Default, Clone)]
pub(super) struct Runtime {
    revision: u64,
    signature: Option<String>,
    context: Option<(EqScope, Option<String>, bool)>,
    pub(super) before: BTreeSet<String>,
    pub(super) restore_pending: bool,
    reset_pending: bool,
    indeterminate_error: Option<String>,
}

impl Runtime {
    pub(super) fn blocked_error(&self) -> Option<&str> {
        self.indeterminate_error.as_deref()
    }

    fn write_gate(&self) -> Result<(), String> {
        self.blocked_error().map_or(Ok(()), |error| Err(error.to_owned()))
    }

    pub(super) fn record_failure(&mut self, error: String) -> String {
        if let Some(blocked) = &self.indeterminate_error {
            return blocked.clone();
        }
        // Only the writer's explicit post-replacement or failed-rollback
        // marker latches this guard; normal pre-swap refusal remains retryable.
        if error.contains(eq_apo::EQ_STATE_UNCONFIRMED) {
            let blocked = format!(
                "{error} FlowMix will not write EQ again during this session. Close external EQ editors, review config.txt and the retained recovery files, resolve the conflict, then explicitly restart FlowMix."
            );
            self.restore_pending = true;
            self.revision = self.revision.saturating_add(1);
            tracing::error!("{blocked}");
            self.indeterminate_error = Some(blocked.clone());
            blocked
        } else {
            error
        }
    }

    fn observe(&mut self, cfg: &AppConfig) {
        let context = (cfg.eq_scope, cfg.active_profile_id.clone(), cfg.eq_apo_enabled);
        if self.context.as_ref() != Some(&context) {
            self.restore_pending |= !self.before.is_empty();
            self.before.clear();
            self.context = Some(context);
        }
        // Stable fingerprint of all EQ-relevant settings, including other scenes
        // offered by the migration UI. HashMap iteration order is not identity.
        let profiles: Vec<_> = cfg.profiles.iter().map(|p| (
            &p.id, &p.eq_bands, p.eq_auto_preamp, &p.eq_apo_preset, &p.output_eq,
        )).collect();
        let corrections: BTreeMap<_, _> = cfg.headphone_eq.iter().collect();
        let signature = serde_json::to_string(&(
            cfg.eq_scope, &cfg.active_profile_id, cfg.eq_apo_enabled,
            profiles, corrections, &cfg.output_eq_corrections,
        )).unwrap_or_default();
        if self.signature.as_ref() != Some(&signature) {
            self.signature = Some(signature);
            self.revision = self.revision.saturating_add(1);
        }
    }

    fn accepted(&mut self, cfg: &AppConfig, before: BTreeSet<String>, restoration_verified: bool) {
        let prior = self.revision;
        self.observe(cfg);
        if self.revision == prior {
            self.revision = self.revision.saturating_add(1);
        }
        self.before = before;
        // A metadata-only save is not evidence that an earlier failed restoration was repaired.
        if restoration_verified && self.indeterminate_error.is_none() {
            self.restore_pending = false;
            if self.before.is_empty() { self.reset_pending = false; }
        }
    }

    fn sync_selection(&self, explicit_reset: bool) -> (bool, BTreeSet<String>) {
        let reset = explicit_reset || self.reset_pending || (self.restore_pending && self.before.is_empty());
        (reset, if reset { BTreeSet::new() } else { self.before.clone() })
    }

    fn finish_sync(
        &mut self,
        cfg: &AppConfig,
        before: BTreeSet<String>,
        reset: bool,
        result: Result<(), String>,
    ) -> Result<(), String> {
        match result {
            Ok(()) => {
                if self.before != before {
                    self.accepted(cfg, before, true);
                } else if self.indeterminate_error.is_none() {
                    self.restore_pending = false;
                    if reset { self.reset_pending = false; }
                }
                Ok(())
            }
            Err(error) => {
                self.reset_pending |= reset;
                self.restore_pending |= reset || !self.before.is_empty();
                Err(error)
            }
        }
    }
}

pub(crate) enum Mutation {
    Scope {
        scope: EqScope,
        migration: OutputEqMigration,
        expected_revision: u64,
    },
    Manual {
        profile_id: String,
        device_id: String,
        value: OutputEq,
        expected_revision: u64,
    },
    Correction {
        profile_id: String,
        device_id: String,
        action: HeadphoneAction,
        expected_revision: u64,
    },
    Master {
        profile_id: String,
        enabled: bool,
        expected_revision: u64,
    },
}

impl Mutation {
    fn revision(&self) -> u64 {
        match self {
            Self::Scope { expected_revision, .. } | Self::Manual { expected_revision, .. }
            | Self::Correction { expected_revision, .. } | Self::Master { expected_revision, .. } => *expected_revision,
        }
    }

    fn profile_id(&self) -> Option<&str> {
        match self {
            Self::Scope { .. } => None,
            Self::Manual { profile_id, .. } | Self::Correction { profile_id, .. }
            | Self::Master { profile_id, .. } => Some(profile_id),
        }
    }
}

pub(super) enum Operation {
    Probe,
    Sync,
    ResetComparison,
    Mutate(Mutation),
}

impl Operation {
    fn for_sync_state(self, enabled: bool, restoring_comparison: bool) -> Self {
        match self {
            Self::Sync | Self::ResetComparison if !enabled && !restoring_comparison => Self::Probe,
            other => other,
        }
    }

    fn requires_success(&self) -> bool {
        matches!(self, Self::Mutate(_) | Self::ResetComparison)
    }
}

/// Ordinary observation/synchronization publishes an unconfirmed status
/// without interrupting unrelated profile routes. Explicit operations and
/// shutdown restoration must fail visibly so recovery ownership is retained.
fn finish_operation(requires_success: bool, failure: Option<String>) -> Result<(), String> {
    if let Some(error) = failure {
        if requires_success {
            return Err(error);
        }
        if !error.contains(eq_apo::EQ_STATE_UNCONFIRMED) {
            tracing::warn!("Independent EQ synchronization unconfirmed: {error}");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct DeviceEqStatus {
    pub device_id: String,
    pub name: Option<String>,
    pub available: bool,
    pub apo_attached: Option<bool>,
    pub manual_enabled: bool,
    pub correction_saved: bool,
    pub correction_enabled: bool,
    pub before: bool,
    pub manual_written: bool,
    pub correction_written: bool,
    pub preamp_db: Option<f32>,
    pub pending: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct OutputEqStatus {
    pub revision: u64,
    pub scope: EqScope,
    pub profile_id: Option<String>,
    pub default_output_id: Option<String>,
    pub enabled: bool,
    pub installed: bool,
    pub writable: bool,
    pub config_path: String,
    pub file_verified: bool,
    pub error: Option<String>,
    pub outputs: BTreeMap<String, DeviceEqStatus>,
}

impl OutputEqStatus {
    /// Compatibility for legacy status polling and shared lifecycle callers.
    /// No legacy Include is offered and no global EQ is ever written here.
    pub(super) fn legacy_status(&self) -> EqApoStatus {
        let row = self.default_output_id.as_deref()
            .and_then(output_eq::canonical_output_id)
            .and_then(|id| self.outputs.get(&id));
        EqApoStatus {
            installed: self.installed,
            writable: self.writable,
            config_path: self.config_path.clone(),
            active_device_apo_enabled: row.and_then(|r| r.apo_attached),
            output_id: self.default_output_id.clone(),
            before: row.is_some_and(|r| r.before),
            preamp_db: row.and_then(|r| r.preamp_db),
            correction_written: row.is_some_and(|r| r.correction_written),
            error: self.error.clone(),
            revision: eq_apo::next_write_generation(),
            ..Default::default()
        }
    }
}

struct Inventory {
    outputs: BTreeMap<String, String>,
    active_profile_id: Option<String>,
    default_output_id: Option<String>,
}

impl Inventory {
    fn from_snapshot(snap: AudioSnapshot) -> Self {
        let mut outputs = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for device in snap.outputs {
            if device.flow != DeviceFlow::Render { continue; }
            let Some(id) = output_eq::canonical_output_id(&device.id) else { continue; };
            if seen.insert(id.clone()) {
                outputs.insert(id, device.name);
            } else {
                // Ambiguous inventory is not authority for an audible edit.
                outputs.remove(&id);
            }
        }
        Self { outputs, active_profile_id: snap.active_profile_id, default_output_id: snap.default_output_id }
    }

    fn require_target(
        &self,
        id: &str,
        attached: impl Fn(&str) -> Option<bool>,
    ) -> Result<String, String> {
        let id = output_eq::canonical_output_id(id).ok_or("invalid_output")?;
        if !self.outputs.contains_key(&id) { return Err("output_unavailable".into()); }
        if attached(&id) != Some(true) { return Err("eq_output_attachment_unconfirmed".into()); }
        Ok(id)
    }
}

struct Proposal {
    config: AppConfig,
    before: BTreeSet<String>,
    persist: bool,
    write: bool,
    required_attachments: BTreeSet<String>,
}

fn check_mutation(cfg: &AppConfig, runtime: &Runtime, inventory: &Inventory, mutation: &Mutation) -> Result<(), String> {
    if runtime.reset_pending {
        return Err("Equalizer APO comparison restoration pending; recheck EQ before editing".into());
    }
    if runtime.revision != mutation.revision() {
        return Err("eq_revision_changed".into());
    }
    if inventory.active_profile_id != cfg.active_profile_id {
        return Err("eq_profile_pending".into());
    }
    if mutation.profile_id().is_some_and(|id| cfg.active_profile_id.as_deref() != Some(id)) {
        return Err("eq_profile_changed".into());
    }
    if !matches!(mutation, Mutation::Scope { .. }) && cfg.eq_scope != EqScope::PerOutput {
        return Err("eq_scope_changed".into());
    }
    Ok(())
}

fn prepare_mutation(
    cfg: &AppConfig,
    runtime: &Runtime,
    inventory: &Inventory,
    mutation: Mutation,
    attached: impl Fn(&str) -> Option<bool>,
) -> Result<Proposal, String> {
    check_mutation(cfg, runtime, inventory, &mutation)?;
    let mut next = cfg.clone();
    let mut before = runtime.before.clone();
    let mut persist = true;
    let mut write = true;
    let mut required_attachments = BTreeSet::new();
    match mutation {
        Mutation::Scope { scope, migration, .. } => {
            if scope == cfg.eq_scope { return Err("eq_scope_changed".into()); }
            before.clear();
            match scope {
                EqScope::PerOutput => {
                    for id in migration.copy_manual.iter().flat_map(|c| &c.output_ids)
                        .chain(&migration.activate_corrections)
                    {
                        required_attachments.insert(inventory.require_target(id, &attached)?);
                    }
                    let ids = inventory.outputs.keys().cloned().collect::<Vec<_>>();
                    output_eq::enter_per_output(&mut next, &migration, &ids)?;
                    // Already explicitly saved exact GUID choices are retained,
                    // including offline devices. No new target is inferred or
                    // silently rebound; the status exposes pending attachment.
                }
                EqScope::LegacyGlobal => {
                    if !migration.copy_manual.is_empty() || !migration.activate_corrections.is_empty() {
                        return Err("invalid_output_eq_selection".into());
                    }
                    output_eq::return_to_legacy(&mut next);
                }
            }
        }
        Mutation::Manual { profile_id, device_id, value, .. } => {
            let id = output_eq::canonical_output_id(&device_id).ok_or("invalid_output")?;
            let old = cfg.profiles.iter().find(|p| p.id == profile_id)
                .and_then(|p| p.output_eq.get(&id));
            // An offline bypass of an existing device is harmless, but an
            // offline edit (including different bands hidden in a bypass) is not.
            let bypass_only = !value.enabled && old.is_some_and(|old| {
                old.auto_preamp == value.auto_preamp
                    && serde_json::to_value(&old.bands).ok() == serde_json::to_value(&value.bands).ok()
            });
            if !bypass_only {
                required_attachments.insert(inventory.require_target(&id, &attached)?);
            }
            output_eq::save_manual(&mut next, &profile_id, &id, value)?;
        }
        Mutation::Correction { device_id, action, .. } => {
            let id = output_eq::canonical_output_id(&device_id).ok_or("invalid_output")?;
            match action {
                HeadphoneAction::Apply { mut correction } => {
                    required_attachments.insert(inventory.require_target(&id, &attached)?);
                    if !cfg.eq_apo_enabled { return Err("correction_off:0".into()); }
                    if !correction.is_valid() { return Err("invalid_correction:0".into()); }
                    // Replace the exact shared preset if one exists, preserving
                    // the legacy flag and key. Do not pick a winner among aliases.
                    let saved = output_eq::correction_for(cfg, &id)?;
                    correction.enabled = saved.is_some_and(|c| c.enabled);
                    let key = cfg.headphone_eq.keys().find(|key|
                        output_eq::canonical_output_id(key).as_deref() == Some(id.as_str())
                    ).cloned().unwrap_or_else(|| id.clone());
                    next.headphone_eq.insert(key, correction);
                    output_eq::set_correction_active(&mut next, &id, true)?;
                    before.remove(&id);
                }
                HeadphoneAction::Enable { enabled: true } => {
                    required_attachments.insert(inventory.require_target(&id, &attached)?);
                    if !cfg.eq_apo_enabled { return Err("correction_off:0".into()); }
                    output_eq::set_correction_active(&mut next, &id, true)?;
                    before.remove(&id);
                }
                HeadphoneAction::Enable { enabled: false } | HeadphoneAction::Forget => {
                    if !next.output_eq_corrections.contains(&id)
                        && output_eq::correction_for(cfg, &id)?.is_none()
                    { return Err("correction_not_found".into()); }
                    // Only independent activation is removed; the shared saved
                    // correction (including legacy state) remains available.
                    output_eq::set_correction_active(&mut next, &id, false)?;
                    before.remove(&id);
                }
                HeadphoneAction::Compare { before: target } => {
                    required_attachments.insert(inventory.require_target(&id, &attached)?);
                    if !cfg.eq_apo_enabled || !cfg.output_eq_corrections.contains(&id)
                        || output_eq::correction_for(cfg, &id)?.is_none()
                    { return Err("correction_off:0".into()); }
                    if target { before.insert(id); } else { before.remove(&id); }
                    persist = false;
                }
                HeadphoneAction::Dismiss => {
                    if !inventory.outputs.contains_key(&id) { return Err("output_unavailable".into()); }
                    if !next.autoeq_dismissed.iter().any(|key|
                        output_eq::canonical_output_id(key).as_deref() == Some(id.as_str())
                    ) {
                        next.autoeq_dismissed.push(id);
                    }
                    write = false;
                }
            }
        }
        Mutation::Master { enabled, .. } => {
            next.eq_apo_enabled = enabled;
            before.clear();
            // Re-enabling the master resumes only previously explicit device
            // choices. An offline device stays pending and cannot affect others.
        }
    }
    Ok(Proposal { config: next, before, persist, write, required_attachments })
}

/// Do not leave an in-memory selection ahead of durable settings on error.
/// The supplied save callback runs only after the writer's exact readback.
fn replace_and_save<S, C>(
    store: &mut S,
    next: C,
    swap: impl Fn(&mut S, C) -> C,
    save: impl FnOnce(&S) -> Result<(), String>,
) -> Result<(), String> {
    let old = swap(store, next);
    if let Err(e) = save(store) {
        swap(store, old);
        return Err(e);
    }
    Ok(())
}

fn save_config(store: &mut ProfileStore, next: AppConfig) -> Result<(), String> {
    replace_and_save(store, next, |s, cfg| std::mem::replace(&mut s.config, cfg), ProfileStore::save)
}

/// A deliberate enabled -> disabled legacy transition must remove the old EQ
/// before publishing new settings. A fresh disabled profile importing another
/// disabled backup has no removal intent: persist preferences without touching APO.
/// Callers serialize with the EQ mutex and hold the profile store lock.
pub(super) fn commit_legacy_disable(
    store: &mut ProfileStore,
    proposed: AppConfig,
    dir: &Path,
    output: Option<&str>,
) -> Result<EqApoStatus, String> {
    if store.config.eq_scope != EqScope::LegacyGlobal || proposed.eq_scope != EqScope::LegacyGlobal
        || proposed.eq_apo_enabled
    {
        return Err("invalid legacy EQ disable transition".into());
    }
    let generation = eq_apo::next_write_generation();
    let file = dir.join("config.txt");
    let mut status = if !store.config.eq_apo_enabled {
        save_config(store, proposed)?;
        eq_apo::probe_eq_apo_dir_for_device(dir, output)
    } else if file.try_exists().map_err(|e| format!("Cannot verify Equalizer APO config: {e}"))? {
        eq_apo::apply_legacy_disable(generation, dir, output, || save_config(store, proposed))?
    } else {
        let status = eq_apo::probe_eq_apo_dir_for_device(dir, output);
        if status.installed || !matches!(file.try_exists(), Ok(false)) {
            return Err("Equalizer APO configuration appeared during disable; retry".into());
        }
        eq_apo::ensure_current_generation(generation)?;
        save_config(store, proposed)?;
        status
    };
    status.output_id = output.map(str::to_owned);
    status.revision = generation;
    Ok(status)
}

// Return whether a legacy import reconciled the APO file transactionally.
fn commit_legacy_import(
    store: &mut ProfileStore,
    proposed: AppConfig,
    dir: &Path,
    output: Option<&str>,
) -> Result<bool, String> {
    if store.config.eq_apo_enabled && !proposed.eq_apo_enabled {
        commit_legacy_disable(store, proposed, dir, output)?;
        Ok(true)
    } else {
        // Disabled -> disabled has no cleanup intent. Enabled legacy
        // imports still resync the selected profile via ResetComparison.
        save_config(store, proposed)?;
        Ok(false)
    }
}

/// The EQ coordinator has already serialized the operation and the settings
/// lock is held. This is the same lock order as legacy correction edits:
/// EQ runtime -> store -> APO write lock -> settings persistence.
/// Never call a second writer or verify_independent_plan from the callback.
fn require_attachments(
    ids: &BTreeSet<String>,
    attached: impl Fn(&str) -> Option<bool>,
) -> Result<(), String> {
    if ids.iter().any(|id| attached(id) != Some(true)) {
        return Err("eq_output_attachment_unconfirmed".into());
    }
    Ok(())
}

fn commit_proposal(
    store: &mut ProfileStore,
    proposal: &Proposal,
    dir: &Path,
    inventory: &Inventory,
) -> Result<(), String> {
    let attached = |id: &str| eq_apo::check_equalizer_apo_device_enabled(Some(id));
    require_attachments(&proposal.required_attachments, attached)?;
    if !proposal.write {
        return if proposal.persist { save_config(store, proposal.config.clone()) } else { Ok(()) };
    }
    if !dir.join("config.txt").try_exists().map_err(|e| format!("eq_apo_config_unavailable: {e}"))? {
        // With no installed config there is no FlowMix block to replace.
        // Preferences can be restored while APO is absent, but no audible
        // activation is confirmed (explicit targeted edits already require attachment).
        if proposal.persist && proposal.required_attachments.is_empty() {
            return save_config(store, proposal.config.clone());
        }
        return Err("eq_apo_config_missing".into());
    }
    let generation = eq_apo::next_write_generation();
    if proposal.config.eq_scope == EqScope::PerOutput {
        let plan = output_eq::independent_plan(&proposal.config, &proposal.before)?;
        eq_apo::apply_independent_transaction(generation, dir, &plan, || {
            // File is now verified. Loss of positive attachment during an
            // explicit activation must roll back before settings are committed.
            require_attachments(&proposal.required_attachments, attached)?;
            if proposal.persist { save_config(store, proposal.config.clone()) } else { Ok(()) }
        })?;
    } else {
        // Explicit return to the legacy scope. Restore the original global
        // bands/Include and legacy-selected correction, not an independent overlay.
        let plan = Plan::from_config(&proposal.config, inventory.default_output_id.as_deref(), false);
        eq_apo::apply_legacy_transition(
            eq_apo::CorrectionTransaction {
                generation,
                config_dir: dir,
                preset_rel: plan.preset.as_deref(),
                bands: &plan.bands,
                auto_preamp: plan.auto_preamp,
                active_output_id: inventory.default_output_id.as_deref(),
                correction: plan.correction.as_ref(),
                require_attached: false,
            },
            || if proposal.persist { save_config(store, proposal.config.clone()) } else { Ok(()) },
        )?;
    }
    Ok(())
}

fn status_for(
    cfg: &AppConfig,
    runtime: &Runtime,
    inventory: &Inventory,
    dir: &Path,
    error: Option<String>,
) -> OutputEqStatus {
    let apo = eq_apo::probe_eq_apo_dir_for_device(dir, None);
    let blocked = runtime.blocked_error();
    let mut error = blocked.map(str::to_owned).or(error).or(apo.error).or_else(|| {
        runtime.reset_pending.then(|| "Equalizer APO comparison restoration pending; recheck EQ".into())
    });
    let plan = if cfg.eq_scope == EqScope::PerOutput {
        match output_eq::independent_plan(cfg, &runtime.before) {
            Ok(plan) => Some(plan),
            Err(e) => { if error.is_none() { error = Some(e); } None }
        }
    } else {
        None
    };
    let receipt = plan.as_ref().and_then(|plan| {
        // Even a coincidental byte match is not proof of recovery after a
        // disputed replacement involving an external writer.
        if !apo.installed || blocked.is_some() { return None; }
        match eq_apo::verify_independent_plan(dir, plan) {
            Ok(receipt) => Some(receipt),
            Err(e) => { if error.is_none() { error = Some(e); } None }
        }
    });
    let profile = cfg.active_profile_id.as_ref()
        .and_then(|id| cfg.profiles.iter().find(|p| &p.id == id));
    let mut ids: BTreeSet<_> = inventory.outputs.keys().cloned().collect();
    if let Some(profile) = profile { ids.extend(profile.output_eq.keys().cloned()); }
    ids.extend(cfg.headphone_eq.keys().filter_map(|id| output_eq::canonical_output_id(id)));
    ids.extend(cfg.output_eq_corrections.iter().cloned());
    let mut outputs = BTreeMap::new();
    for id in ids {
        let available = inventory.outputs.contains_key(&id);
        let apo_attached = if available {
            eq_apo::check_equalizer_apo_device_enabled(Some(&id))
        } else {
            None
        };
        let manual_enabled = profile.and_then(|p| p.output_eq.get(&id)).is_some_and(|m| m.enabled);
        let correction_enabled = cfg.output_eq_corrections.contains(&id);
        let (correction_saved, mut row_error) = match output_eq::correction_for(cfg, &id) {
            Ok(c) => (c.is_some(), None),
            Err(e) => (false, Some(e)),
        };
        if cfg.eq_scope == EqScope::PerOutput
            && plan.as_ref().is_some_and(|p| p.unresolved_corrections.contains(&id))
        {
            row_error.get_or_insert_with(|| "correction_not_found".into());
        }
        let written = receipt.as_ref().and_then(|r| r.outputs.get(&id));
        let wanted = cfg.eq_scope == EqScope::PerOutput && cfg.eq_apo_enabled
            && (manual_enabled || correction_enabled);
        if wanted && available && apo_attached != Some(true) {
            row_error.get_or_insert_with(|| "eq_output_attachment_unconfirmed".into());
        }
        let pending = blocked.is_some() || (wanted && (receipt.is_none() || !available
            || apo_attached != Some(true) || row_error.is_some()));
        outputs.insert(id.clone(), DeviceEqStatus {
            device_id: id.clone(),
            name: inventory.outputs.get(&id).cloned(),
            available,
            apo_attached,
            manual_enabled,
            correction_saved,
            correction_enabled,
            before: runtime.before.contains(&id) && cfg.eq_scope == EqScope::PerOutput,
            manual_written: written.is_some_and(|w| w.manual_written),
            correction_written: written.is_some_and(|w| w.correction_written),
            preamp_db: written.map(|w| w.preamp_db),
            pending,
            error: row_error,
        });
    }
    OutputEqStatus {
        revision: runtime.revision,
        scope: cfg.eq_scope,
        profile_id: cfg.active_profile_id.clone(),
        default_output_id: inventory.default_output_id.clone(),
        enabled: cfg.eq_apo_enabled,
        installed: apo.installed,
        writable: apo.writable,
        config_path: apo.config_path,
        file_verified: receipt.is_some(),
        error,
        outputs,
    }
}

/// A strict writer's initial receipt cannot clear recovery if the final
/// readback was superseded or the path now has unknown availability.
fn reset_readback_confirmed(status: &OutputEqStatus, confirmed_absent: bool) -> bool {
    status.error.is_none() && ((status.installed && status.file_verified) || (!status.installed && confirmed_absent))
}

pub(super) async fn execute(
    app: &AppHandle,
    st: &InnerAppState,
    runtime: &mut Runtime,
    operation: Operation,
) -> Result<OutputEqStatus, String> {
    let requires_success = operation.requires_success();
    let inventory = Inventory::from_snapshot(st.audio.get_snapshot().await?);
    let shared = st.store.clone();
    let previous = runtime.clone();
    let (next_runtime, status, failure) = tokio::task::spawn_blocking(move || {
        let mut state = previous;
        let dir = eq_apo::default_eq_apo_dir();
        let mut store = shared.lock();
        state.observe(&store.config);
        // Both normal background sync and the independent status/resync IPC
        // enter here. Do not prepare an empty write plan for an inactive user.
        let operation = operation.for_sync_state(store.config.eq_apo_enabled,
            !state.before.is_empty() || state.restore_pending || state.reset_pending);
        let (reset_attempt, next_selection) = match &operation {
            Operation::ResetComparison => state.sync_selection(true),
            Operation::Sync => state.sync_selection(false),
            _ => (false, state.before.clone()),
        };
        let prior_before = state.before.clone();
        let result = state.write_gate().and_then(|_| match operation {
            Operation::Probe => Ok(()),
            Operation::Mutate(mutation) => {
                match prepare_mutation(&store.config, &state, &inventory, mutation,
                    |id| eq_apo::check_equalizer_apo_device_enabled(Some(id)))
                {
                    Ok(proposal) => match commit_proposal(&mut store, &proposal, &dir, &inventory) {
                        Ok(()) => {
                            state.accepted(&store.config, proposal.before, proposal.write);
                            Ok(())
                        }
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                }
            }
            Operation::Sync | Operation::ResetComparison => {
                let reset = reset_attempt;
                if store.config.eq_scope != EqScope::PerOutput {
                    Ok(())
                } else if inventory.active_profile_id != store.config.active_profile_id {
                    state.finish_sync(&store.config, BTreeSet::new(), reset, Err("eq_profile_pending".into()))
                } else if matches!(dir.join("config.txt").try_exists(), Ok(false)) {
                    // Confirmed absence means no owned block remains at the
                    // resolved APO configuration path. This clears runtime
                    // comparison recovery, but status still reports the missing
                    // APO configuration and file_verified remains false.
                    state.finish_sync(&store.config, BTreeSet::new(), reset, Ok(()))
                } else {
                    let proposal = Proposal { config: store.config.clone(), before: next_selection, persist: false, write: true,
                        required_attachments: BTreeSet::new() };
                    let result = commit_proposal(&mut store, &proposal, &dir, &inventory);
                    state.finish_sync(&store.config, proposal.before, reset, result)
                }
            }
        });
        let config = store.config.clone();
        drop(store);
        // Verify the exact After plan in the final emitted receipt; do not
        // replace it with a second unguarded probe after accepting success.
        if reset_attempt && result.is_err() {
            state.reset_pending = true;
            state.restore_pending = true;
        }
        let mut failure = result.err().map(|error| state.record_failure(error));
        let mut status = status_for(&config, &state, &inventory, &dir, failure.clone());
        if reset_attempt && failure.is_none() && config.eq_scope == EqScope::PerOutput {
            let absent = matches!(dir.join("config.txt").try_exists(), Ok(false));
            if !reset_readback_confirmed(&status, absent) {
                state.before = prior_before;
                state.reset_pending = true;
                state.restore_pending = true;
                state.revision = state.revision.saturating_add(1);
                let error = status.error.unwrap_or_else(|| "Equalizer APO comparison reset final readback unconfirmed; retry".into());
                failure = Some(state.record_failure(error));
                status = status_for(&config, &state, &inventory, &dir, failure.clone());
            }
        }
        (state, status, failure)
    }).await.map_err(|e| e.to_string())?;
    *runtime = next_runtime;
    let _ = app.emit("eq://output-status", &status);
    finish_operation(requires_success, failure)?;
    Ok(status)
}

/// A full backup can change scope. Retain the old store and audible state if
/// replacing an installed APO block fails; do not persist a new independent
/// scope with the previous global block still present.
pub(super) async fn import_config(
    app: &AppHandle,
    st: &InnerAppState,
    runtime: &mut Runtime,
    raw_json: String,
) -> Result<AppConfig, String> {
    runtime.write_gate()?;
    if runtime.reset_pending { return Err("Equalizer APO comparison restoration pending; recheck EQ before importing settings".into()); }
    let inventory = Inventory::from_snapshot(st.audio.get_snapshot().await?);
    let shared = st.store.clone();
    let previous = runtime.clone();
    let (state, cfg, status, failure) = tokio::task::spawn_blocking(move || {
        let mut state = previous;
        let dir = eq_apo::default_eq_apo_dir();
        let mut store = shared.lock();
        state.observe(&store.config);
        let proposed = store.prepare_import_json(&raw_json)?;
        let non_legacy = store.config.eq_scope != EqScope::LegacyGlobal || proposed.eq_scope != EqScope::LegacyGlobal;
        let result = if !non_legacy {
            commit_legacy_import(&mut store, proposed, &dir, inventory.default_output_id.as_deref())
        } else {
            let proposal = Proposal { config: proposed, before: BTreeSet::new(),
                persist: true, write: true, required_attachments: BTreeSet::new() };
            commit_proposal(&mut store, &proposal, &dir, &inventory).map(|_| true)
        };
        if let Ok(writes_eq) = &result {
            state.accepted(&store.config, BTreeSet::new(), *writes_eq);
        }
        let cfg = store.config.clone();
        drop(store);
        let failure = result.err().map(|error| state.record_failure(error));
        let status = status_for(&cfg, &state, &inventory, &dir, failure.clone());
        Ok::<_, String>((state, cfg, status, failure))
    }).await.map_err(|e| e.to_string())??;
    *runtime = state;
    let _ = app.emit("eq://output-status", &status);
    if let Some(error) = failure { return Err(error); }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EqBandConfig, HeadphoneCorrection};

    fn disable_fixture(label: &str, enabled: bool) -> (std::path::PathBuf, ProfileStore, String) {
        let root = std::env::temp_dir().join(format!("flowmix-legacy-disable-{label}-{}-{}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let dir = root.join("apo");
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = ProfileStore::load_or_default(root.join("settings"));
        store.config.eq_scope = EqScope::LegacyGlobal;
        store.config.eq_apo_enabled = enabled;
        store.save().unwrap();
        let raw = "\u{feff}# user-owned rule\r\n# --- BEGIN FLOWMIX MANAGED EQ ---\r\nDevice: all\r\nChannel: all\r\nPreamp: -3 dB\r\n# --- END FLOWMIX MANAGED EQ ---\r\n".to_owned();
        std::fs::write(dir.join("config.txt"), &raw).unwrap();
        (root, store, raw)
    }

    #[test]
    fn legacy_disabled_import_does_not_acquire_another_users_block() {
        let _generation_guard = eq_apo::generation_test_guard();
        let (root, mut store, raw) = disable_fixture("observer", false);
        let dir = root.join("apo");
        let file = dir.join("config.txt");
        let stamped = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1577836800);
        std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_modified(stamped).unwrap();
        let mut proposed = store.config.clone();
        proposed.language = "ru".into();
        assert!(!commit_legacy_import(&mut store, proposed, &dir, None).unwrap());
        // Repeated master-off in an already disabled profile is also passive.
        let proposed = store.config.clone();
        commit_legacy_disable(&mut store, proposed, &dir, None).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), raw);
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), stamped);
        let loaded = ProfileStore::load_or_default(store.path.parent().unwrap().to_path_buf());
        assert!(!loaded.config.eq_apo_enabled);
        assert_eq!(loaded.config.language, "ru");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_enabled_import_clears_previous_block_before_return() {
        let _generation_guard = eq_apo::generation_test_guard();
        let (root, mut store, _) = disable_fixture("backup", true);
        let dir = root.join("apo");
        let file = dir.join("config.txt");
        let backup = r#"{"eq_apo_enabled":false,"language":"ru"}"#;
        let proposed = store.prepare_import_json(backup).unwrap();
        let written = commit_legacy_import(&mut store, proposed, &dir, None).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "\u{feff}# user-owned rule\r\n");
        assert!(written);
        let loaded = ProfileStore::load_or_default(store.path.parent().unwrap().to_path_buf());
        assert!(!loaded.config.eq_apo_enabled);
        assert_eq!(loaded.config.language, "ru");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_disable_and_import_retain_previous_state_until_verified() {
        let _generation_guard = eq_apo::generation_test_guard();
        use std::os::windows::fs::OpenOptionsExt;
        // Both actual persistence paths: Master(false) and full backup import.
        for import in [false, true] {
            let label = if import { "import" } else { "master" };
            let (root, mut store, raw) = disable_fixture(label, true);
            let dir = root.join("apo");
            let file = dir.join("config.txt");
            let settings = store.path.clone();
            let original_settings = std::fs::read(&settings).unwrap();
            let mut proposed = store.config.clone();
            proposed.eq_apo_enabled = false;
            proposed.language = "ru".into();
            let commit = |store: &mut ProfileStore| {
                if import {
                    commit_legacy_import(store, proposed.clone(), &dir, None).map(|w| assert!(w))
                } else {
                    commit_legacy_disable(store, proposed.clone(), &dir, None).map(|_| ())
                }
            };
            // APO failure: deny writes and atomic replacement with a read handle.
            let denied = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
            let error = commit(&mut store).unwrap_err();
            assert!(!error.contains("Failed to commit config file"), "{error}");
            assert!(store.config.eq_apo_enabled);
            assert_eq!(std::fs::read(&settings).unwrap(), original_settings);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), raw);
            drop(denied);
            // Settings failure AFTER the file changed: exact rollback is mandatory.
            let denied = std::fs::OpenOptions::new().read(true).share_mode(1).open(&settings).unwrap();
            let error = commit(&mut store).unwrap_err();
            // The save callback is reached only after verified APO replacement;
            // this error proves the rollback, not a refusal before the write.
            assert!(error.contains("Failed to commit config file"), "{error}");
            assert!(!error.contains(eq_apo::EQ_STATE_UNCONFIRMED), "{error}");
            assert!(store.config.eq_apo_enabled);
            assert_eq!(std::fs::read(&settings).unwrap(), original_settings);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), raw);
            drop(denied);
            // A restart reads the previous enabled preference, never a false Off.
            let mut restarted = ProfileStore::load_or_default(settings.parent().unwrap().to_path_buf());
            assert!(restarted.config.eq_apo_enabled);
            commit(&mut restarted).unwrap();
            assert!(!restarted.config.eq_apo_enabled);
            assert!(!ProfileStore::load_or_default(settings.parent().unwrap().to_path_buf()).config.eq_apo_enabled);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "\u{feff}# user-owned rule\r\n");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn legacy_disable_when_apo_absent_does_not_create_shared_files() {
        let _generation_guard = eq_apo::generation_test_guard();
        let (root, mut store, _) = disable_fixture("absent", true);
        let dir = root.join("apo");
        let file = dir.join("config.txt");
        std::fs::remove_file(&file).unwrap();
        let mut proposed = store.config.clone();
        proposed.eq_apo_enabled = false;
        commit_legacy_disable(&mut store, proposed, &dir, None).unwrap();
        assert!(!ProfileStore::load_or_default(store.path.parent().unwrap().to_path_buf()).config.eq_apo_enabled);
        assert!(!file.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disabled_background_only_probes_unless_comparison_needs_restoration() {
        for op in [Operation::Sync, Operation::ResetComparison] {
            assert!(matches!(op.for_sync_state(false, false), Operation::Probe));
        }
        assert!(matches!(Operation::Sync.for_sync_state(true, false), Operation::Sync));
        assert!(matches!(Operation::ResetComparison.for_sync_state(false, true), Operation::ResetComparison));
    }

    const A: &str = "{0.0.0.00000000}.{12345678-90ab-cdef-1234-567890abcdef}";
    const B: &str = "{0.0.0.00000000}.{87654321-4321-4321-4321-0987654321ab}";

    fn config() -> (AppConfig, Runtime, Inventory) {
        let cfg = AppConfig {
            eq_scope: EqScope::PerOutput,
            eq_apo_enabled: true,
            ..Default::default()
        };
        let inv = Inventory {
            outputs: BTreeMap::from([(A.into(), "A".into()), (B.into(), "B".into())]),
            active_profile_id: cfg.active_profile_id.clone(),
            default_output_id: Some(B.into()),
        };
        let mut rt = Runtime::default();
        rt.observe(&cfg);
        (cfg, rt, inv)
    }

    fn manual(enabled: bool, gain_db: f32) -> OutputEq {
        OutputEq { enabled, bands: vec![EqBandConfig {
            kind: "PK".into(), freq_hz: 1000.0, gain_db, q: 1.0, enabled: true,
        }], auto_preamp: true }
    }

    #[test]
    fn explicit_target_does_not_follow_default_or_accept_stale_context() {
        let (cfg, rt, mut inv) = config();
        let request = |revision, id: &str| Mutation::Manual {
            profile_id: cfg.active_profile_id.clone().unwrap(),
            device_id: id.into(), value: manual(true, 3.0), expected_revision: revision,
        };
        assert!(prepare_mutation(&cfg, &rt, &inv, request(rt.revision - 1, A), |_| Some(true)).is_err());
        assert!(prepare_mutation(&cfg, &rt, &inv, request(rt.revision, A), |_| None).is_err());
        let next = prepare_mutation(&cfg, &rt, &inv, request(rt.revision, A), |_| Some(true)).unwrap();
        assert!(next.config.profiles[0].output_eq.contains_key(A));
        assert!(!next.config.profiles[0].output_eq.contains_key(B));
        inv.outputs.remove(A);
        assert!(prepare_mutation(&cfg, &rt, &inv, request(rt.revision, A), |_| Some(true)).is_err());
        inv.active_profile_id = Some("different".into());
        assert!(prepare_mutation(&cfg, &rt, &inv, request(rt.revision, B), |_| Some(true)).is_err());
    }

    #[test]
    fn runtime_revision_changes_on_profile_and_resets_comparison() {
        let (mut cfg, mut rt, _) = config();
        rt.before.insert(A.into());
        let revision = rt.revision;
        rt.observe(&cfg);
        assert_eq!(rt.revision, revision);
        cfg.active_profile_id = Some(cfg.profiles[1].id.clone());
        rt.observe(&cfg);
        assert!(rt.revision > revision && rt.before.is_empty() && rt.restore_pending);
    }

    #[test]
    fn before_and_forget_do_not_change_other_device_or_legacy_flag() {
        let (mut cfg, mut rt, inv) = config();
        for id in [A, B] {
            cfg.headphone_eq.insert(id.into(), HeadphoneCorrection {
                model: "headphones".into(), source: "fixture".into(), preamp_db: -3.0,
                bands: manual(true, -3.0).bands, enabled: id == A,
            });
            cfg.output_eq_corrections.insert(id.into());
        }
        rt.observe(&cfg);
        let request = |action| Mutation::Correction {
            profile_id: cfg.active_profile_id.clone().unwrap(), device_id: A.into(),
            action, expected_revision: rt.revision,
        };
        let p = prepare_mutation(&cfg, &rt, &inv, request(HeadphoneAction::Compare { before: true }), |_| Some(true)).unwrap();
        assert!(!p.persist && p.before.contains(A) && !p.before.contains(B));
        let plan = output_eq::independent_plan(&p.config, &p.before).unwrap();
        assert!(plan.outputs[A].correction.is_none() && plan.outputs[B].correction.is_some());
        let p = prepare_mutation(&cfg, &rt, &inv, request(HeadphoneAction::Forget), |_| None).unwrap();
        assert!(p.config.headphone_eq[A].enabled && p.config.headphone_eq.contains_key(A));
        assert!(!p.config.output_eq_corrections.contains(A) && p.config.output_eq_corrections.contains(B));
    }

    #[test]
    fn retained_offline_device_resumes_but_new_offline_selection_is_rejected() {
        let (mut cfg, mut rt, mut inv) = config();
        let profile_id = cfg.active_profile_id.clone().unwrap();
        cfg.profiles[0].output_eq.insert(A.into(), manual(true, 3.0));
        cfg.eq_scope = EqScope::LegacyGlobal;
        rt.observe(&cfg);
        inv.outputs.remove(A);
        let scope = |migration| Mutation::Scope {
            scope: EqScope::PerOutput, migration, expected_revision: rt.revision,
        };
        let resumed = prepare_mutation(&cfg, &rt, &inv,
            scope(OutputEqMigration::default()), |_| None).unwrap();
        assert!(resumed.required_attachments.is_empty());
        let plan = output_eq::independent_plan(&resumed.config, &BTreeSet::new()).unwrap();
        assert!(plan.outputs.contains_key(A) && !plan.outputs.contains_key(B));
        let new_selection = OutputEqMigration {
            copy_manual: vec![output_eq::LegacyEqCopy {
                profile_id: profile_id.clone(), output_ids: vec![A.into()],
                without_legacy_preset: false,
            }],
            activate_corrections: vec![],
        };
        assert!(prepare_mutation(&cfg, &rt, &inv, scope(new_selection), |_| Some(true)).is_err());

        let mut cfg = resumed.config;
        cfg.eq_apo_enabled = false;
        rt.observe(&cfg);
        let proposal = prepare_mutation(&cfg, &rt, &inv, Mutation::Master {
            profile_id, enabled: true, expected_revision: rt.revision,
        }, |_| None).unwrap();
        assert!(proposal.required_attachments.is_empty());
        assert!(output_eq::independent_plan(&proposal.config, &BTreeSet::new()).unwrap().outputs.contains_key(A));
        assert!(require_attachments(&BTreeSet::from([A.into()]), |_| None).is_err());
    }

    #[test]
    fn shutdown_restoration_failure_keeps_pending_and_propagates_after_status() {
        let (cfg, mut rt, _) = config();
        rt.before.insert(A.into());
        let failed = rt.finish_sync(&cfg, BTreeSet::new(), true, Err("fake writer refused".into()));
        assert!(rt.restore_pending && rt.before.contains(A));
        assert_eq!(
            finish_operation(Operation::ResetComparison.requires_success(), failed.err()),
            Err("fake writer refused".into())
        );
        // Even without a currently visible comparison, failing critical
        // restoration must preserve the owner's pending recovery.
        rt.before.clear();
        let failed = rt.finish_sync(&cfg, BTreeSet::new(), true, Err("strict tail conflict".into()));
        assert!(rt.restore_pending);
        assert!(finish_operation(Operation::ResetComparison.requires_success(), failed.err()).is_err());
        assert!(finish_operation(Operation::Sync.requires_success(), Some("retry needed".into())).is_ok());
        rt.finish_sync(&cfg, BTreeSet::new(), true, Ok(())).unwrap();
        assert!(!rt.restore_pending && rt.before.is_empty());
    }

    #[test]
    fn failed_independent_reset_retries_after_and_requires_final_receipt() {
        let (cfg, mut rt, _) = config();
        rt.before.insert(A.into());
        let failed = rt.finish_sync(&cfg, BTreeSet::new(), true, Err("superseded".into()));
        assert!(failed.is_err() && rt.reset_pending && rt.restore_pending && rt.before.contains(A));
        let (reset, desired) = rt.sync_selection(false);
        assert!(reset && desired.is_empty()); // Ordinary recheck must not reapply Before.
        let mut receipt = OutputEqStatus { revision: 1, scope: EqScope::PerOutput,
            profile_id: cfg.active_profile_id.clone(), default_output_id: None, enabled: true,
            installed: true, writable: true, config_path: "mock".into(), file_verified: false,
            error: None, outputs: BTreeMap::new() };
        assert!(!reset_readback_confirmed(&receipt, false));
        receipt.file_verified = true;
        receipt.error = Some("external replacement".into());
        assert!(!reset_readback_confirmed(&receipt, false));
        receipt.error = None;
        assert!(reset_readback_confirmed(&receipt, false));
        receipt.installed = false;
        receipt.file_verified = false;
        assert!(!reset_readback_confirmed(&receipt, false));
        assert!(reset_readback_confirmed(&receipt, true)); // positively absent path only
        rt.finish_sync(&cfg, desired, true, Ok(())).unwrap();
        assert!(!rt.reset_pending && !rt.restore_pending && rt.before.is_empty());
    }

    #[test]
    fn dismiss_after_failed_profile_restoration_does_not_clear_pending() {
        let (mut cfg, mut rt, mut inv) = config();
        rt.before.insert(A.into());
        cfg.active_profile_id = Some(cfg.profiles[1].id.clone());
        inv.active_profile_id = cfg.active_profile_id.clone();
        rt.observe(&cfg);
        assert!(rt.before.is_empty() && rt.restore_pending);
        let failed = rt.finish_sync(&cfg, BTreeSet::new(), false, Err("fake write failed".into()));
        assert!(failed.is_err() && rt.restore_pending);
        let proposal = prepare_mutation(&cfg, &rt, &inv, Mutation::Correction {
            profile_id: cfg.active_profile_id.clone().unwrap(),
            device_id: A.into(),
            action: HeadphoneAction::Dismiss,
            expected_revision: rt.revision,
        }, |_| None).unwrap();
        assert!(proposal.persist && !proposal.write);
        // Simulate only the metadata save succeeding; no APO writer ran.
        rt.accepted(&proposal.config, proposal.before, proposal.write);
        assert!(rt.restore_pending && rt.before.is_empty());
        // A later verified replacement (or a genuinely absent config) clears it.
        rt.finish_sync(&proposal.config, BTreeSet::new(), true, Ok(())).unwrap();
        assert!(!rt.restore_pending);
    }

    #[test]
    fn indeterminate_writer_failure_blocks_all_subsequent_writes_in_this_session() {
        let (mut cfg, mut rt, _) = config();
        let mut writes = 0;
        let ordinary = rt.record_failure("Equalizer APO config changed; retry".into());
        assert_eq!(ordinary, "Equalizer APO config changed; retry");
        assert!(rt.blocked_error().is_none());
        assert!(rt.write_gate().map(|_| { writes += 1; }).is_ok());
        let ambiguous = format!("retained recovery copy; {}", eq_apo::EQ_STATE_UNCONFIRMED);
        let blocked = rt.record_failure(ambiguous);
        assert!(blocked.contains("retained recovery copy") && blocked.contains("restart FlowMix"));
        assert!(rt.restore_pending && rt.blocked_error().is_some());

        // A profile/default-driven resync, a later explicit mutation or a
        // shutdown reset must all leave the contested file untouched.
        cfg.active_profile_id = Some(cfg.profiles[1].id.clone());
        rt.observe(&cfg);
        for requires_success in [
            Operation::Sync.requires_success(),
            Operation::ResetComparison.requires_success(),
            true,
        ] {
            let result = rt.write_gate().map(|_| { writes += 1; });
            assert!(result.is_err());
            assert_eq!(finish_operation(requires_success, result.err()).is_err(), requires_success);
            assert!(rt.restore_pending && rt.blocked_error().is_some());
        }
        assert_eq!(writes, 1);
    }

    #[test]
    fn fake_writer_commits_settings_only_after_verification_and_rolls_back_save_failure() {
        // Stand in for the writer's verification callback. Neither a rejected
        // write nor a settings failure changes the saved model.
        let mut current = 1;
        let writer = |state: &mut i32, verified: bool, persist_ok: bool| -> Result<(), String> {
            if !verified { return Err("file verification failed".into()); }
            replace_and_save(state, 2, std::mem::replace, |_| {
                if persist_ok { Ok(()) } else { Err("settings failed".into()) }
            })
        };
        assert!(writer(&mut current, false, true).is_err());
        assert_eq!(current, 1);
        assert!(writer(&mut current, true, false).is_err());
        assert_eq!(current, 1);
        assert!(writer(&mut current, true, true).is_ok());
        assert_eq!(current, 2);
    }
}

