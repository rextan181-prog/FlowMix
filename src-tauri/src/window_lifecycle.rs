//! Pure window lifecycle policies. Native Tauri/Win32 calls belong to the UI thread.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HudMouseMode {
    pub(crate) ignore_cursor: bool,
    pub(crate) ctrl_unlocked: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct HudMouseGate {
    active: bool,
    unlocked: bool,
}

impl HudMouseGate {
    pub(crate) const fn new() -> Self {
        Self { active: false, unlocked: false }
    }

    fn mode(&self) -> HudMouseMode {
        HudMouseMode {
            ignore_cursor: self.active && !self.unlocked,
            ctrl_unlocked: self.active && self.unlocked,
        }
    }

    pub(crate) fn configure(&mut self, enabled: bool, click_through: bool) -> HudMouseMode {
        self.configure_after_transition(enabled, click_through, false)
    }

    pub(crate) fn configure_after_transition(&mut self, enabled: bool, click_through: bool, coalesced_transition: bool) -> HudMouseMode {
        let active = enabled && click_through;
        // A mode transition invalidates any held gesture. A queued off/on
        // pair may already have converged to `active`; its mismatch still
        // invalidates old pointer state without applying stale configuration.
        if !active || active != self.active || coalesced_transition {
            self.unlocked = false;
        }
        self.active = active;
        self.mode()
    }

    pub(crate) fn observe(&mut self, ctrl: bool, over: bool) -> Option<HudMouseMode> {
        if !self.active { return None; }
        let want = ctrl && (self.unlocked || over);
        if want == self.unlocked { return None; }
        self.unlocked = want;
        Some(self.mode())
    }
}

pub(crate) fn meter_visible(browser_exited: bool, visible: Option<bool>, minimized: Option<bool>) -> bool {
    !browser_exited && visible == Some(true) && minimized == Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_ctrl_release_cannot_make_clickable_hud_ignore_mouse() {
        let mut gate = HudMouseGate::new();
        assert!(gate.configure(true, true).ignore_cursor);
        let unlocked = gate.observe(true, true).unwrap();
        assert!(!unlocked.ignore_cursor && unlocked.ctrl_unlocked);
        assert_eq!(gate.configure(true, false), HudMouseMode { ignore_cursor: false, ctrl_unlocked: false });
        assert_eq!(gate.observe(false, true), None, "queued release after disabling must do nothing");
    }

    #[test]
    fn disabling_during_ctrl_hold_invalidates_stale_unlock_and_hidden_hud() {
        let mut gate = HudMouseGate::new();
        gate.configure(true, true);
        gate.observe(true, true);
        assert!(!gate.configure(false, true).ignore_cursor);
        assert_eq!(gate.observe(true, true), None);
        assert!(gate.configure(true, true).ignore_cursor);
        assert_eq!(gate.observe(true, false), None);
    }

    #[test]
    fn repeated_settings_refresh_preserves_ctrl_drag_until_real_release() {
        let mut gate = HudMouseGate::new();
        gate.configure(true, true);
        let unlocked = gate.observe(true, true).unwrap();
        assert_eq!(gate.configure(true, true), unlocked);
        assert_eq!(gate.observe(true, false), None, "drag may leave HUD while Ctrl held");
        let relocked = gate.observe(false, false).unwrap();
        assert!(relocked.ignore_cursor && !relocked.ctrl_unlocked);
    }

    #[test]
    fn coalesced_disable_enable_keeps_latest_config_but_invalidates_old_hold() {
        let mut gate = HudMouseGate::new();
        gate.configure(true, true);
        gate.observe(true, true);
        let latest = gate.configure_after_transition(true, true, true);
        assert!(latest.ignore_cursor && !latest.ctrl_unlocked);
        assert_eq!(gate.observe(true, false), None);
        assert!(gate.observe(true, true).unwrap().ctrl_unlocked);
    }

    #[test]
    fn no_unlock_without_ctrl_and_cursor_on_hud() {
        let mut gate = HudMouseGate::new();
        gate.configure(true, true);
        assert_eq!(gate.observe(true, false), None);
        assert_eq!(gate.observe(false, true), None);
        assert!(gate.observe(true, true).unwrap().ctrl_unlocked);
    }

    #[test]
    fn meters_stay_off_for_minimized_hidden_dead_or_unknown_native_view() {
        assert!(meter_visible(false, Some(true), Some(false)));
        for (dead, visible, minimized) in [
            (false, Some(true), Some(true)),
            (false, Some(false), Some(false)),
            (false, None, Some(false)),
            (false, Some(true), None),
            (true, Some(true), Some(false)),
        ] { assert!(!meter_visible(dead, visible, minimized)); }
    }
}
