//! Pure model and plan for opt-in, independently scoped render-device EQ.
//! No audio/device access or file writes belong here. The caller must validate
//! the current endpoint inventory and APO attachment before an audible edit.
use crate::models::{
    note_dropped_config_item, AppConfig, EqBandConfig, HeadphoneCorrection,
};
use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const MAX_OUTPUT_EQ: usize = 128;
// Legacy portable scenes already accept up to 20 bands. Do not silently truncate
// valid legacy settings during migration even though the usual editor has six.
pub const MAX_MANUAL_BANDS: usize = 20;
const RENDER_PREFIX: &str = "{0.0.0.00000000}.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EqScope {
    #[default]
    LegacyGlobal,
    PerOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputEq {
    /// Enables the manual bands only. Headphone correction is independently opted in.
    pub enabled: bool,
    pub bands: Vec<EqBandConfig>,
    pub auto_preamp: bool,
}

impl Default for OutputEq {
    fn default() -> Self {
        Self { enabled: false, bands: Vec::new(), auto_preamp: true }
    }
}

pub fn valid_manual_bands(bands: &[EqBandConfig]) -> bool {
    bands.len() <= MAX_MANUAL_BANDS
        && bands.iter().all(|b| {
            matches!(b.kind.as_str(), "LSC" | "PK" | "HSC")
                && (20.0..=20000.0).contains(&b.freq_hz)
                && (-15.0..=15.0).contains(&b.gain_db)
                && (0.3..=12.0).contains(&b.q)
        })
}

impl OutputEq {
    pub fn is_valid(&self) -> bool {
        valid_manual_bands(&self.bands)
    }
}

/// Accept only the full MMDevice render endpoint ID, never a capture endpoint,
/// friendly name, bare GUID or "all". GUID case is not device identity.
pub fn canonical_output_id(id: &str) -> Option<String> {
    if !id.starts_with(RENDER_PREFIX) {
        return None;
    }
    let guid = crate::eq_apo::endpoint_guid(id)?;
    Some(format!("{RENDER_PREFIX}{}", guid.to_ascii_lowercase()))
}

pub fn read_output_eq_map<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, OutputEq>, D::Error> {
    struct MapVisitor;
    impl<'de> Visitor<'de> for MapVisitor {
        type Value = BTreeMap<String, OutputEq>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a map of render endpoint IDs to manual EQ settings")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            let mut seen = BTreeSet::new();
            let mut count = 0usize;
            // Keep duplicate keys visible rather than first going through Value,
            // which would silently retain one exact duplicate.
            while let Some((id, raw)) = input.next_entry::<String, Box<serde_json::value::RawValue>>()? {
                count = count.saturating_add(1);
                if count > MAX_OUTPUT_EQ {
                    continue;
                }
                let Some(id) = canonical_output_id(&id) else {
                    note_dropped_config_item();
                    continue;
                };
                if !seen.insert(id.clone()) {
                    // Neither of two entries for the same endpoint is authoritative.
                    out.remove(&id);
                    note_dropped_config_item();
                    continue;
                }
                match serde_json::from_str::<OutputEq>(raw.get()) {
                    Ok(value) if value.is_valid() => {
                        out.insert(id, value);
                    }
                    _ => note_dropped_config_item(),
                }
            }
            if count > MAX_OUTPUT_EQ {
                note_dropped_config_item();
                out.clear();
            }
            Ok(out)
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(BTreeMap::new())
        }
        fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
            note_dropped_config_item();
            Ok(BTreeMap::new())
        }
        fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
            note_dropped_config_item();
            Ok(BTreeMap::new())
        }
        fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
            note_dropped_config_item();
            Ok(BTreeMap::new())
        }
        fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
            note_dropped_config_item();
            Ok(BTreeMap::new())
        }
        fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
            note_dropped_config_item();
            Ok(BTreeMap::new())
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            note_dropped_config_item();
            Ok(BTreeMap::new())
        }
    }

    deserializer.deserialize_any(MapVisitor)
}

pub fn read_output_eq_corrections<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeSet<String>, D::Error> {
    let raw = serde_json::Value::deserialize(deserializer)?;
    let items = match raw {
        serde_json::Value::Array(items) if items.len() <= MAX_OUTPUT_EQ => items,
        serde_json::Value::Null => return Ok(BTreeSet::new()),
        _ => {
            note_dropped_config_item();
            return Ok(BTreeSet::new());
        }
    };
    let mut ids = BTreeSet::new();
    for item in items {
        match item.as_str().and_then(canonical_output_id) {
            Some(id) => {
                if !ids.insert(id) {
                    note_dropped_config_item();
                }
            }
            None => note_dropped_config_item(),
        }
    }
    Ok(ids)
}

/// Existing headphone corrections are device-global (not tied to a scene).
/// Legacy maps may contain differently cased keys. A conflict is never resolved
/// arbitrarily; a bare GUID was never a valid independent-render selection.
pub fn correction_for<'a>(
    cfg: &'a AppConfig,
    id: &str,
) -> Result<Option<&'a HeadphoneCorrection>, String> {
    let target = canonical_output_id(id).ok_or("invalid_output")?;
    let mut values = cfg.headphone_eq.iter()
        .filter(|(key, _)| canonical_output_id(key).as_ref() == Some(&target))
        .map(|(_, value)| value);
    let result = values.next();
    if values.next().is_some() {
        return Err("ambiguous_output_correction".into());
    }
    if result.is_some_and(|c| !c.is_valid()) {
        return Err("invalid_correction".into());
    }
    Ok(result)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LegacyEqCopy {
    pub profile_id: String,
    pub output_ids: Vec<String>,
    /// An arbitrary legacy Include cannot be isolated safely. Copying just the
    /// bands requires separate acknowledgement, without deleting the Include.
    #[serde(default)]
    pub without_legacy_preset: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct OutputEqMigration {
    pub copy_manual: Vec<LegacyEqCopy>,
    pub activate_corrections: Vec<String>,
}

/// Explicit, all-or-none migration. IDs come from a fresh render-device
/// inventory supplied by the caller. Never overwrite existing independent
/// settings, activate previously saved but unselected corrections, or edit the
/// old layer. Passing an empty migration starts/resumes independent mode.
pub fn enter_per_output(
    cfg: &mut AppConfig,
    request: &OutputEqMigration,
    available_outputs: &[String],
) -> Result<(), String> {
    if cfg.eq_scope != EqScope::LegacyGlobal {
        return Err("eq_scope_changed".into());
    }
    let available: BTreeSet<_> = available_outputs.iter()
        .filter_map(|id| canonical_output_id(id)).collect();
    let selected_id = |id: &str| -> Result<String, String> {
        let id = canonical_output_id(id).ok_or("invalid_output")?;
        if !available.contains(&id) {
            return Err("output_unavailable".into());
        }
        Ok(id)
    };
    if request.copy_manual.len() > MAX_OUTPUT_EQ
        || request.activate_corrections.len() > MAX_OUTPUT_EQ
    {
        return Err("too_many_output_eq_entries".into());
    }

    let mut next = cfg.clone();
    for copy in &request.copy_manual {
        if copy.output_ids.is_empty() || copy.output_ids.len() > MAX_OUTPUT_EQ {
            return Err("invalid_output_eq_selection".into());
        }
        let profile = next.profiles.iter_mut().find(|p| p.id == copy.profile_id)
            .ok_or("profile_not_found")?;
        if profile.eq_apo_preset.as_ref().is_some_and(|p| !p.is_empty())
            && !copy.without_legacy_preset
        {
            return Err("legacy_preset_not_isolated".into());
        }
        let manual = OutputEq {
            enabled: true,
            bands: profile.eq_bands.clone(),
            auto_preamp: profile.eq_auto_preamp,
        };
        if !manual.is_valid() {
            return Err("invalid_legacy_manual_eq".into());
        }
        for id in &copy.output_ids {
            let id = selected_id(id)?;
            if profile.output_eq.contains_key(&id) {
                return Err("output_eq_already_configured".into());
            }
            if profile.output_eq.len() >= MAX_OUTPUT_EQ {
                return Err("too_many_output_eq_entries".into());
            }
            profile.output_eq.insert(id, manual.clone());
        }
    }
    for id in &request.activate_corrections {
        let id = selected_id(id)?;
        if correction_for(&next, &id)?.is_none() {
            return Err("correction_not_found".into());
        }
        next.output_eq_corrections.insert(id);
        if next.output_eq_corrections.len() > MAX_OUTPUT_EQ {
            return Err("too_many_output_eq_entries".into());
        }
    }
    next.eq_scope = EqScope::PerOutput;
    *cfg = next;
    Ok(())
}

/// Returning to legacy only changes the scope selector. Independent choices are
/// retained for an explicit later return, and legacy bands/preamp stay untouched.
pub fn return_to_legacy(cfg: &mut AppConfig) {
    cfg.eq_scope = EqScope::LegacyGlobal;
}

pub fn save_manual(
    cfg: &mut AppConfig,
    profile_id: &str,
    output_id: &str,
    value: OutputEq,
) -> Result<(), String> {
    if cfg.eq_scope != EqScope::PerOutput {
        return Err("eq_scope_changed".into());
    }
    let id = canonical_output_id(output_id).ok_or("invalid_output")?;
    if !value.is_valid() {
        return Err("invalid_manual_eq".into());
    }
    let p = cfg.profiles.iter_mut().find(|p| p.id == profile_id)
        .ok_or("profile_not_found")?;
    if !p.output_eq.contains_key(&id) && p.output_eq.len() >= MAX_OUTPUT_EQ {
        return Err("too_many_output_eq_entries".into());
    }
    p.output_eq.insert(id, value);
    Ok(())
}

pub fn set_correction_active(
    cfg: &mut AppConfig,
    output_id: &str,
    active: bool,
) -> Result<(), String> {
    if cfg.eq_scope != EqScope::PerOutput {
        return Err("eq_scope_changed".into());
    }
    let id = canonical_output_id(output_id).ok_or("invalid_output")?;
    if active {
        if correction_for(cfg, &id)?.is_none() {
            return Err("correction_not_found".into());
        }
        if !cfg.output_eq_corrections.contains(&id)
            && cfg.output_eq_corrections.len() >= MAX_OUTPUT_EQ
        {
            return Err("too_many_output_eq_entries".into());
        }
        cfg.output_eq_corrections.insert(id);
    } else {
        cfg.output_eq_corrections.remove(&id);
    }
    Ok(())
}

/// Deterministic plan for the active scene's manual layers and independent
/// device-global corrections. No default-output dependency or global fallback.
/// Runtime comparison state is supplied by the caller and is not serialized.
#[derive(Debug, Clone, Default)]
pub struct IndependentOutputPlan {
    pub outputs: BTreeMap<String, OutputEqLayer>,
    pub unresolved_corrections: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct OutputEqLayer {
    pub manual_enabled: bool,
    pub bands: Vec<EqBandConfig>,
    pub auto_preamp: bool,
    pub correction: Option<HeadphoneCorrection>,
    pub before: bool,
}

impl Default for OutputEqLayer {
    fn default() -> Self {
        Self {
            manual_enabled: false,
            bands: Vec::new(),
            auto_preamp: true,
            correction: None,
            before: false,
        }
    }
}

pub fn independent_plan(
    cfg: &AppConfig,
    before: &BTreeSet<String>,
) -> Result<IndependentOutputPlan, String> {
    if cfg.eq_scope != EqScope::PerOutput {
        return Err("eq_scope_changed".into());
    }
    let mut plan = IndependentOutputPlan::default();
    if !cfg.eq_apo_enabled {
        return Ok(plan);
    }
    if let Some(profile) = cfg.active_profile_id.as_ref()
        .and_then(|id| cfg.profiles.iter().find(|p| &p.id == id))
    {
        if profile.output_eq.len() > MAX_OUTPUT_EQ {
            return Err("too_many_output_eq_entries".into());
        }
        for (id, value) in &profile.output_eq {
            if canonical_output_id(id).as_deref() != Some(id.as_str()) || !value.is_valid() {
                return Err("invalid_output_eq".into());
            }
            if value.enabled {
                plan.outputs.insert(id.clone(), OutputEqLayer {
                    manual_enabled: true,
                    bands: value.bands.clone(),
                    auto_preamp: value.auto_preamp,
                    ..Default::default()
                });
            }
        }
    }
    if cfg.output_eq_corrections.len() > MAX_OUTPUT_EQ {
        return Err("too_many_output_eq_entries".into());
    }
    for id in &cfg.output_eq_corrections {
        if canonical_output_id(id).as_deref() != Some(id.as_str()) {
            return Err("invalid_output_eq".into());
        }
        match correction_for(cfg, id) {
            Ok(Some(saved)) => {
                let layer = plan.outputs.entry(id.clone()).or_default();
                if before.contains(id) {
                    layer.before = true;
                } else {
                    let mut correction = saved.clone();
                    // The stored enabled flag is legacy-mode state, not independent
                    // consent. Only explicit membership in the independent set is.
                    correction.enabled = true;
                    layer.correction = Some(correction);
                }
            }
            _ => {
                plan.unresolved_corrections.insert(id.clone());
            }
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{dropped_config_items, reset_dropped_config_items};

    const A: &str = "{0.0.0.00000000}.{12345678-90ab-cdef-1234-567890abcdef}";
    const B: &str = "{0.0.0.00000000}.{87654321-4321-4321-4321-0987654321ab}";

    fn band(gain_db: f32) -> EqBandConfig {
        EqBandConfig { kind: "PK".into(), freq_hz: 1000.0, gain_db, q: 1.0, enabled: true }
    }

    fn manual(gain: f32) -> OutputEq {
        OutputEq { enabled: true, bands: vec![band(gain)], auto_preamp: true }
    }

    fn correction(enabled: bool) -> HeadphoneCorrection {
        HeadphoneCorrection { model: "headphones".into(), source: "fixture".into(),
            preamp_db: -3.0, bands: vec![band(-3.0)], enabled }
    }

    fn old() -> AppConfig {
        let mut cfg = AppConfig {
            eq_apo_enabled: true,
            ..Default::default()
        };
        cfg.profiles[0].eq_bands = vec![band(2.0)];
        cfg.headphone_eq.insert(A.into(), correction(true));
        cfg.headphone_eq.insert(B.into(), correction(false));
        cfg
    }

    #[test]
    fn old_config_defaults_legacy_and_never_activates_dormant_corrections() {
        let mut raw = serde_json::to_value(old()).unwrap();
        raw.as_object_mut().unwrap().remove("eq_scope");
        raw.as_object_mut().unwrap().remove("output_eq_corrections");
        for p in raw["profiles"].as_array_mut().unwrap() {
            p.as_object_mut().unwrap().remove("output_eq");
        }
        let v23: AppConfig = serde_json::from_value(raw.clone()).unwrap();
        raw.as_object_mut().unwrap().remove("headphone_eq");
        let v22: AppConfig = serde_json::from_value(raw).unwrap();
        for mut cfg in [v23, v22] {
            assert_eq!(cfg.eq_scope, EqScope::LegacyGlobal);
            assert!(cfg.output_eq_corrections.is_empty());
            assert!(cfg.profiles.iter().all(|p| p.output_eq.is_empty()));
            enter_per_output(&mut cfg, &OutputEqMigration::default(), &[A.into(), B.into()]).unwrap();
            assert!(independent_plan(&cfg, &BTreeSet::new()).unwrap().outputs.is_empty());
            return_to_legacy(&mut cfg);
            assert_eq!(cfg.eq_scope, EqScope::LegacyGlobal);
            assert_eq!(cfg.profiles[0].eq_bands[0].gain_db, 2.0);
        }
    }

    #[test]
    fn endpoint_ids_are_render_only_and_canonical() {
        assert_eq!(canonical_output_id(&A.to_ascii_uppercase()).as_deref(), Some(A));
        for id in ["all", "{12345678-90ab-cdef-1234-567890abcdef}",
            "{0.0.1.00000000}.{12345678-90ab-cdef-1234-567890abcdef}",
            "{0.0.0.00000000}.{xx345678-90ab-cdef-1234-567890abcdef}", "Headphones"] {
            assert_eq!(canonical_output_id(id), None);
        }
    }

    #[test]
    fn invalid_bands_reject_entire_output_and_duplicates_do_not_win() {
        reset_dropped_config_items();
        let data = serde_json::to_string(&manual(1.0)).unwrap();
        let duplicated = format!(
            r#"{{"id":"p","name":"P","output_eq":{{"{A}":{data},"{}":{data},"{B}":{data}}}}}"#,
            A.to_ascii_uppercase()
        );
        let parsed: crate::models::AudioProfile = serde_json::from_str(&duplicated).unwrap();
        assert_eq!(parsed.output_eq.len(), 1);
        assert!(parsed.output_eq.contains_key(B));
        assert_eq!(dropped_config_items(), 1);

        reset_dropped_config_items();
        let exact = format!(
            r#"{{"id":"p","name":"P","output_eq":{{"{A}":{data},"{A}":{data}}}}}"#
        );
        let parsed: crate::models::AudioProfile = serde_json::from_str(&exact).unwrap();
        assert!(parsed.output_eq.is_empty());
        assert_eq!(dropped_config_items(), 1);

        let mut value = serde_json::to_value(manual(1.0)).unwrap();
        value["bands"][0]["q"] = 0.into();
        let mut cfg = serde_json::to_value(old()).unwrap();
        cfg["profiles"][0]["output_eq"] = serde_json::json!({ (A): value, (B): manual(3.0) });
        let parsed: AppConfig = serde_json::from_value(cfg).unwrap();
        assert!(!parsed.profiles[0].output_eq.contains_key(A));
        assert!(parsed.profiles[0].output_eq.contains_key(B));
        for n in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 16.0] {
            assert!(!manual(n).is_valid());
        }
        assert!(!OutputEq { bands: vec![band(0.0); MAX_MANUAL_BANDS + 1], ..manual(1.0) }.is_valid());
    }

    #[test]
    fn explicit_migration_separates_outputs_and_preserves_legacy() {
        let mut cfg = old();
        let p = cfg.profiles[0].id.clone();
        let request = OutputEqMigration {
            copy_manual: vec![LegacyEqCopy { profile_id: p.clone(), output_ids: vec![A.into()],
                without_legacy_preset: false }],
            activate_corrections: vec![A.into()],
        };
        enter_per_output(&mut cfg, &request, &[A.into(), B.into()]).unwrap();
        save_manual(&mut cfg, &p, B, manual(-5.0)).unwrap();
        let plan = independent_plan(&cfg, &BTreeSet::new()).unwrap();
        assert_eq!(plan.outputs[A].bands[0].gain_db, 2.0);
        assert_eq!(plan.outputs[B].bands[0].gain_db, -5.0);
        assert!(plan.outputs[A].correction.is_some());
        assert!(plan.outputs[B].correction.is_none());
        set_correction_active(&mut cfg, B, true).unwrap();
        assert!(!cfg.headphone_eq[B].enabled);
        let before = BTreeSet::from([A.to_string()]);
        let plan = independent_plan(&cfg, &before).unwrap();
        assert!(plan.outputs[A].before && plan.outputs[A].correction.is_none());
        assert!(plan.outputs[B].correction.as_ref().unwrap().enabled);
        let backup = serde_json::to_string(&cfg).unwrap();
        let mut recovered: AppConfig = serde_json::from_str(&backup).unwrap();
        assert_eq!(recovered.eq_scope, EqScope::PerOutput);
        assert!(independent_plan(&recovered, &BTreeSet::new()).unwrap().outputs[A].correction.is_some());
        return_to_legacy(&mut recovered);
        assert_eq!(recovered.profiles[0].eq_bands[0].gain_db, 2.0);
        assert!(!recovered.headphone_eq[B].enabled);
        assert_eq!(recovered.profiles[0].output_eq.len(), 2);
    }

    #[test]
    fn migration_is_all_or_none_and_does_not_guess_at_includes_or_devices() {
        let mut cfg = old();
        cfg.profiles[0].eq_apo_preset = Some("legacy.txt".into());
        let p = cfg.profiles[0].id.clone();
        let mut request = OutputEqMigration {
            copy_manual: vec![LegacyEqCopy { profile_id: p, output_ids: vec![A.into(), B.into()],
                without_legacy_preset: false }],
            activate_corrections: vec![A.into()],
        };
        assert!(enter_per_output(&mut cfg, &request, &[A.into(), B.into()]).is_err());
        request.copy_manual[0].without_legacy_preset = true;
        assert!(enter_per_output(&mut cfg, &request, &[A.into()]).is_err());
        assert!(cfg.profiles[0].output_eq.is_empty());
        assert!(cfg.output_eq_corrections.is_empty());
        assert_eq!(cfg.eq_scope, EqScope::LegacyGlobal);
        enter_per_output(&mut cfg, &request, &[A.into(), B.into()]).unwrap();
        assert_eq!(cfg.profiles[0].eq_apo_preset.as_deref(), Some("legacy.txt"));
        return_to_legacy(&mut cfg);
        assert!(enter_per_output(&mut cfg, &request, &[A.into(), B.into()]).is_err());
        assert_eq!(cfg.eq_scope, EqScope::LegacyGlobal);
    }

    #[test]
    fn ambiguous_correction_does_not_affect_other_output() {
        let mut cfg = old();
        cfg.headphone_eq.insert(A.to_ascii_uppercase(), correction(false));
        cfg.eq_scope = EqScope::PerOutput;
        cfg.output_eq_corrections = BTreeSet::from([A.into(), B.into()]);
        let plan = independent_plan(&cfg, &BTreeSet::new()).unwrap();
        assert!(plan.unresolved_corrections.contains(A));
        assert!(!plan.outputs.contains_key(A));
        assert!(plan.outputs[B].correction.is_some());
        cfg.eq_apo_enabled = false;
        assert!(independent_plan(&cfg, &BTreeSet::new()).unwrap().outputs.is_empty());
    }
}
