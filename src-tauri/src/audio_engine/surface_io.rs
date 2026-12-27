//! Guarded MIDI writes execute on the audio owner thread. Never use cached optimistic
//! slider values or the default fallback setters to find a different target.
use super::*;
use crate::midi_engine::surface::{AudioRequest, Reading, Readings, Target};

fn quantize(v: f32) -> Option<u8> {
    (v.is_finite() && (0.0..=1.0).contains(&v)).then(|| (v * 127.0).round() as u8)
}

impl WasapiRuntime {
    fn surface_read(&self, t: &Target) -> Option<Reading> {
        let (identity, raw, value) = match t {
            Target::Master => {
                let id = self.active_render_id.as_ref()?;
                if get_default_device_id(&self.enumerator, eRender).as_ref() != Some(id) {
                    return None;
                }
                let v =
                    unsafe { self.render_volume.as_ref()?.GetMasterVolumeLevelScalar() }.ok()?;
                (vec![id.clone()], v.to_bits(), quantize(v)?)
            }
            Target::Mic => {
                let id = self.active_capture_id.as_ref()?;
                if get_default_device_id(&self.enumerator, eCapture).as_ref() != Some(id) {
                    return None;
                }
                let mic = unsafe { self.capture_volume.as_ref()?.GetMute() }
                    .ok()?
                    .as_bool();
                (vec![id.clone()], u32::from(mic), if mic { 127 } else { 0 })
            }
            Target::App(key) => {
                // Read-only refusal for group automation, ambiguous/multiple sessions,
                // or an unavailable app. No writes to pinned/offline/other sessions.
                if self.locked_app_keys.contains(key)
                    || self.dca_groups.contains_key(key)
                    || self.scene_fade.is_some()
                {
                    return None;
                }
                let mut sessions = self.sessions.iter().filter(|s| &s.app_key == key);
                let s = sessions.next()?;
                if sessions.next().is_some()
                    || !s.is_active_session
                    || s.is_system_service
                    || s.is_system_sounds
                    || self.attenuated.contains_key(&s.session_id)
                {
                    return None;
                }
                let v = unsafe { s.volume_iface.GetMasterVolume() }.ok()?;
                quantize(v)?;
                // Avoid mapping user-level and effective Windows volume differently when a
                // ducking/peak policy can currently change this app's requested level.
                if (effective_volume(&self.ducking, &self.peak_guard, key, s.volume) - s.volume)
                    .abs()
                    > 0.0001
                {
                    return None;
                }
                (
                    vec![s.device_id.clone(), s.session_id.clone(), s.pid.to_string()],
                    v.to_bits(),
                    quantize(linear_to_ui(v))?,
                )
            }
        };
        Some(Reading {
            identity,
            raw,
            value,
        })
    }

    pub(super) fn midi_surface_io(&mut self, req: AudioRequest) -> Result<Readings, String> {
        if let Some(w) = req.write {
            // Held across check/write so an explicitly stopped/reselected surface cannot apply
            // queued work after revoke. This mutex is never acquired by a native MIDI callback.
            let live = w.lease.lock();
            if *live != w.generation
                || w.value > 127
                || self.endpoint_dirty.load(Ordering::Acquire)
                || self.surface_read(&w.target).as_ref() != Some(&w.expected)
            {
                return Err("target, state or MIDI selection changed; reacquire pickup".into());
            }
            let v = f32::from(w.value) / 127.;
            match &w.target {
                Target::Master => self.set_master_volume(v)?,
                Target::Mic if w.value == 0 || w.value == 127 => {
                    self.set_input_mute(w.value != 0)?
                }
                Target::App(key) => {
                    if (effective_volume(&self.ducking, &self.peak_guard, key, v) - v).abs()
                        > 0.0001
                    {
                        return Err("application gain policy is active".into());
                    }
                    let id = w
                        .expected
                        .identity
                        .get(1)
                        .ok_or("application session disappeared")?;
                    self.set_session_volume(id, v)?;
                }
                _ => return Err("invalid control value".into()),
            }
        }
        Ok(req
            .targets
            .into_iter()
            .map(|(slot, target)| {
                let r = self.surface_read(&target);
                (slot, r)
            })
            .collect())
    }
}
