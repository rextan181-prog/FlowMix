//! Pure scheduling policy for the optional click-through HUD. All native calls stay on the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticket {
    generation: u64,
    sequence: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Tick {
    Stop,
    Wait,
    Dispatch(Ticket),
}

pub(crate) struct Poll {
    active: bool,
    worker: bool,
    generation: u64,
    sequence: u64,
    pending: Option<Ticket>,
}

impl Poll {
    pub(crate) const fn new() -> Self {
        Self {
            active: false,
            worker: false,
            generation: 0,
            sequence: 0,
            pending: None,
        }
    }

    /// True exactly once per worker lifetime: the caller must start its async timer.
    pub(crate) fn configure(&mut self, active: bool) -> bool {
        if self.active != active {
            self.generation = self.generation.wrapping_add(1);
            self.active = active;
        }
        let start = active && !self.worker;
        if start {
            self.worker = true;
        }
        start
    }

    pub(crate) fn active(&self) -> bool {
        self.active
    }

    pub(crate) fn tick(&mut self, stopping: bool) -> Tick {
        if stopping {
            self.configure(false);
        }
        if !self.active || !self.worker {
            self.worker = false;
            return Tick::Stop;
        }
        if self.pending.is_some() {
            return Tick::Wait;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let token = Ticket {
            generation: self.generation,
            sequence: self.sequence,
        };
        self.pending = Some(token);
        Tick::Dispatch(token)
    }

    /// Clear a matching reservation even on failed dispatch. Old callbacks cannot sample
    /// Ctrl for a newer HUD mode or clear a newer generation's pending reservation.
    pub(crate) fn take_dispatch(&mut self, token: Ticket) -> bool {
        if self.pending != Some(token) {
            return false;
        }
        self.pending = None;
        self.active && self.generation == token.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ticket(p: &mut Poll) -> Ticket {
        match p.tick(false) {
            Tick::Dispatch(token) => token,
            other => panic!("expected dispatch: {other:?}"),
        }
    }
    #[test]
    fn disabled_startup_never_arms_a_timer() {
        let mut p = Poll::new();
        for _ in 0..100 {
            assert!(!p.configure(false));
        }
        assert!(!p.worker && !p.active());
    }
    #[test]
    fn repeated_settings_and_a_busy_ui_share_one_worker_and_one_reservation() {
        let mut p = Poll::new();
        assert!(p.configure(true));
        let t = ticket(&mut p);
        for _ in 0..100 {
            assert!(!p.configure(true));
            assert_eq!(p.tick(false), Tick::Wait);
        }
        assert!(p.take_dispatch(t));
        let next = ticket(&mut p);
        assert_ne!(next, t);
        assert!(!p.take_dispatch(t));
        assert!(p.take_dispatch(next));
    }
    #[test]
    fn a_disabled_worker_drains_once_then_rearms_on_next_enable() {
        let mut p = Poll::new();
        assert!(p.configure(true));
        assert!(!p.configure(false));
        assert_eq!(p.tick(false), Tick::Stop);
        assert!(p.configure(true));
        let t = ticket(&mut p);
        assert!(p.take_dispatch(t));
    }
    #[test]
    fn rapid_disable_enable_reuses_timer_but_invalidates_queued_ui_tick() {
        let mut p = Poll::new();
        assert!(p.configure(true));
        let old = ticket(&mut p);
        assert!(!p.configure(false));
        assert!(!p.configure(true));
        assert_eq!(p.tick(false), Tick::Wait);
        assert!(!p.take_dispatch(old));
        let fresh = ticket(&mut p);
        assert_ne!(old, fresh);
        assert!(!p.take_dispatch(old));
        assert_eq!(p.tick(false), Tick::Wait);
        assert!(p.take_dispatch(fresh));
    }
    #[test]
    fn disabled_or_stopping_callback_cannot_poll_a_hidden_hud() {
        for stop in [true, false] {
            let mut p = Poll::new();
            p.configure(true);
            let t = ticket(&mut p);
            if !stop {
                p.configure(false);
            }
            assert_eq!(p.tick(stop), Tick::Stop);
            assert!(!p.take_dispatch(t));
        }
    }
    #[test]
    fn failed_ui_dispatch_releases_its_own_reservation_for_retry() {
        let mut p = Poll::new();
        p.configure(true);
        let t = ticket(&mut p);
        let _ = p.take_dispatch(t);
        let retry = ticket(&mut p);
        assert!(p.take_dispatch(retry));
        assert!(!p.take_dispatch(retry));
    }
}
