use flowmix_midi_surface_lab::{Slot, Surface, Template, DESK};
fn main() {
    let mut m = Surface::default();
    let session = m
        .select(Template::parse(DESK).unwrap(), "mock-in", Some("mock-out"))
        .unwrap();
    m.observe(session, Slot::Master, 1, Some(80));
    for n in [10, 70, 80, 81] {
        let intent = m.input(session, "mock-in", &[0xb0, 7, n]);
        println!(
            "knob {n}: {:?}, {:?}",
            m.indicator(Slot::Master),
            intent.map(|i| i.value)
        );
        if let Some(i) = intent {
            m.finish(i, Some((2, i.value)));
        }
    }
    for p in m.feedback(session) {
        println!("mock feedback {}: {:?}", p.output, p.bytes);
        m.sent(&p);
    }
    m.disconnect(session);
    println!("No MIDI or audio devices were opened.");
}
