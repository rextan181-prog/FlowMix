//! Experimental WinMM adapter. Session-only opt in, never auto-select/persist a port.
use super::{list_midi_input_devices, OpenMidiDevice, RawMidiMsg};
use crate::{audio_engine::AudioHandle, models::MidiDeviceInfo};
use midi_surface::{Session, Slot, Surface, Template, DESK, STRIPS};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    mpsc::{self, Receiver},
    Arc,
};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::{
    midiOutClose, midiOutGetDevCapsW, midiOutGetID, midiOutGetNumDevs, midiOutOpen,
    midiOutShortMsg, CALLBACK_NULL, HMIDIOUT, MIDIOUTCAPSW,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Target {
    Master,
    Mic,
    App(String),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Reading {
    pub identity: Vec<String>,
    pub raw: u32,
    pub value: u8,
}
pub(crate) type Readings = BTreeMap<Slot, Option<Reading>>;
pub(crate) struct CheckedWrite {
    pub lease: Arc<Mutex<u64>>,
    pub generation: u64,
    pub target: Target,
    pub expected: Reading,
    pub value: u8,
}
pub(crate) struct AudioRequest {
    pub targets: BTreeMap<Slot, Target>,
    pub write: Option<CheckedWrite>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Port {
    pub id: u32,
    pub name: String,
}
#[derive(Serialize)]
pub(crate) struct Ports {
    inputs: Vec<Port>,
    outputs: Vec<Port>,
}
fn inputs() -> Vec<Port> {
    list_midi_input_devices()
        .into_iter()
        .map(|d| Port {
            id: d.id,
            name: d.name,
        })
        .collect()
}
fn output_at(id: u32) -> Option<Port> {
    let mut caps = MIDIOUTCAPSW::default();
    if unsafe {
        midiOutGetDevCapsW(
            id as usize,
            &mut caps,
            std::mem::size_of::<MIDIOUTCAPSW>() as u32,
        )
    } != 0
    {
        return None;
    }
    // Only MIDI hardware ports, not software synths, mapper or wavetable devices.
    if caps.wTechnology != 1 {
        return None;
    }
    let wide = caps.szPname;
    let name =
        String::from_utf16_lossy(&wide[..wide.iter().position(|v| *v == 0).unwrap_or(wide.len())])
            .trim()
            .to_owned();
    (!name.is_empty()).then_some(Port { id, name })
}
fn outputs() -> Vec<Port> {
    (0..unsafe { midiOutGetNumDevs() })
        .filter_map(output_at)
        .collect()
}
pub(crate) fn ports() -> Ports {
    Ports {
        inputs: inputs(),
        outputs: outputs(),
    }
}
fn unique(selected: &Port, available: &[Port]) -> bool {
    available.iter().any(|p| p == selected)
        && available.iter().filter(|p| p.name == selected.name).count() == 1
}
#[cfg(test)]
mod tests {
    use super::*;
    fn port(id: u32, name: &str) -> Port {
        Port {
            id,
            name: name.into(),
        }
    }
    fn opt() -> Options {
        Options {
            input: port(2, "desk"),
            output: None,
            template: "desk".into(),
            apps: vec![],
        }
    }
    #[test]
    fn no_guess_by_name_or_current_index() {
        let p = port(2, "desk");
        assert!(unique(&p, std::slice::from_ref(&p)));
        for items in [
            vec![port(3, "desk")],
            vec![port(2, "other")],
            vec![p.clone(), port(3, "desk")],
            vec![],
        ] {
            assert!(!unique(&p, &items));
        }
    }
    #[test]
    fn templates_and_app_slots_validate_before_replacement() {
        let ctl = Control::default();
        assert!(!ctl.status().selected);
        ctl.configure(Some(opt())).unwrap();
        let orig = ctl.state.lock().seq;
        for (name, apps) in [
            ("unknown", vec![]),
            ("desk", vec![Some("a".into())]),
            ("strips", vec![Some("a".into()); 2]),
            ("strips", vec![None; 5]),
            ("strips", vec![Some("\n".into())]),
        ] {
            let mut o = opt();
            o.template = name.into();
            o.apps = apps;
            assert!(ctl.configure(Some(o)).is_err());
        }
        assert_eq!(ctl.state.lock().seq, orig);
        assert!(ctl.status().selected);
    }
    #[test]
    fn stop_invalidates_old_output_and_old_status_without_opening_ports() {
        let ctl = Control::default();
        let s = ctl.configure(Some(opt())).unwrap();
        assert_eq!(s.phase, "opening");
        let gen = ctl.state.lock().seq;
        ctl.configure(None).unwrap();
        assert_ne!(*ctl.lease.lock(), gen);
        ctl.publish(gen, "active", "old", BTreeMap::new());
        assert!(!ctl.status().selected);
        assert_eq!(ctl.status().phase, "off");
    }
    #[test]
    fn only_explicit_strip_assignments_are_targets() {
        let mut o = opt();
        o.template = "strips".into();
        o.apps = vec![None, Some("music".into())];
        let p = o.validate().unwrap();
        assert_eq!(p.targets.len(), 3);
        assert!(!p.targets.contains_key(&Slot::App(1)));
        assert_eq!(
            p.targets.get(&Slot::App(2)),
            Some(&Target::App("music".into()))
        );
        assert!(p.output.is_none());
    }
}
struct Output {
    handle: HMIDIOUT,
    port: Port,
}
impl Output {
    fn open(port: Port) -> Result<Self, String> {
        if !unique(&port, &outputs()) {
            return Err("MIDI output is missing or ambiguous".into());
        }
        let mut h = HMIDIOUT::default();
        if unsafe { midiOutOpen(&mut h, port.id, None, None, CALLBACK_NULL) } != 0 || h.is_invalid()
        {
            return Err("MIDI output could not be opened".into());
        }
        let opened = Self { handle: h, port };
        let mut actual = u32::MAX;
        if unsafe { midiOutGetID(opened.handle, &mut actual) } != 0
            || actual != opened.port.id
            || !unique(&opened.port, &outputs())
        {
            return Err("MIDI output changed while opening".into());
        }
        Ok(opened)
    }
    fn send(&self, bytes: [u8; 3]) -> Result<(), String> {
        if !matches!(bytes[0] & 0xf0, 0x90 | 0xb0)
            || bytes[1] > 127
            || bytes[2] > 127
            || (bytes[0] & 0xf0 == 0xb0 && bytes[1] >= 120)
        {
            return Err("invalid surface feedback".into());
        }
        let packed = u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16);
        if unsafe { midiOutShortMsg(self.handle, packed) } != 0 {
            Err("MIDI feedback failed; reselect the port".into())
        } else {
            Ok(())
        }
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            let _ = midiOutClose(self.handle);
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Options {
    input: Port,
    output: Option<Port>,
    template: String,
    apps: Vec<Option<String>>,
}
struct Plan {
    input: Port,
    output: Option<Port>,
    template: Template,
    targets: BTreeMap<Slot, Target>,
}
impl Options {
    fn validate(self) -> Result<Plan, String> {
        if self.apps.len() > 4 {
            return Err("at most four app slots".into());
        }
        let mut targets = BTreeMap::new();
        targets.insert(Slot::Master, Target::Master);
        targets.insert(Slot::MicMute, Target::Mic);
        let mut seen = BTreeSet::new();
        let tpl = match self.template.as_str() {
            "desk" => DESK,
            "strips" => STRIPS,
            _ => return Err("unknown controller template".into()),
        };
        for (n, key) in self.apps.into_iter().enumerate() {
            if let Some(key) = key {
                if self.template != "strips"
                    || key.len() > 1024
                    || key.trim().is_empty()
                    || key.chars().any(|c| c.is_control())
                    || !seen.insert(key.clone())
                {
                    return Err("invalid or duplicate explicit app slot".into());
                }
                targets.insert(Slot::App(n as u8 + 1), Target::App(key));
            }
        }
        let valid = |p: &Port| {
            p.name.len() <= 256
                && !p.name.trim().is_empty()
                && !p.name.chars().any(|c| c.is_control())
        };
        if !valid(&self.input) || self.output.as_ref().is_some_and(|p| !valid(p)) {
            return Err("invalid MIDI port".into());
        }
        Ok(Plan {
            input: self.input,
            output: self.output,
            template: Template::parse(tpl)?,
            targets,
        })
    }
}
#[derive(Default, Clone, Serialize)]
pub(crate) struct Status {
    selected: bool,
    phase: String,
    detail: String,
    indicators: BTreeMap<String, String>,
}
#[derive(Default)]
struct Shared {
    seq: u64,
    desired: Option<Arc<Plan>>,
    status: Status,
}
#[derive(Clone, Default)]
pub(crate) struct Control {
    state: Arc<Mutex<Shared>>,
    lease: Arc<Mutex<u64>>,
}
impl Control {
    pub(crate) fn configure(&self, opts: Option<Options>) -> Result<Status, String> {
        let desired = opts.map(|o| o.validate().map(Arc::new)).transpose()?;
        let mut s = self.state.lock();
        let next = s.seq.checked_add(1).ok_or("selection counter exhausted")?;
        *self.lease.lock() = next;
        s.seq = next;
        s.desired = desired;
        s.status = Status {
            selected: s.desired.is_some(),
            phase: if s.desired.is_some() {
                "opening"
            } else {
                "off"
            }
            .into(),
            ..Default::default()
        };
        Ok(s.status.clone())
    }
    pub(crate) fn status(&self) -> Status {
        self.state.lock().status.clone()
    }
    fn publish(&self, seq: u64, phase: &str, detail: &str, indicators: BTreeMap<String, String>) {
        let mut s = self.state.lock();
        if s.seq == seq {
            s.status = Status {
                selected: s.desired.is_some(),
                phase: phase.into(),
                detail: detail.into(),
                indicators,
            };
        }
    }
}

struct Live {
    plan: Arc<Plan>,
    epoch: u64,
    model: Surface,
    session: Session,
    _input: OpenMidiDevice,
    rx: Receiver<RawMidiMsg>,
    out: Option<Output>,
    last: Readings,
    rev: u64,
    scan: Instant,
    sample: Instant,
    accepted_after: Instant,
    feedback: Instant,
}
impl Live {
    fn open(plan: Arc<Plan>, epoch: u64) -> Result<Self, String> {
        if !unique(&plan.input, &inputs()) {
            return Err("MIDI input is missing or ambiguous".into());
        }
        let (tx, rx) = mpsc::sync_channel(256);
        let input = OpenMidiDevice::open(
            &MidiDeviceInfo {
                id: plan.input.id,
                name: plan.input.name.clone(),
            },
            &tx,
        )
        .ok_or("MIDI input could not be opened")?;
        if !unique(&plan.input, &inputs()) {
            return Err("MIDI input changed while opening".into());
        }
        let out = plan.output.clone().map(Output::open).transpose()?;
        let mut model = Surface::default();
        let session = model.select(
            plan.template.clone(),
            "selected-in",
            out.as_ref().map(|_| "selected-out"),
        )?;
        let now = Instant::now();
        Ok(Self {
            plan,
            epoch,
            model,
            session,
            _input: input,
            rx,
            out,
            last: Default::default(),
            rev: 0,
            scan: now,
            sample: now - Duration::from_secs(1),
            feedback: now - Duration::from_secs(1),
            accepted_after: now,
        })
    }
    fn next(&mut self) -> Result<u64, String> {
        self.rev = self.rev.checked_add(1).ok_or("state counter exhausted")?;
        Ok(self.rev)
    }
    fn process(&mut self, audio: &AudioHandle, ctl: &Control) -> Result<(), String> {
        if self
            ._input
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err("MIDI input closed; reselect manually".into());
        }
        let now = Instant::now();
        if now.duration_since(self.scan) >= Duration::from_millis(650) {
            self.scan = now;
            if !unique(&self.plan.input, &inputs())
                || self
                    .plan
                    .output
                    .as_ref()
                    .is_some_and(|p| !unique(p, &outputs()))
            {
                return Err("MIDI port disconnected or changed; reselect manually".into());
            }
        }
        if now.duration_since(self.sample) >= Duration::from_millis(250) {
            self.sample = now;
            let state = tauri::async_runtime::block_on(audio.midi_surface_io(AudioRequest {
                targets: self.plan.targets.clone(),
                write: None,
            }))?;
            self.refresh(state)?;
        }
        // Preserve button edges but bound per-wake work. Coalesce only contiguous absolute CC.
        let mut batch = Vec::<(Instant, [u8; 3])>::new();
        if let Ok(msg) = self.rx.recv_timeout(Duration::from_millis(12)) {
            for raw in std::iter::once(msg).chain(self.rx.try_iter().take(31)) {
                let data = [
                    raw.packed as u8,
                    (raw.packed >> 8) as u8,
                    (raw.packed >> 16) as u8,
                ];
                if data[0] & 0xf0 == 0xb0 && batch.last().is_some_and(|(_, b)| b[..2] == data[..2])
                {
                    let i = batch.len() - 1;
                    batch[i] = (raw.received_at, data);
                } else {
                    batch.push((raw.received_at, data));
                }
            }
        }
        for (arrived, bytes) in batch {
            if arrived < self.accepted_after {
                continue;
            }
            if *ctl.lease.lock() != self.epoch {
                return Ok(());
            }
            if let Some(intent) = self.model.input(self.session, "selected-in", &bytes) {
                let slot = intent.slot;
                let Some(target) = self.plan.targets.get(&slot).cloned() else {
                    continue;
                };
                let Some(expected) = self.last.get(&slot).cloned().flatten() else {
                    self.model.finish(intent, None);
                    continue;
                };
                let request = AudioRequest {
                    targets: self.plan.targets.clone(),
                    write: Some(CheckedWrite {
                        lease: ctl.lease.clone(),
                        generation: self.epoch,
                        target,
                        expected: expected.clone(),
                        value: intent.value,
                    }),
                };
                match tauri::async_runtime::block_on(audio.midi_surface_io(request)) {
                    Ok(readings) => {
                        let r = readings.get(&slot).cloned().flatten();
                        let rev = self.next()?;
                        let reply = r
                            .as_ref()
                            .filter(|v| v.identity == expected.identity)
                            .map(|v| (rev, v.value));
                        self.model.finish(intent, reply);
                        if reply.is_some() {
                            self.last.insert(slot, r);
                        } else {
                            self.last.remove(&slot);
                        }
                        self.refresh(readings)?;
                    }
                    Err(_) => {
                        self.model.finish(intent, None);
                        self.last.remove(&slot);
                    }
                }
            }
        }
        if self.feedback.elapsed() >= Duration::from_millis(32) {
            self.feedback = Instant::now();
            if let Some(out) = &self.out {
                let live = ctl.lease.lock();
                if *live != self.epoch {
                    return Ok(());
                }
                for packet in self.model.feedback(self.session) {
                    out.send(packet.bytes)?;
                    self.model.sent(&packet);
                }
            }
            let indicators = self
                .plan
                .targets
                .keys()
                .map(|&s| (format!("{s:?}"), format!("{:?}", self.model.indicator(s))))
                .collect();
            ctl.publish(self.epoch, "active", "", indicators);
        }
        Ok(())
    }
    fn refresh(&mut self, state: Readings) -> Result<(), String> {
        for (slot, read) in state {
            if self.last.get(&slot) == Some(&read) {
                continue;
            }
            // A physical input already queued against an older snapshot/route must not
            // become an action against the newly observed one.
            self.accepted_after = Instant::now();
            let old = self.last.get(&slot).and_then(|v| v.as_ref());
            // Even a change inside one MIDI step can be a manual change; never keep pickup
            // against a replacement endpoint or session at coincidentally the same volume.
            if old.is_some() && read.is_some() {
                let r = self.next()?;
                self.model.observe(self.session, slot, r, None);
            }
            let r = self.next()?;
            self.model
                .observe(self.session, slot, r, read.as_ref().map(|v| v.value));
            self.last.insert(slot, read);
        }
        Ok(())
    }
}
pub(crate) struct Runner {
    ctl: Control,
    seen: Option<u64>,
    live: Option<Live>,
}
impl Runner {
    pub(crate) fn new(ctl: Control) -> Self {
        Self {
            ctl,
            seen: None,
            live: None,
        }
    }
    pub(crate) fn selected(&self) -> bool {
        self.ctl.state.lock().desired.is_some()
    }
    pub(crate) fn release(&mut self) -> bool {
        self.live = None;
        self.seen.take().is_some()
    }
    pub(crate) fn step(&mut self, audio: &AudioHandle, midi_enabled: bool) {
        let (seq, plan) = {
            let s = self.ctl.state.lock();
            (s.seq, s.desired.clone())
        };
        let Some(plan) = plan else {
            return;
        };
        if !midi_enabled {
            self.live = None;
            self.seen = Some(seq);
            self.ctl.publish(
                seq,
                "stopped",
                "MIDI bypassed; reselect to start",
                BTreeMap::new(),
            );
            std::thread::sleep(Duration::from_millis(40));
            return;
        }
        if self.seen != Some(seq) {
            self.live = None;
            self.seen = Some(seq);
            match Live::open(plan, seq) {
                Ok(live) => self.live = Some(live),
                Err(e) => self.ctl.publish(seq, "stopped", &e, BTreeMap::new()),
            }
        }
        if let Some(l) = &mut self.live {
            if let Err(e) = l.process(audio, &self.ctl) {
                self.live = None;
                self.ctl.publish(seq, "stopped", &e, BTreeMap::new());
            }
        } else {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}
