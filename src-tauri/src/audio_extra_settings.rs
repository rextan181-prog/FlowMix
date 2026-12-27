//! Narrow, field-isolated settings and worker observation bookkeeping for mirror/sidetone.
use crate::models::{AudioMirrorConfig, AudioSnapshot, SidetoneConfig};
use serde::{Deserialize, Deserializer};
fn provided<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}
// Omitted is None; explicit null is Some(None); a string is Some(Some(id)).
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct MirrorPatch {
    #[serde(deserialize_with = "provided")]
    pub enabled: Option<bool>,
    #[serde(deserialize_with = "provided")]
    pub source_device_id: Option<Option<String>>,
    #[serde(deserialize_with = "provided")]
    pub target_device_id: Option<Option<String>>,
    #[serde(deserialize_with = "provided")]
    pub gain: Option<f32>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct SidetonePatch {
    #[serde(deserialize_with = "provided")]
    pub enabled: Option<bool>,
    #[serde(deserialize_with = "provided")]
    pub input_device_id: Option<Option<String>>,
    #[serde(deserialize_with = "provided")]
    pub output_device_id: Option<Option<String>>,
    #[serde(deserialize_with = "provided")]
    pub gain: Option<f32>,
    #[serde(deserialize_with = "provided")]
    pub gate_threshold: Option<f32>,
}
fn finite(value: f32, max: f32) -> Result<f32, String> {
    if !value.is_finite() {
        return Err("Audio setting must be finite".into());
    }
    Ok(value.clamp(0.0, max))
}
fn endpoint(
    value: &Option<Option<String>>,
    valid: impl FnOnce(&str) -> bool,
) -> Result<(), String> {
    if let Some(Some(id)) = value {
        if id.is_empty()
            || id.len() > 1024
            || id.trim() != id
            || id.chars().any(char::is_control)
            || !valid(id)
        {
            return Err(
                "The selected audio endpoint is unavailable or invalid for this direction".into(),
            );
        }
    }
    Ok(())
}
impl MirrorPatch {
    pub(crate) fn needs_snapshot(&self) -> bool {
        self.source_device_id.as_ref().is_some_and(Option::is_some)
            || self.target_device_id.as_ref().is_some_and(Option::is_some)
    }
    pub(crate) fn merge(
        self,
        previous: &AudioMirrorConfig,
        snapshot: Option<&AudioSnapshot>,
    ) -> Result<AudioMirrorConfig, String> {
        let output = |id: &str| snapshot.is_some_and(|s| s.outputs.iter().any(|d| d.id == id));
        endpoint(&self.source_device_id, output)?;
        endpoint(&self.target_device_id, output)?;
        let mut next = previous.clone();
        if let Some(v) = self.enabled {
            next.enabled = v;
        }
        if let Some(v) = self.source_device_id {
            next.source_device_id = v;
        }
        if let Some(v) = self.target_device_id {
            next.target_device_id = v;
        }
        if let Some(v) = self.gain {
            next.gain = finite(v, 1.0)?;
        }
        // Missing selections may be saved while configuring (worker reports not ready).
        // Never allow an enabled mirror to loop a device back to itself.
        if next.enabled
            && next.source_device_id.is_some()
            && next.source_device_id == next.target_device_id
        {
            return Err("Mirror source and target must be different audio outputs".into());
        }
        Ok(next)
    }
}
impl SidetonePatch {
    pub(crate) fn needs_snapshot(&self) -> bool {
        self.input_device_id.as_ref().is_some_and(Option::is_some)
            || self.output_device_id.as_ref().is_some_and(Option::is_some)
    }
    pub(crate) fn merge(
        self,
        previous: &SidetoneConfig,
        snapshot: Option<&AudioSnapshot>,
    ) -> Result<SidetoneConfig, String> {
        endpoint(&self.input_device_id, |id| {
            snapshot.is_some_and(|s| s.inputs.iter().any(|d| d.id == id))
        })?;
        endpoint(&self.output_device_id, |id| {
            snapshot.is_some_and(|s| s.outputs.iter().any(|d| d.id == id))
        })?;
        let mut next = previous.clone();
        if let Some(v) = self.enabled {
            next.enabled = v;
        }
        if let Some(v) = self.input_device_id {
            next.input_device_id = v;
        }
        if let Some(v) = self.output_device_id {
            next.output_device_id = v;
        }
        // Existing DSP supports 0..1 gain and 0..0.5 gate, not amplification above 1.
        if let Some(v) = self.gain {
            next.gain = finite(v, 1.0)?;
        }
        if let Some(v) = self.gate_threshold {
            next.gate_threshold = finite(v, 0.5)?;
        }
        Ok(next)
    }
}
pub(crate) fn mirror_topology_matches(a: &AudioMirrorConfig, b: &AudioMirrorConfig) -> bool {
    a.enabled == b.enabled
        && a.source_device_id == b.source_device_id
        && a.target_device_id == b.target_device_id
}
pub(crate) fn sidetone_topology_matches(a: &SidetoneConfig, b: &SidetoneConfig) -> bool {
    a.enabled == b.enabled
        && a.input_device_id == b.input_device_id
        && a.output_device_id == b.output_device_id
}
/// Exactly one desired configuration, superseded atomically, never a queue of reopens.
#[derive(Clone)]
pub(crate) struct Desired<T> {
    pub generation: u64,
    pub config: T,
}
impl<T> Desired<T> {
    pub(crate) fn new(config: T) -> Self {
        Self {
            generation: 1,
            config,
        }
    }
    pub(crate) fn replace(&mut self, config: T) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("audio settings generation exhausted");
        self.config = config;
    }
}
#[derive(Default)]
pub(crate) struct Observed<T> {
    pub generation: Option<u64>,
    pub value: T,
    pub fatal: bool,
}
impl<T> Observed<T> {
    pub(crate) fn readback(generation: u64, value: T) -> Self {
        Self {
            generation: Some(generation),
            value,
            fatal: false,
        }
    }
    pub(crate) fn failed(value: T) -> Self {
        Self {
            generation: None,
            value,
            fatal: true,
        }
    }
    pub(crate) fn pending(&self, generation: u64) -> bool {
        !self.fatal && self.generation != Some(generation)
    }
}
/// CAS is feature-scoped; global runtime revision may advance for unrelated settings.
pub(crate) fn check_context(
    expected_generation: &str,
    generation: u64,
    expected_profile: Option<&str>,
    active: Option<&str>,
    matches_store: bool,
) -> Result<(), String> {
    if expected_generation != generation.to_string() || expected_profile != active || !matches_store
    {
        return Err(
            "Audio settings changed; refresh the current configuration before retrying".into(),
        );
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn omitted_null_and_wrong_fields_are_distinct() {
        let set: MirrorPatch =
            serde_json::from_str(r#"{"target_device_id":null,"gain":0.6}"#).unwrap();
        assert_eq!(set.source_device_id, None);
        assert_eq!(set.target_device_id, Some(None));
        assert_eq!(set.gain, Some(0.6));
        assert!(serde_json::from_str::<MirrorPatch>(r#"{"gate_threshold":0.1}"#).is_err());
        assert!(serde_json::from_str::<SidetonePatch>(r#"{"gain":null}"#).is_err());
    }
    #[test]
    fn consecutive_partial_writes_preserve_fields() {
        let mut mirror = AudioMirrorConfig {
            source_device_id: Some("A".into()),
            target_device_id: Some("B".into()),
            ..Default::default()
        };
        let patch: MirrorPatch = serde_json::from_str(r#"{"target_device_id":null}"#).unwrap();
        mirror = patch.merge(&mirror, None).unwrap();
        let patch: MirrorPatch = serde_json::from_str(r#"{"gain":0.37}"#).unwrap();
        mirror = patch.merge(&mirror, None).unwrap();
        assert_eq!(mirror.source_device_id.as_deref(), Some("A"));
        assert_eq!(mirror.target_device_id, None);
        assert_eq!(mirror.gain, 0.37);
        let mut st = SidetoneConfig::default();
        let patch: SidetonePatch = serde_json::from_str(r#"{"gate_threshold":0.19}"#).unwrap();
        st = patch.merge(&st, None).unwrap();
        let patch: SidetonePatch = serde_json::from_str(r#"{"gain":0.75}"#).unwrap();
        st = patch.merge(&st, None).unwrap();
        assert_eq!(st.gain, 0.75);
        assert_eq!(st.gate_threshold, 0.19);
    }
    #[test]
    fn numeric_validation_and_invalid_endpoint_do_not_write() {
        let mirror = AudioMirrorConfig::default();
        assert!(MirrorPatch {
            gain: Some(f32::NAN),
            ..Default::default()
        }
        .merge(&mirror, None)
        .is_err());
        assert_eq!(
            MirrorPatch {
                gain: Some(2.0),
                ..Default::default()
            }
            .merge(&mirror, None)
            .unwrap()
            .gain,
            1.0
        );
        assert!(MirrorPatch {
            target_device_id: Some(Some("not observed".into())),
            ..Default::default()
        }
        .merge(&mirror, None)
        .is_err());
        let st = SidetoneConfig::default();
        assert_eq!(
            SidetonePatch {
                gain: Some(1.5),
                gate_threshold: Some(1.0),
                ..Default::default()
            }
            .merge(&st, None)
            .unwrap()
            .gain,
            1.0
        );
        assert_eq!(
            SidetonePatch {
                gate_threshold: Some(1.0),
                ..Default::default()
            }
            .merge(&st, None)
            .unwrap()
            .gate_threshold,
            0.5
        );
    }
    #[test]
    fn topology_key_ignores_gain_gate_but_not_endpoints_or_enable() {
        let a = AudioMirrorConfig::default();
        let mut b = a.clone();
        b.gain = 0.25;
        assert!(mirror_topology_matches(&a, &b));
        b.source_device_id = Some("A".into());
        assert!(!mirror_topology_matches(&a, &b));
        let a = SidetoneConfig::default();
        let mut b = a.clone();
        b.gain = 0.25;
        b.gate_threshold = 0.1;
        assert!(sidetone_topology_matches(&a, &b));
        b.enabled = !a.enabled;
        assert!(!sidetone_topology_matches(&a, &b));
    }
    #[test]
    fn latest_generation_rejects_stale_profile_and_import_even_if_values_equal() {
        let mut desired = Desired::new(AudioMirrorConfig::default());
        let same = desired.config.clone();
        assert!(check_context("1", desired.generation, Some("A"), Some("A"), true).is_ok());
        assert!(check_context("1", desired.generation, Some("A"), Some("B"), true).is_err());
        assert!(check_context("1", desired.generation, Some("A"), Some("A"), false).is_err());
        desired.replace(same);
        assert!(check_context("1", desired.generation, Some("A"), Some("A"), true).is_err());
        assert!(check_context("2", desired.generation, Some("A"), Some("A"), true).is_ok());
    }
    #[test]
    fn stale_worker_readback_remains_pending_and_latest_slot_is_bounded() {
        let mut d = Desired::new(0u32);
        let first = Observed::readback(d.generation, 0u32);
        for i in 1..=24 {
            d.replace(i);
        }
        assert_eq!(d.config, 24);
        assert!(first.pending(d.generation));
        let final_status = Observed::readback(d.generation, d.config);
        assert!(!final_status.pending(d.generation));
        assert_eq!(final_status.value, 24);
        let fatal = Observed::failed(2u32);
        assert!(!fatal.pending(d.generation));
        assert!(fatal.fatal);
    }
}
