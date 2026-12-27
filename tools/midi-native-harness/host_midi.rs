use crate::models::MidiDeviceInfo;
use std::sync::{Arc,atomic::AtomicBool,mpsc::SyncSender};
struct RawMidiMsg{packed:usize,received_at:std::time::Instant}
struct OpenMidiDevice{closed:Arc<AtomicBool>}
impl OpenMidiDevice{fn open(_:&MidiDeviceInfo,_:&SyncSender<RawMidiMsg>)->Option<Self>{panic!("test must not open inputs");}}
fn list_midi_input_devices()->Vec<MidiDeviceInfo>{panic!("test must not enumerate inputs");}
#[path="../../src-tauri/src/midi_surface.rs"] pub(crate) mod surface;
