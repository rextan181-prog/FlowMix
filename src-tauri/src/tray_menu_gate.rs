//! Small state machine for the tray's native fallback. All window/menu mutations
//! are dispatched on the UI thread after one of these exclusive transitions.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Idle,
    Waiting(u64, (f64, f64)),
    Visible(u64, (f64, f64)),
    NativePending,
    Native,
}

pub(crate) struct Gate {
    seq: u64,
    phase: Phase,
}

impl Gate {
    pub(crate) const fn new() -> Self {
        Self { seq: 0, phase: Phase::Idle }
    }
    pub(crate) fn fallback(&self) -> bool {
        matches!(self.phase, Phase::NativePending | Phase::Native)
    }
    pub(crate) fn native_attached(&self) -> bool { self.phase == Phase::Native }

    /// Prevent late custom-window acknowledgements from reopening a dead WebView.
    /// A native menu request does not yet mean that Windows attached the menu.
    pub(crate) fn request_native(&mut self) {
        if !self.fallback() { self.phase = Phase::NativePending; }
    }

    /// Call only after a successful Windows set_menu(), including a later retry.
    pub(crate) fn force_native(&mut self) -> bool {
        if self.native_attached() { return false; }
        self.phase = Phase::Native;
        true
    }

    /// An attachment error leaves a synchronous one-shot user retry available.
    pub(crate) fn native_attach_failed(&mut self) {
        self.phase = Phase::NativePending;
    }
    pub(crate) fn begin(&mut self, anchor: (f64, f64)) -> Option<u64> {
        if self.fallback() { return None; }
        self.seq = self.seq.wrapping_add(1);
        self.phase = Phase::Waiting(self.seq, anchor);
        Some(self.seq)
    }
    /// A repeated acknowledgement while the same menu is visible may resize it.
    pub(crate) fn acknowledge(&mut self, seq: u64) -> Option<(f64, f64)> {
        match self.phase {
            Phase::Waiting(s, anchor) | Phase::Visible(s, anchor) if s == seq => {
                self.phase = Phase::Visible(seq, anchor);
                Some(anchor)
            }
            _ => None,
        }
    }
    pub(crate) fn expire(&mut self, seq: u64) -> bool {
        if matches!(self.phase, Phase::Waiting(s, _) if s == seq) {
            self.phase = Phase::NativePending; // no custom retries; native attach still unconfirmed
            true
        } else { false }
    }
    pub(crate) fn dismiss(&mut self, seq: u64) -> bool {
        if matches!(self.phase, Phase::Visible(s, _) if s == seq) {
            self.phase = Phase::Idle; true
        } else { false }
    }
    pub(crate) fn hide_visible(&mut self) {
        if matches!(self.phase, Phase::Visible(..)) { self.phase = Phase::Idle; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeout_and_ack_are_mutually_exclusive_and_native_is_sticky() {
        let mut g = Gate::new();
        let a = g.begin((1., 2.)).unwrap();
        assert!(g.expire(a));
        assert_eq!(g.acknowledge(a), None);
        assert!(g.fallback());
        assert_eq!(g.begin((3., 4.)), None);
        assert!(!g.expire(a));
        assert!(!g.dismiss(a));
    }
    #[test]
    fn timeout_native_attachment_failure_remains_retryable_after_browser_death() {
        let mut g = Gate::new();
        let seq = g.begin((0., 0.)).unwrap();
        assert!(g.expire(seq));
        assert!(g.fallback());
        assert!(!g.native_attached());
        g.native_attach_failed();
        // Confirmed browser death must not mistake the old timeout for a
        // successful Windows attachment.
        g.request_native();
        assert!(!g.native_attached());
        assert!(g.acknowledge(seq).is_none());
        assert!(g.begin((1., 1.)).is_none());
        // Explicit right-click retries attachment; only success latches it.
        g.native_attach_failed();
        assert!(!g.native_attached());
        assert!(g.force_native());
        assert!(g.native_attached());
        assert!(!g.force_native());
        // A later menu reconstruction can fail too; retry remains possible.
        g.native_attach_failed();
        assert!(g.fallback());
        assert!(!g.native_attached());
        assert!(g.force_native());
    }

    #[test]
    fn stale_timers_and_acks_do_not_affect_new_menu() {
        let mut g = Gate::new();
        let a = g.begin((1., 2.)).unwrap();
        let b = g.begin((3., 4.)).unwrap();
        assert!(!g.expire(a));
        assert_eq!(g.acknowledge(a), None);
        assert_eq!(g.acknowledge(b), Some((3., 4.)));
        assert!(!g.expire(b));
        assert_eq!(g.acknowledge(b), Some((3., 4.)));
        assert!(!g.dismiss(a));
        assert!(g.dismiss(b));
        assert_eq!(g.acknowledge(b), None);
        assert!(!g.expire(b));
    }
    #[test]
    fn confirmed_browser_exit_forces_native_from_every_custom_phase() {
        for phase in 0..3 {
            let mut g = Gate::new();
            let seq = if phase == 0 { None } else {
                Some(g.begin((0., 0.)).unwrap())
            };
            if phase == 2 { assert!(g.acknowledge(seq.unwrap()).is_some()); }
            assert!(g.force_native());
            assert!(g.fallback());
            assert!(!g.force_native());
            assert!(g.begin((1., 2.)).is_none());
            if let Some(seq) = seq {
                assert!(g.acknowledge(seq).is_none());
                assert!(!g.expire(seq));
                assert!(!g.dismiss(seq));
            }
            g.hide_visible();
            assert!(g.fallback());
        }
    }

    #[test]
    fn focus_loss_cannot_reopen_from_late_resize() {
        let mut g = Gate::new();
        let a = g.begin((0., 0.)).unwrap();
        g.acknowledge(a);
        g.hide_visible();
        assert_eq!(g.acknowledge(a), None);
        assert!(!g.expire(a));
    }
}
