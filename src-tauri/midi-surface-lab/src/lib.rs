//! Offline control-surface prototype. No native handles, clocks, files, IPC or audio calls.
mod template;
use std::collections::BTreeMap;
pub use template::{Address, Kind, Slot, Template};

pub const DESK: &str = include_str!("../templates/desk-2.surface");
pub const STRIPS: &str = include_str!("../templates/strips-4.surface");
const NEAR: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Session(u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Intent {
    pub session: Session,
    pub slot: Slot,
    pub base_revision: u64,
    pub value: u8,
    id: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Feedback {
    pub output: String,
    pub bytes: [u8; 3],
    pub session: Session,
    pub slot: Slot,
    revision: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Indicator {
    Offline,
    WaitingForState,
    AwaitRelease,
    ArmedButton,
    PickUp,
    Raise,
    Lower,
    Tracking,
}

#[derive(Default)]
struct Axis {
    state: Option<u8>,
    rev: Option<u64>,
    physical: Option<u8>,
    captured: bool,
    released: bool,
    pending: Option<Intent>,
    queued: Option<u8>,
    sent: Option<u8>,
}
impl Axis {
    fn rearm(&mut self) {
        self.physical = None;
        self.captured = false;
        self.released = false;
        self.pending = None;
        self.queued = None;
    }
}
struct Connection {
    input: String,
    output: Option<String>,
    template: Template,
    axes: BTreeMap<Slot, Axis>,
}

#[derive(Default)]
pub struct Surface {
    epoch: u64,
    serial: u64,
    connection: Option<Connection>,
}
impl Surface {
    /// Explicit selection only. Port IDs are opaque per-connection tokens, not guessed names.
    pub fn select(
        &mut self,
        template: Template,
        input: &str,
        output: Option<&str>,
    ) -> Result<Session, &'static str> {
        let valid = |id: &str| {
            !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(|c| c.is_control())
        };
        if !valid(input) || output.is_some_and(|s| !valid(s)) {
            return Err("select explicit valid port IDs");
        }
        let epoch = self
            .epoch
            .checked_add(1)
            .ok_or("session counter exhausted")?;
        let axes = template.0.keys().map(|&s| (s, Axis::default())).collect();
        self.epoch = epoch;
        self.connection = Some(Connection {
            input: input.to_owned(),
            output: output.map(str::to_owned),
            template,
            axes,
        });
        Ok(Session(epoch))
    }
    pub fn disconnect(&mut self, session: Session) {
        if self.epoch == session.0 {
            self.connection = None;
        }
    }
    fn axis_mut(&mut self, session: Session, slot: Slot) -> Option<&mut Axis> {
        if self.epoch != session.0 {
            return None;
        }
        self.connection.as_mut()?.axes.get_mut(&slot)
    }
    pub fn indicator(&self, slot: Slot) -> Indicator {
        let Some(a) = self.connection.as_ref().and_then(|c| c.axes.get(&slot)) else {
            return Indicator::Offline;
        };
        let Some(v) = a.state else {
            return Indicator::WaitingForState;
        };
        if slot == Slot::MicMute {
            return if a.released {
                Indicator::ArmedButton
            } else {
                Indicator::AwaitRelease
            };
        }
        if a.captured {
            Indicator::Tracking
        } else {
            match a.physical {
                None => Indicator::PickUp,
                Some(p) if p < v => Indicator::Raise,
                Some(_) => Indicator::Lower,
            }
        }
    }
    fn valid(slot: Slot, v: u8) -> bool {
        v <= 127 && (slot != Slot::MicMute || v == 0 || v == 127)
    }
    /// External authoritative state. None invalidates absent/stale audio targets. Revisions
    /// originate at the authority and must increase per slot for every mutation.
    pub fn observe(&mut self, session: Session, slot: Slot, rev: u64, value: Option<u8>) -> bool {
        if value.is_some_and(|v| !Self::valid(slot, v)) {
            return false;
        }
        let Some(a) = self.axis_mut(session, slot) else {
            return false;
        };
        if a.rev.is_some_and(|n| n >= rev) {
            return false;
        }
        if a.state != value || a.pending.is_some() {
            a.rearm();
        }

        a.state = value;
        a.rev = Some(rev);
        true
    }
    fn propose(&mut self, session: Session, slot: Slot, value: u8) -> Option<Intent> {
        let id = self.serial.checked_add(1)?;
        let a = self.axis_mut(session, slot)?;
        if a.pending.is_some() {
            a.queued = Some(value);
            return None;
        }
        if Some(value) == a.state {
            return None;
        }
        let intent = Intent {
            session,
            slot,
            base_revision: a.rev?,
            value,
            id,
        };
        a.pending = Some(intent);
        self.serial = id;
        Some(intent)
    }
    pub fn input(&mut self, session: Session, source: &str, bytes: &[u8]) -> Option<Intent> {
        let c = self.connection.as_ref()?;
        if session.0 != self.epoch || c.input != source {
            return None;
        }
        let (addr, p) = Address::decode(bytes)?;
        let slot = *c.template.0.iter().find(|(_, m)| m.input == addr)?.0;
        let a = self.axis_mut(session, slot)?;
        let value = a.state?;
        if slot == Slot::MicMute {
            if p == 0 {
                a.released = true;
                return None;
            }
            if !std::mem::take(&mut a.released) {
                return None;
            }
            // Debounce positive Note On, and toggle relative to the most recent explicit intent.
            let now = a
                .queued
                .or_else(|| a.pending.map(|i| i.value))
                .unwrap_or(value);
            return self.propose(session, slot, 127 - now);
        }
        let prev = a.physical.replace(p);
        if !a.captured {
            // Never dispatch an absolute value on engagement. A coarse jump across the target
            // outside the pickup window is NOT close enough. The user can ease back.
            if p.abs_diff(value) <= NEAR {
                a.captured = true;
            }
            return None;
        }
        if prev == Some(p) {
            return None;
        }
        self.propose(session, slot, p)
    }
    /// The caller checks this immediately before applying an intent, *and* atomically checks
    /// current target identity plus base_revision at the audio boundary. Never guess a target.
    pub fn current(&self, i: Intent) -> bool {
        self.epoch == i.session.0
            && self
                .connection
                .as_ref()
                .and_then(|c| c.axes.get(&i.slot))
                .is_some_and(|a| a.pending == Some(i) && a.rev == Some(i.base_revision))
    }
    /// Accept only the pending token and post-write authoritative revision/readback.
    /// On any failure wait for a fresh observation, without feedback about unconfirmed state.
    pub fn finish(&mut self, i: Intent, confirmed: Option<(u64, u8)>) -> Option<Intent> {
        if !self.current(i) {
            return None;
        }
        let a = self.axis_mut(i.session, i.slot)?;
        let Some((rev, v)) =
            confirmed.filter(|(r, v)| *r > i.base_revision && Self::valid(i.slot, *v))
        else {
            a.rearm();
            a.state = None;
            return None;
        };
        let next = a.queued.take();
        a.pending = None;
        a.rev = Some(rev);
        a.state = Some(v);
        if v != i.value {
            a.rearm();
            return None;
        }
        next.and_then(|n| self.propose(i.session, i.slot, n))
    }
    /// Snapshot of unsent indicators (at most one per bound slot). Caller decides rate and
    /// acknowledges only actual successful sends. No live MIDI output in this crate.
    pub fn feedback(&self, session: Session) -> Vec<Feedback> {
        let Some(c) = self.connection.as_ref().filter(|_| session.0 == self.epoch) else {
            return Vec::new();
        };
        let Some(output) = &c.output else {
            return Vec::new();
        };
        c.template
            .0
            .iter()
            .filter_map(|(&slot, m)| {
                let a = c.axes.get(&slot)?;
                let (Some(addr), Some(rev)) = (m.feedback, a.rev) else {
                    return None;
                };
                let value = a.state.or_else(|| a.sent.map(|_| 0))?;
                (a.sent != Some(value)).then(|| Feedback {
                    slot,
                    output: output.clone(),
                    bytes: addr.encode(value),
                    session,
                    revision: rev,
                })
            })
            .collect()
    }
    pub fn sent(&mut self, packet: &Feedback) -> bool {
        // A successful send may complete after a newer audio snapshot. Remember what
        // actually reached the wire, even if stale, so the next refresh corrects it.
        let Some(c) = self
            .connection
            .as_mut()
            .filter(|_| self.epoch == packet.session.0)
        else {
            return false;
        };
        let Some(addr) = c.template.0.get(&packet.slot).and_then(|b| b.feedback) else {
            return false;
        };
        let v = packet.bytes[2];
        if c.output.as_deref() != Some(&packet.output)
            || !Self::valid(packet.slot, v)
            || packet.bytes != addr.encode(v)
        {
            return false;
        }
        let Some(a) = c.axes.get_mut(&packet.slot) else {
            return false;
        };
        let current = a.rev == Some(packet.revision) && a.state.unwrap_or(0) == v;
        a.sent = Some(v);
        current
    }
}
