use flowmix_midi_surface_lab::{
    Feedback, Indicator, Intent, Session, Slot, Surface, Template, DESK, STRIPS,
};
const MASTER: Slot = Slot::Master;
const MIC: Slot = Slot::MicMute;
fn init() -> (Surface, Session) {
    let mut m = Surface::default();
    let e = m
        .select(Template::parse(DESK).unwrap(), "usb#1", Some("usb#2"))
        .unwrap();
    (m, e)
}
fn vol(m: &mut Surface, e: Session, v: u8) -> Option<Intent> {
    m.input(e, "usb#1", &[0xb0, 7, v])
}
fn note(m: &mut Surface, e: Session, v: u8) -> Option<Intent> {
    m.input(e, "usb#1", &[0x90, 36, v])
}
fn ready(m: &mut Surface, e: Session) {
    assert!(m.observe(e, MASTER, 1, Some(64)));
    assert!(vol(m, e, 64).is_none());
}
fn single(m: &Surface, e: Session) -> Feedback {
    let f = m.feedback(e);
    assert_eq!(f.len(), 1);
    f[0].clone()
}
#[test]
fn builtin_templates_strict() {
    assert_eq!(Template::parse(DESK).unwrap().len(), 2);
    assert_eq!(Template::parse(STRIPS).unwrap().len(), 6);
    assert!(Template::parse(&DESK.replace("\n", "\r\n")).is_ok());
    assert!(Template::parse("flowmix-surface 1\nmaster cc:16:119 -").is_ok());
}
#[test]
fn malformed_templates_never_replace_a_working_mapping() {
    let (mut m, e) = init();
    ready(&mut m, e);
    for body in [
        "",
        "master cc:1:128 -",
        "master cc:1:120 -",
        "master cc:17:7 -",
        "master cc:0:1 -",
        "master cc:+1:1 -",
        "master cc:1:1:2 -",
        "master sysex:1:2 -",
        "master cc:1:2 - extra",
        "mic-mute cc:1:2 -",
        "master note:1:7 -",
        "app-9 cc:1:2 -",
        "master cc:1:7 cc:1:7",
        "master cc:1:7 -\nmaster cc:1:8 -",
        "master cc:1:7 cc:1:8\napp-1 cc:1:8 -",
        "master cc:1:7 cc:1:8\napp-1 cc:1:9 cc:1:8",
        "master cc:1:7 -\napp-1 cc:1:7 -",
    ] {
        assert!(
            Template::parse(&format!("flowmix-surface 1\n{body}")).is_err(),
            "{body}"
        );
    }
    assert!(Template::parse(&" ".repeat(16385)).is_err());
    assert!(Template::parse("flowmix-surface 2\nmaster cc:1:7 -").is_err());
    assert_eq!(vol(&mut m, e, 65).unwrap().value, 65);
}
#[test]
fn disabled_and_attached_without_a_read_are_inert() {
    let (mut m, e) = init();
    assert_eq!(m.indicator(MASTER), Indicator::WaitingForState);
    for i in 0..=127 {
        assert_eq!(vol(&mut m, e, i), None);
    }
    assert!(m.feedback(e).is_empty());
    m.disconnect(e);
    assert_eq!(m.indicator(MASTER), Indicator::Offline);
    assert_eq!(vol(&mut m, e, 80), None);
}
#[test]
fn pickup_near_from_both_sides_never_snaps_on_capture() {
    for (start, near, move_to, ind) in [
        (0, 62, 61, Indicator::Raise),
        (127, 66, 67, Indicator::Lower),
    ] {
        let (mut m, e) = init();
        m.observe(e, MASTER, 1, Some(64));
        assert_eq!(vol(&mut m, e, start), None);
        assert_eq!(m.indicator(MASTER), ind);
        assert_eq!(vol(&mut m, e, near), None);
        assert_eq!(m.indicator(MASTER), Indicator::Tracking);
        assert_eq!(vol(&mut m, e, near), None);
        assert_eq!(vol(&mut m, e, move_to).unwrap().value, move_to);
    }
}
#[test]
fn coarse_crossing_does_not_jump_to_a_distant_value() {
    let (mut m, e) = init();
    m.observe(e, MASTER, 1, Some(64));
    assert_eq!(vol(&mut m, e, 10), None);
    assert_eq!(vol(&mut m, e, 120), None);
    assert_eq!(m.indicator(MASTER), Indicator::Lower);
    assert_eq!(vol(&mut m, e, 65), None);
}
#[test]
fn old_authoritative_reads_are_ignored_and_manual_change_rearms() {
    let (mut m, e) = init();
    ready(&mut m, e);
    let p = vol(&mut m, e, 65).unwrap();
    assert!(m.current(p));
    assert!(!m.observe(e, MASTER, 1, Some(90)));
    assert!(m.current(p));
    m.observe(e, MASTER, 4, Some(25));
    assert!(!m.current(p));
    assert_eq!(m.finish(p, Some((5, 65))), None);
    assert_eq!(vol(&mut m, e, 66), None);
    assert_eq!(m.indicator(MASTER), Indicator::Lower);
}
#[test]
fn serialize_and_coalesce_to_last_physical_input() {
    let (mut m, e) = init();
    ready(&mut m, e);
    let p = vol(&mut m, e, 65).unwrap();
    for v in [66, 67, 68] {
        assert_eq!(vol(&mut m, e, v), None);
    }
    let q = m.finish(p, Some((2, 65))).unwrap();
    assert_eq!((q.base_revision, q.value), (2, 68));
    assert!(!m.current(p));
    assert!(m.current(q));
    m.finish(q, Some((3, 68)));
    assert_eq!(single(&m, e).bytes, [0xb1, 7, 68]);
}
#[test]
fn failed_or_different_readback_never_drains_queued_write() {
    for result in [None, Some((1, 65)), Some((2, 33)), Some((2, 255))] {
        let (mut m, e) = init();
        ready(&mut m, e);
        let p = vol(&mut m, e, 65).unwrap();
        vol(&mut m, e, 120);
        assert_eq!(m.finish(p, result), None);
        assert_ne!(m.indicator(MASTER), Indicator::Tracking);
        assert_eq!(vol(&mut m, e, 120), None);
    }
}
#[test]
fn button_must_release_and_treats_low_velocity_as_press() {
    let (mut m, e) = init();
    m.observe(e, MIC, 1, Some(0));
    assert_eq!(note(&mut m, e, 127), None);
    assert_eq!(note(&mut m, e, 0), None);
    let p = note(&mut m, e, 1).unwrap();
    assert_eq!(p.value, 127);
    assert_eq!(note(&mut m, e, 127), None);
    m.finish(p, Some((2, 127)));
    assert_eq!(m.input(e, "usb#1", &[0x80, 36, 64]), None);
    assert_eq!(note(&mut m, e, 1).unwrap().value, 0);
}
#[test]
fn double_toggle_while_awaiting_readback_has_correct_parity() {
    let (mut m, e) = init();
    m.observe(e, MIC, 1, Some(0));
    note(&mut m, e, 0);
    let p = note(&mut m, e, 127).unwrap();
    note(&mut m, e, 0);
    note(&mut m, e, 90);
    let q = m.finish(p, Some((2, 127))).unwrap();
    assert_eq!(q.value, 0);
    m.finish(q, Some((3, 0)));
    assert_eq!(single(&m, e).bytes, [0x91, 36, 0]);
}
#[test]
fn feedback_only_for_actual_readback_deduplicates_and_retries_unsent() {
    let (mut m, e) = init();
    ready(&mut m, e);
    let p = vol(&mut m, e, 65).unwrap();
    let packet = single(&m, e);
    assert_eq!(packet.bytes, [0xb1, 7, 64]);
    assert_eq!(single(&m, e), packet);
    assert!(m.sent(&packet));
    assert!(m.feedback(e).is_empty());
    m.finish(p, Some((2, 65)));
    let next = single(&m, e);
    assert_eq!(next.bytes, [0xb1, 7, 65]);
    assert!(!m.sent(&packet));
    assert!(m.sent(&next));
    m.observe(e, MASTER, 3, Some(65));
    assert!(m.feedback(e).is_empty());
}
#[test]
fn loss_of_target_blanks_indicator_and_blocks_input() {
    let (mut m, e) = init();
    ready(&mut m, e);
    let lamp = single(&m, e);
    assert!(m.sent(&lamp));
    m.observe(e, MASTER, 2, None);
    assert_eq!(m.indicator(MASTER), Indicator::WaitingForState);
    assert!(vol(&mut m, e, 90).is_none());
    let off = single(&m, e);
    assert_eq!(off.bytes, [0xb1, 7, 0]);
    assert!(m.sent(&off));
    assert!(m.feedback(e).is_empty());
}
#[test]
fn feedback_echo_never_latches_or_dispatches_even_if_delayed() {
    let (mut m, e) = init();
    m.observe(e, MIC, 1, Some(127));
    m.observe(e, MASTER, 1, Some(64));
    let fb = m.feedback(e);
    assert_eq!(fb.len(), 2);
    for _ in 0..3 {
        for p in &fb {
            assert_eq!(m.input(e, "usb#1", &p.bytes), None);
        }
    }
    assert_eq!(m.indicator(MASTER), Indicator::PickUp);
    assert_eq!(m.indicator(MIC), Indicator::AwaitRelease);
}
#[test]
fn disconnect_and_same_port_reconnect_drop_old_callbacks_snapshots_and_sends() {
    let (mut m, e) = init();
    ready(&mut m, e);
    let intent = vol(&mut m, e, 80).unwrap();
    let f = single(&m, e);
    m.disconnect(e);
    let s = m
        .select(Template::parse(DESK).unwrap(), "usb#1", Some("usb#2"))
        .unwrap();
    assert_ne!(e, s);
    assert!(!m.current(intent));
    assert!(!m.observe(e, MASTER, 77, Some(0)));
    assert_eq!(vol(&mut m, e, 30), None);
    assert!(!m.sent(&f));
    assert_eq!(vol(&mut m, s, 0), None);
    m.observe(s, MASTER, 1, Some(100));
    assert_eq!(vol(&mut m, s, 0), None);
    assert_eq!(m.indicator(MASTER), Indicator::Raise);
    m.disconnect(e);
    assert_eq!(m.indicator(MASTER), Indicator::Raise);
}
#[test]
fn no_guessing_ports_and_optional_output() {
    let (mut m, e) = init();
    ready(&mut m, e);
    assert_eq!(m.input(e, "usb#other", &[0xb0, 7, 120]), None);
    assert!(m.select(Template::parse(DESK).unwrap(), "", None).is_err());
    assert_eq!(m.indicator(MASTER), Indicator::Tracking);
    let s = m
        .select(Template::parse(DESK).unwrap(), "usb#1", None)
        .unwrap();
    ready(&mut m, s);
    assert!(vol(&mut m, s, 65).is_some());
    assert!(m.feedback(s).is_empty());
}
#[test]
fn rejects_bad_packets_wrong_channel_and_bad_state_values() {
    let (mut m, e) = init();
    ready(&mut m, e);
    for bytes in [
        &[0xb0, 7, 128][..],
        &[0xb0, 255, 1],
        &[0xb0, 7],
        &[0xf8, 0, 0],
        &[0xb1, 7, 60],
        &[0xb0, 123, 0],
        &[0xf0, 7, 12],
        &[0x90, 7, 120],
    ] {
        assert_eq!(m.input(e, "usb#1", bytes), None);
    }
    assert!(!m.observe(e, MASTER, 2, Some(128)));
    assert!(!m.observe(e, MIC, 2, Some(40)));
    assert_eq!(m.indicator(MASTER), Indicator::Tracking);
    assert!(vol(&mut m, e, 65).is_some());
}
#[test]
fn old_send_which_actually_reached_wire_is_corrected_even_after_level_returns() {
    let (mut m, e) = init();
    ready(&mut m, e);
    let initial = single(&m, e);
    assert!(m.sent(&initial));
    m.observe(e, MASTER, 2, Some(90));
    let late = single(&m, e);
    m.observe(e, MASTER, 3, Some(64));
    assert!(m.feedback(e).is_empty());
    assert!(!m.sent(&late));
    let corrected = single(&m, e);
    assert_eq!(corrected.bytes, [0xb1, 7, 64]);
    assert!(m.sent(&corrected));
}
#[test]
fn old_send_to_a_now_unavailable_slot_is_blanked() {
    let (mut m, e) = init();
    ready(&mut m, e);
    let late = single(&m, e);
    m.observe(e, MASTER, 2, None);
    assert!(!m.sent(&late));
    let blank = single(&m, e);
    assert_eq!(blank.bytes, [0xb1, 7, 0]);
}
#[test]
fn pickup_for_every_possible_initial_state_and_knob_position() {
    for target in 0u8..=127 {
        for knob in 0u8..=127 {
            let (mut m, e) = init();
            m.observe(e, MASTER, 1, Some(target));
            assert_eq!(vol(&mut m, e, knob), None);
            assert_eq!(
                m.indicator(MASTER) == Indicator::Tracking,
                knob.abs_diff(target) <= 2
            );
        }
    }
}
#[test]
fn unavailable_app_does_not_fall_back_to_master() {
    let mut m = Surface::default();
    let e = m
        .select(Template::parse(STRIPS).unwrap(), "usb#1", None)
        .unwrap();
    ready(&mut m, e);
    assert_eq!(m.input(e, "usb#1", &[0xb0, 16, 80]), None);
    assert_eq!(m.indicator(Slot::App(1)), Indicator::WaitingForState);
    assert_eq!(m.indicator(MASTER), Indicator::Tracking);
}
