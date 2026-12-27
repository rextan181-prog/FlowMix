//! Strict persisted recovery evidence. Structural validity is not proof of native ownership.
use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const VERSION: u32 = 2;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 8192;
const MAX_ID_LEN: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaError {
    Size,
    Json,
    UnsupportedVersion(u32),
    Digest,
    NonCanonical,
    Invalid(&'static str),
}
impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "recovery schema: {self:?}")
    }
}
impl std::error::Error for SchemaError {}

fn text_id(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(|c| c == '\0')
}

/// Exact values from the native adapter. This does not imply a verified/live session.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionKey {
    pub logon_scope: String,
    pub endpoint_id: String,
    pub session_instance_id: String,
    pub pid: u32,
    pub process_created: u64,
    pub image_identity: String,
}
impl SessionKey {
    pub fn valid(&self) -> bool {
        [
            &self.logon_scope,
            &self.endpoint_id,
            &self.session_instance_id,
            &self.image_identity,
        ]
        .into_iter()
        .all(|s| text_id(s, MAX_ID_LEN))
            && self.pid != 0
            && self.process_created != 0
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Volume,
    Mute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum NativeValue {
    VolumeBits(u32),
    Mute(bool),
}
impl NativeValue {
    pub fn volume(raw: f32) -> Option<Self> {
        (raw.is_finite() && (0.0..=1.0).contains(&raw))
            .then(|| Self::VolumeBits(if raw == 0.0 { 0 } else { raw.to_bits() }))
    }
    pub fn field(self) -> Field {
        match self {
            Self::VolumeBits(_) => Field::Volume,
            Self::Mute(_) => Field::Mute,
        }
    }
    pub fn valid(self) -> bool {
        match self {
            Self::VolumeBits(v) => Self::volume(f32::from_bits(v)) == Some(self),
            Self::Mute(_) => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub session: SessionKey,
    pub field: Field,
}
impl Scope {
    pub fn valid(&self) -> bool {
        self.session.valid()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Prepared,
    Owned,
    Restoring,
    UserRestoreIntent,
    Blocked,
    Superseded,
    Resolved,
}
impl Phase {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Superseded | Self::Resolved)
    }
}

/// Monotonic counters are local to the observation/runtime/policy adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    pub run: String,
    pub operation: u64,
    pub external_generation: u64,
    pub topology_generation: u64,
    pub policy_generation: u64,
}
impl Stamp {
    pub fn valid(&self) -> bool {
        text_id(&self.run, 256)
            && self.operation != 0
            && self.topology_generation != 0
            && self.policy_generation != 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub scope: Scope,
    pub phase: Phase,
    pub stamp: Stamp,
    pub desired: NativeValue,
    pub before: NativeValue,
    pub intended: NativeValue,
    pub last_owned: Option<NativeValue>,
}
impl Entry {
    pub fn valid(&self) -> bool {
        let values = [
            Some(self.desired),
            Some(self.before),
            Some(self.intended),
            self.last_owned,
        ];
        self.scope.valid()
            && self.stamp.valid()
            && values
                .into_iter()
                .flatten()
                .all(|v| v.valid() && v.field() == self.scope.field)
            && (!matches!(self.phase, Phase::Owned | Phase::Restoring) || self.last_owned.is_some())
    }
}

/// Legacy v1 values are perceptual UI values, never native ownership.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum LegacyValue {
    UiVolumeBits(u32),
    Mute(bool),
}
impl LegacyValue {
    pub fn valid(self) -> bool {
        match self {
            Self::UiVolumeBits(v) => NativeValue::VolumeBits(v).valid(),
            Self::Mute(_) => true,
        }
    }
    pub fn field(self) -> Field {
        match self {
            Self::UiVolumeBits(_) => Field::Volume,
            Self::Mute(_) => Field::Mute,
        }
    }
    /// Existing FlowMix's ui_to_linear squares the perceptual f32. Only a reviewed legacy proposal may invoke this.
    pub fn approved_native_value(self) -> Option<NativeValue> {
        if !self.valid() {
            return None;
        }
        match self {
            Self::UiVolumeBits(bits) => {
                let ui = f32::from_bits(bits);
                NativeValue::volume(ui * ui)
            }
            Self::Mute(m) => Some(NativeValue::Mute(m)),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyCandidate {
    pub app_key: String,
    pub desired_ui: LegacyValue,
}
impl LegacyCandidate {
    pub fn valid(&self) -> bool {
        text_id(&self.app_key, MAX_ID_LEN) && self.desired_ui.valid()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u64,
    pub entries: Vec<Entry>,
    pub legacy: Vec<LegacyCandidate>,
    pub migration_digest: Option<String>,
}
impl Snapshot {
    pub fn get(&self, scope: &Scope) -> Option<&Entry> {
        self.entries.iter().find(|e| &e.scope == scope)
    }
    pub fn with_entry(&self, entry: Entry) -> Self {
        let mut next = self.clone();
        next.entries.retain(|e| e.scope != entry.scope);
        next.entries.push(entry);
        next.normalize();
        next
    }
    pub fn normalize(&mut self) {
        self.entries.sort_by(|a, b| a.scope.cmp(&b.scope));
        self.legacy.sort_by(|a, b| {
            (&a.app_key, a.desired_ui.field()).cmp(&(&b.app_key, b.desired_ui.field()))
        });
    }
    pub fn validate(&self) -> Result<(), SchemaError> {
        if self.entries.len() > MAX_ENTRIES || self.legacy.len() > MAX_ENTRIES {
            return Err(SchemaError::Size);
        }
        let mut seen = BTreeSet::new();
        for entry in &self.entries {
            if !entry.valid() || !seen.insert(&entry.scope) {
                return Err(SchemaError::Invalid("entry or duplicate scope"));
            }
        }
        let mut candidates = BTreeSet::new();
        for item in &self.legacy {
            if !item.valid() || !candidates.insert((&item.app_key, item.desired_ui.field())) {
                return Err(SchemaError::Invalid("legacy row or duplicate"));
            }
        }
        match &self.migration_digest {
            Some(s) if valid_digest(s) => {}
            None if self.legacy.is_empty() => {}
            _ => return Err(SchemaError::Invalid("migration digest")),
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    revision: String,
    entries: Vec<Entry>,
    legacy: Vec<LegacyCandidate>,
    migration_digest: Option<String>,
}
impl From<&Snapshot> for Payload {
    fn from(value: &Snapshot) -> Self {
        let mut canonical = value.clone();
        canonical.normalize();
        Self {
            revision: canonical.revision.to_string(),
            entries: canonical.entries,
            legacy: canonical.legacy,
            migration_digest: canonical.migration_digest,
        }
    }
}
impl TryFrom<Payload> for Snapshot {
    type Error = SchemaError;
    fn try_from(value: Payload) -> Result<Self, Self::Error> {
        let revision: u64 = value
            .revision
            .parse()
            .map_err(|_| SchemaError::Invalid("revision"))?;
        if revision.to_string() != value.revision {
            return Err(SchemaError::Invalid("noncanonical revision"));
        }
        let snapshot = Self {
            revision,
            entries: value.entries,
            legacy: value.legacy,
            migration_digest: value.migration_digest,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    version: u32,
    sha256: String,
    #[serde(borrow)]
    payload: &'a RawValue,
}

pub fn digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(64);
    for &byte in Sha256::digest(bytes).iter() {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 15) as usize] as char);
    }
    result
}
pub fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn encode(snapshot: &Snapshot) -> Result<Vec<u8>, SchemaError> {
    snapshot.validate()?;
    let payload = serde_json::to_string(&Payload::from(snapshot)).map_err(|_| SchemaError::Json)?;
    if payload.len() > MAX_BYTES {
        return Err(SchemaError::Size);
    }
    let sha256 = digest(payload.as_bytes());
    let raw = RawValue::from_string(payload).map_err(|_| SchemaError::Json)?;
    let bytes = serde_json::to_vec(&Envelope {
        version: VERSION,
        sha256,
        payload: &raw,
    })
    .map_err(|_| SchemaError::Json)?;
    if bytes.len() > MAX_BYTES {
        return Err(SchemaError::Size);
    }
    Ok(bytes)
}
pub fn decode(raw: &[u8]) -> Result<Snapshot, SchemaError> {
    if raw.len() > MAX_BYTES {
        return Err(SchemaError::Size);
    }
    let e: Envelope<'_> = serde_json::from_slice(raw).map_err(|_| SchemaError::Json)?;
    if e.version != VERSION {
        return Err(SchemaError::UnsupportedVersion(e.version));
    }
    if !valid_digest(&e.sha256) || digest(e.payload.get().as_bytes()) != e.sha256 {
        return Err(SchemaError::Digest);
    }
    let payload: Payload = serde_json::from_str(e.payload.get()).map_err(|_| SchemaError::Json)?;
    let snapshot = Snapshot::try_from(payload)?;
    if encode(&snapshot)? != raw {
        return Err(SchemaError::NonCanonical);
    }
    Ok(snapshot)
}

/// Strict v1 maps: serde's default map deserializer would silently accept duplicate keys.
fn unique_map<'de, D, V>(d: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("bounded object with unique names")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, value)) = access.next_entry::<String, V>()? {
                if out.len() >= MAX_ENTRIES
                    || !text_id(&key, MAX_ID_LEN)
                    || out.insert(key, value).is_some()
                {
                    return Err(A::Error::custom("duplicate/invalid legacy key or size"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyFile {
    #[serde(default, deserialize_with = "unique_map")]
    app_volumes: BTreeMap<String, f64>,
    #[serde(default, deserialize_with = "unique_map")]
    app_mutes: BTreeMap<String, bool>,
}
pub fn parse_legacy(raw: &[u8]) -> Result<Vec<LegacyCandidate>, SchemaError> {
    if raw.len() > MAX_BYTES {
        return Err(SchemaError::Size);
    }
    let v: LegacyFile = serde_json::from_slice(raw).map_err(|_| SchemaError::Json)?;
    if v.app_volumes.len() + v.app_mutes.len() > MAX_ENTRIES {
        return Err(SchemaError::Size);
    }
    let mut out = Vec::new();
    for (app_key, raw) in v.app_volumes {
        if !raw.is_finite() || !(0.0..=1.0).contains(&raw) {
            return Err(SchemaError::Invalid("legacy volume"));
        }
        let NativeValue::VolumeBits(bits) =
            NativeValue::volume(raw as f32).ok_or(SchemaError::Invalid("legacy volume"))?
        else {
            unreachable!()
        };
        out.push(LegacyCandidate {
            app_key,
            desired_ui: LegacyValue::UiVolumeBits(bits),
        });
    }
    for (app_key, mute) in v.app_mutes {
        out.push(LegacyCandidate {
            app_key,
            desired_ui: LegacyValue::Mute(mute),
        });
    }
    out.sort_by(|a, b| (&a.app_key, a.desired_ui.field()).cmp(&(&b.app_key, b.desired_ui.field())));
    Ok(out)
}
