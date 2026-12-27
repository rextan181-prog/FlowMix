//! Capture ordering and change detection for full mixer snapshots.
//! No audio calls. The revision is process-local, not persisted settings.
use crate::models::{AppChannelGroup, AudioDevice, AudioSessionItem, AudioSnapshot, DeviceFlow};
use std::sync::atomic::{AtomicU64, Ordering};

static SNAPSHOT_REVISION: AtomicU64 = AtomicU64::new(0);

fn next_from(counter: &AtomicU64) -> Option<String> {
    let mut previous = counter.load(Ordering::Relaxed);
    loop {
        let next = previous.checked_add(1)?;
        match counter.compare_exchange_weak(previous, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Some(next.to_string()),
            Err(actual) => previous = actual,
        }
    }
}

/// Assigned exactly once at the native capture point, not at IPC publication.
/// A process-global counter also survives a recreated audio runtime.
pub(super) fn next_revision() -> Option<String> {
    next_from(&SNAPSHOT_REVISION)
}

/// A compact, exact length-delimited representation; no serialization or
/// collision-prone string delimiters. One small byte vector per signature probe.
struct Encoder(Vec<u8>);
impl Encoder {
    fn len(&mut self, n: usize) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }
    fn text(&mut self, value: &str) {
        self.len(value.len());
        self.0.extend_from_slice(value.as_bytes());
    }
    fn maybe_text(&mut self, value: &Option<String>) {
        self.flag(value.is_some());
        if let Some(value) = value {
            self.text(value);
        }
    }
    fn flag(&mut self, value: bool) {
        self.0.push(u8::from(value));
    }
    fn n32(&mut self, n: u32) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }
    fn n16(&mut self, n: u16) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }
    fn scalar(&mut self, n: f32) {
        self.n32(n.to_bits());
    }
    fn device(&mut self, d: &AudioDevice) {
        let AudioDevice {
            id, name, flow, is_default, volume, muted,
            sample_rate_hz, bits_per_sample, is_float, channels,
        } = d;
        self.text(id);
        self.text(name);
        self.flag(matches!(flow, DeviceFlow::Capture));
        self.flag(*is_default);
        self.scalar(*volume);
        self.flag(*muted);
        self.n32(*sample_rate_hz);
        self.n16(*bits_per_sample);
        self.flag(*is_float);
        self.n16(*channels);
    }
    fn session(&mut self, s: &AudioSessionItem) {
        let AudioSessionItem {
            session_id, pid, display_name, volume, muted, is_ducked,
            is_system_sounds, device_id, device_name, short_device_name,
            is_active_session,
        } = s;
        self.text(session_id);
        self.n32(*pid);
        self.text(display_name);
        self.scalar(*volume);
        self.flag(*muted);
        self.flag(*is_ducked);
        self.flag(*is_system_sounds);
        self.text(device_id);
        self.text(device_name);
        self.text(short_device_name);
        self.flag(*is_active_session);
    }
    fn group(&mut self, g: &AppChannelGroup) {
        let AppChannelGroup {
            group_id, app_key, exe_path, app_name, icon_base64: _,
            device_id, device_name, short_device_name, device_count,
            is_default_device, is_active, is_pinned, is_locked,
            is_system_service, is_muted, is_soloed, is_ducked,
            dca_group, is_peak_guarded, peak_guard_active, volume, balance, sessions,
        } = g;
        self.text(group_id);
        self.text(app_key);
        self.text(exe_path);
        self.text(app_name);
        self.text(device_id);
        self.text(device_name);
        self.text(short_device_name);
        self.len(*device_count);
        self.flag(*is_default_device);
        self.flag(*is_active);
        self.flag(*is_pinned);
        self.flag(*is_locked);
        self.flag(*is_system_service);
        self.flag(*is_muted);
        self.flag(*is_soloed);
        self.flag(*is_ducked);
        self.maybe_text(dca_group);
        self.flag(*is_peak_guarded);
        self.flag(*peak_guard_active);
        self.scalar(*volume);
        self.scalar(*balance);
        self.len(sessions.len());
        for session in sessions {
            self.session(session);
        }
    }
}

/// Compare all UI state, including non-default devices and individual
/// sessions. Deliberately exclude only revision (every sample is unique) and
/// PNG icon bytes (independently distributed through audio://icons).
pub(super) fn signature(snapshot: &AudioSnapshot) -> Vec<u8> {
    let AudioSnapshot {
        runtime_audio_revision: _, outputs, inputs, default_output_id,
        default_input_id, master_volume, master_muted, default_input_muted,
        groups, active_profile_id, ducking_active, per_app_routing_supported,
        com_apartment, sleep_fade_remaining_sec,
    } = snapshot;
    let mut enc = Encoder(Vec::with_capacity(512));
    enc.len(outputs.len());
    for output in outputs {
        enc.device(output);
    }
    enc.len(inputs.len());
    for input in inputs {
        enc.device(input);
    }
    enc.maybe_text(default_output_id);
    enc.maybe_text(default_input_id);
    enc.scalar(*master_volume);
    enc.flag(*master_muted);
    enc.flag(*default_input_muted);
    enc.len(groups.len());
    for group in groups {
        enc.group(group);
    }
    enc.maybe_text(active_profile_id);
    enc.flag(*ducking_active);
    enc.flag(*per_app_routing_supported);
    enc.text(com_apartment);
    enc.flag(sleep_fade_remaining_sec.is_some());
    if let Some(remaining) = sleep_fade_remaining_sec {
        enc.n32(*remaining);
    }
    enc.0
}

#[cfg(test)]
mod tests {
    use super::*;
    fn device(id: &str, flow: DeviceFlow, is_default: bool) -> AudioDevice {
        AudioDevice {
            id: id.into(), name: format!("device {id}"), flow,
            is_default, volume: 0.6, muted: false, sample_rate_hz: 48_000,
            bits_per_sample: 16, is_float: false, channels: 2,
        }
    }
    fn session(id: &str) -> AudioSessionItem {
        AudioSessionItem {
            session_id: id.into(), pid: 123, display_name: "test app".into(),
            volume: 0.4, muted: false, is_ducked: false, is_system_sounds: false,
            device_id: "out1".into(), device_name: "speaker".into(),
            short_device_name: "out1".into(), is_active_session: true,
        }
    }
    fn snapshot() -> AudioSnapshot {
        AudioSnapshot {
            runtime_audio_revision: Some("12".into()),
            outputs: vec![
                device("out1", DeviceFlow::Render, true),
                device("out2", DeviceFlow::Render, false),
            ],
            inputs: vec![
                device("in1", DeviceFlow::Capture, true),
                device("in2", DeviceFlow::Capture, false),
            ],
            default_output_id: Some("out1".into()), default_input_id: Some("in1".into()),
            master_volume: 0.6, master_muted: false, default_input_muted: false,
            groups: vec![AppChannelGroup {
                group_id: "app.exe".into(), app_key: "app.exe".into(),
                exe_path: "app.exe".into(), app_name: "app".into(), icon_base64: None,
                device_id: "out1".into(), device_name: "speaker".into(),
                short_device_name: "out1".into(), device_count: 1, is_default_device: true,
                is_active: true, is_pinned: false, is_locked: false, is_system_service: false,
                is_muted: false, is_soloed: false, is_ducked: false, dca_group: None,
                is_peak_guarded: false, peak_guard_active: false, volume: 0.4,
                balance: 0.0, sessions: vec![session("s1"), session("s2")],
            }],
            active_profile_id: Some("game".into()), ducking_active: false,
            per_app_routing_supported: true, com_apartment: "MTA".into(),
            sleep_fade_remaining_sec: None,
        }
    }
    fn changed(mutate: impl FnOnce(&mut AudioSnapshot)) {
        let baseline = snapshot();
        let mut current = baseline.clone();
        mutate(&mut current);
        assert_ne!(signature(&baseline), signature(&current));
    }
    #[test]
    fn capture_revision_is_monotonic_and_never_wraps() {
        let a = next_revision().unwrap().parse::<u64>().unwrap();
        let b = next_revision().unwrap().parse::<u64>().unwrap();
        assert!(b > a);
        let edge = AtomicU64::new(u64::MAX - 1);
        assert_eq!(next_from(&edge), Some(u64::MAX.to_string()));
        assert_eq!(next_from(&edge), None);
    }
    #[test]
    fn metadata_revision_and_icons_do_not_spam_full_snapshots() {
        let baseline = snapshot();
        let mut current = baseline.clone();
        current.runtime_audio_revision = Some("13".into());
        current.groups[0].icon_base64 = Some("PNG bytes not part of scalar state".into());
        assert_eq!(signature(&baseline), signature(&current));
    }
    #[test]
    fn external_nondefault_capture_changes_and_hotplug_are_visible() {
        changed(|s| s.inputs[1].muted = true);
        changed(|s| s.inputs[1].volume = 0.61);
        changed(|s| s.inputs[1].name.push_str(" renamed"));
        changed(|s| s.inputs[1].sample_rate_hz = 44_100);
        changed(|s| { s.inputs.pop(); });
        changed(|s| s.inputs.push(device("in3", DeviceFlow::Capture, false)));
        changed(|s| s.default_input_muted = true);
    }
    #[test]
    fn external_nondefault_output_name_mute_and_small_volume_change_are_visible() {
        changed(|s| s.outputs[1].muted = true);
        changed(|s| s.outputs[1].name.push_str(" renamed"));
        changed(|s| s.outputs[1].volume = 0.601);
        changed(|s| s.outputs[1].channels = 1);
    }
    #[test]
    fn individual_session_changes_are_visible_even_with_unchanged_aggregate() {
        changed(|s| s.groups[0].sessions[1].muted = true);
        changed(|s| s.groups[0].sessions[1].volume = 0.601);
        changed(|s| s.groups[0].sessions[1].session_id = "recreated".into());
        changed(|s| s.groups[0].sessions[1].pid = 999);
        changed(|s| s.groups[0].sessions[1].is_active_session = false);
        changed(|s| s.groups[0].device_count = 2);
    }
    #[test]
    fn length_delimiters_prevent_blended_identifier_and_name_collisions() {
        let mut a = snapshot();
        let mut b = a.clone();
        a.outputs[1].id = "a".into();
        a.outputs[1].name = "b:c".into();
        b.outputs[1].id = "a:b".into();
        b.outputs[1].name = "c".into();
        assert_ne!(signature(&a), signature(&b));
    }
}
