use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Master,
    MicMute,
    App(u8),
}

impl Slot {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "master" => Some(Self::Master),
            "mic-mute" => Some(Self::MicMute),
            _ => match s.as_bytes() {
                [b'a', b'p', b'p', b'-', n @ b'1'..=b'8'] => Some(Self::App(n - b'0')),
                _ => None,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Cc,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    pub kind: Kind,
    pub channel: u8,
    pub number: u8,
}

impl Address {
    fn parse(s: &str) -> Option<Self> {
        let mut fields = s.split(':');
        let kind = match fields.next()? {
            "cc" => Kind::Cc,
            "note" => Kind::Note,
            _ => return None,
        };
        fn decimal(s: &str) -> Option<u8> {
            if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            s.parse().ok()
        }
        let channel = decimal(fields.next()?)?;
        let number = decimal(fields.next()?)?;
        if fields.next().is_some()
            || !(1..=16).contains(&channel)
            || number > 127
            || (kind == Kind::Cc && number >= 120)
        {
            return None;
        } // never map channel-mode messages
        Some(Self {
            kind,
            channel,
            number,
        })
    }
    pub(crate) fn encode(self, value: u8) -> [u8; 3] {
        let status = match self.kind {
            Kind::Cc => 0xb0,
            Kind::Note => 0x90,
        };
        [status | (self.channel - 1), self.number, value]
    }
    pub(crate) fn decode(bytes: &[u8]) -> Option<(Self, u8)> {
        let &[status, number, value] = bytes else {
            return None;
        };
        if number > 127 || value > 127 {
            return None;
        }
        let (kind, value) = match status & 0xf0 {
            0xb0 if number < 120 => (Kind::Cc, value),
            0x90 => (Kind::Note, value),
            0x80 => (Kind::Note, 0),
            _ => return None,
        };
        Some((
            Self {
                kind,
                channel: (status & 15) + 1,
                number,
            },
            value,
        ))
    }
}

#[derive(Debug, Clone)]
pub struct Mapping {
    pub input: Address,
    pub feedback: Option<Address>,
}
#[derive(Debug, Clone)]
pub struct Template(pub(crate) BTreeMap<Slot, Mapping>);
impl Template {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 16384 {
            return Err("template exceeds 16 KiB".into());
        }
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l.trim()))
            .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'));
        if lines.next().map(|(_, l)| l) != Some("flowmix-surface 1") {
            return Err("unsupported or missing template version".into());
        }
        let mut slots = BTreeMap::new();
        // An input message can never match an outgoing LED/ring address even if the device
        // echoes bytes much later, after reconnect, or from the other end of a loopback port.
        let mut addresses = BTreeSet::new();
        for (i, l) in lines {
            let f: Vec<_> = l.split_ascii_whitespace().collect();
            let bad = |why: &str| format!("line {i}: {why}");
            if f.len() != 3 {
                return Err(bad("expected slot, input, and feedback or -"));
            }
            let slot = Slot::parse(f[0]).ok_or_else(|| bad("unknown slot"))?;
            let input = Address::parse(f[1]).ok_or_else(|| bad("invalid input"))?;
            if (slot == Slot::MicMute) != (input.kind == Kind::Note) {
                return Err(bad("use Note for mic and CC for levels"));
            }
            let feedback = if f[2] == "-" {
                None
            } else {
                Some(Address::parse(f[2]).ok_or_else(|| bad("invalid feedback"))?)
            };
            if !addresses.insert(input) || feedback.is_some_and(|a| !addresses.insert(a)) {
                return Err(bad("duplicate or overlapping MIDI address"));
            }
            if slots.insert(slot, Mapping { input, feedback }).is_some() {
                return Err(bad("duplicate slot"));
            }
        }
        if slots.is_empty() {
            return Err("template has no bindings".into());
        }
        Ok(Self(slots))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
