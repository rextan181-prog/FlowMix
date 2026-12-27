//! Pure game-mode policy. Windows supplies observations; this module never opens
//! a window/process or writes an audio route. The profile coordinator must apply
//! intents serially, checking the token before applying and acknowledging each
//! result with the actual profile. A stale intent must not override a manual choice.

use std::{collections::HashSet, time::Duration};

pub(crate) const CONFIRM_AFTER: Duration = Duration::from_secs(3);
/// A suspended watcher (sleep, blocked worker) cannot count the missing time
/// as foreground evidence. Poll at 250-500 ms while opt-in is enabled.
const MAX_OBSERVATION_GAP: Duration = Duration::from_millis(1250);

/// Exact live process identity, not a process name or a PID that could be reused.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProcessIdentity {
    pub(crate) pid: u32,
    pub(crate) started_at: u64,
    pub(crate) exe_name: String,
}

impl ProcessIdentity {
    pub(crate) fn new(pid: u32, started_at: u64, exe: &str) -> Option<Self> {
        Some(Self {
            pid: (pid != 0).then_some(pid)?,
            started_at: (started_at != 0).then_some(started_at)?,
            exe_name: normalize_exe(exe)?,
        })
    }
}

/// Accept names or paths for user exclusions, but compare only normalized
/// executable names. The Windows observer supplies the actual image path.
pub(crate) fn normalize_exe(exe: &str) -> Option<String> {
    let name = exe
        .trim()
        .trim_matches('"')
        .rsplit(['/', '\\'])
        .next()?
        .trim();
    if name.is_empty()
        || name.len() > 255
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        || matches!(name, "." | "..")
    {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    Some(if lower.ends_with(".exe") {
        lower
    } else {
        format!("{lower}.exe")
    })
}

const BUILTIN_EXCLUSIONS: &[&str] = &[
    "discord.exe",
    "discordcanary.exe",
    "discordptb.exe",
    "telegram.exe",
    "teams.exe",
    "ms-teams.exe",
    "zoom.exe",
    "skype.exe",
    "skypeapp.exe",
    "teamspeak.exe",
    "ts3client_win64.exe",
    "ts3client_win32.exe",
    "ts5client.exe",
    "obs.exe",
    "obs32.exe",
    "obs64.exe",
    "streamlabs obs.exe",
    "streamlabs desktop.exe",
    "wallpaper.exe",
    "wallpaper32.exe",
    "wallpaper64.exe",
    "webwallpaper32.exe",
    "explorer.exe",
    "flowmix.exe",
    "msedgewebview2.exe",
    "applicationframehost.exe",
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "opera_gx.exe",
    "vivaldi.exe",
    "browser.exe",
    "waterfox.exe",
    "code.exe",
    "code - insiders.exe",
    "cursor.exe",
    "devenv.exe",
    "notepad.exe",
    "notepad++.exe",
    "resolve.exe",
    "vegas.exe",
    "vegaspro.exe",
    "adobe premiere pro.exe",
    "afterfx.exe",
    "capcut.exe",
    "shotcut.exe",
    "kdenlive.exe",
    "blender.exe",
    "photoshop.exe",
    "vlc.exe",
    "mpv.exe",
    "mpvnet.exe",
    "potplayermini.exe",
    "potplayermini64.exe",
    "wmplayer.exe",
    "media player.exe",
    "spotify.exe",
    "foobar2000.exe",
    "aimp.exe",
    "music.ui.exe",
    "musicbee.exe",
    "mpc-hc.exe",
    "mpc-hc64.exe",
];

pub(crate) fn is_excluded(exe: &str, user_exclusions: &[String]) -> bool {
    let Some(name) = normalize_exe(exe) else {
        return true;
    };
    // VEGAS Pro ships versioned binaries, e.g. vegas220.exe. Match only
    // the exact vendor basename plus digits, not arbitrary game names.
    let versioned_vegas = name
        .strip_prefix("vegas")
        .and_then(|s| s.strip_suffix(".exe"))
        .is_some_and(|s| !s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit()));
    BUILTIN_EXCLUSIONS.contains(&name.as_str())
        || versioned_vegas
        || user_exclusions
            .iter()
            .any(|entry| normalize_exe(entry).as_deref() == Some(name.as_str()))
}

/// The observer must verify a visible, non-minimized foreground top-level
/// window really covers a monitor; maximized normal windows are not fullscreen.
/// If exclusive fullscreen cannot be distinguished reliably use Borderless
/// conservatively (requiring an independently observed app audio session).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coverage {
    #[allow(dead_code)] // Testable negative observation; Win32 rejects it earlier.
    Other,
    Fullscreen,
    Borderless,
}

#[derive(Clone, Debug)]
pub(crate) struct Foreground {
    pub(crate) process: ProcessIdentity,
    pub(crate) valid_window: bool,
    pub(crate) coverage: Coverage,
    pub(crate) has_render_audio_session: bool,
    pub(crate) self_process_tree: bool,
}

impl Foreground {
    fn eligible(&self, user_exclusions: &[String]) -> bool {
        self.valid_window
            && self.process.pid != 0
            && self.process.started_at != 0
            && normalize_exe(&self.process.exe_name).as_deref()
                == Some(self.process.exe_name.as_str())
            && !self.self_process_tree
            && !is_excluded(&self.process.exe_name, user_exclusions)
            && (self.coverage == Coverage::Fullscreen
                || (self.coverage == Coverage::Borderless && self.has_render_audio_session))
    }
}

/// Borrowed view of local preferences: never infer opt-in from AutoScenes
/// being enabled. The adapter supplies a validated, existing chosen profile.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Preferences<'a> {
    pub(crate) enabled: bool,
    pub(crate) profile_id: Option<&'a str>,
    pub(crate) excluded_exes: &'a [String],
}

pub(crate) struct Tick<'a> {
    /// Monotonic time since watcher start, not wall-clock timestamps.
    pub(crate) now: Duration,
    pub(crate) preferences: Preferences<'a>,
    pub(crate) current_profile_id: Option<&'a str>,
    pub(crate) available_profiles: &'a HashSet<String>,
    pub(crate) foreground: Option<&'a Foreground>,
    /// None means enumeration failed; unknown is not the same as process exit.
    pub(crate) running: Option<&'a HashSet<ProcessIdentity>>,
    /// Explicit process rule or schedule takes priority over game detection.
    pub(crate) higher_priority: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Pending,
    Entering,
    Active,
    Restoring,
    Suppressed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    Idle,
    Disabled,
    ProfileMissing,
    NoCandidate,
    Confirming,
    Detected,
    AlreadySelected,
    ProcessExited,
    UserExcluded,
    PreferenceChanged,
    HigherPriority,
    ManualOverride,
    PreviousProfileMissing,
    ApplyFailed,
    RestoreFailed,
    Restored,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) phase: Phase,
    pub(crate) reason: Reason,
    pub(crate) process: Option<ProcessIdentity>,
    pub(crate) profile_id: Option<String>,
    pub(crate) elapsed: Duration,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            reason: Reason::Idle,
            process: None,
            profile_id: None,
            elapsed: Duration::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransitionKind {
    Enter,
    Restore,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Transition {
    pub(crate) token: u64,
    pub(crate) kind: TransitionKind,
    pub(crate) process: ProcessIdentity,
    /// Recheck that this is still the actual profile before applying.
    pub(crate) expected_current_profile_id: String,
    pub(crate) target_profile_id: String,
    pub(crate) reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dismissal {
    /// Persist this exact normalized name in local user exclusions. Do not
    /// derive it from a stale button label or arbitrary frontend text.
    pub(crate) excluded_exe: String,
    pub(crate) restore: Option<Transition>,
}

struct Pending {
    process: ProcessIdentity,
    previous_profile_id: String,
    target_profile_id: String,
    since: Duration,
    last_seen: Duration,
}

#[derive(Clone)]
struct Game {
    process: ProcessIdentity,
    previous_profile_id: String,
    target_profile_id: String,
}

struct InFlight {
    intent: Transition,
    game: Game,
}

#[derive(Default)]
pub(crate) struct Tracker {
    pending: Option<Pending>,
    active: Option<Game>,
    in_flight: Option<InFlight>,
    /// A failed restoration still needs its original baseline. Keep the error
    /// visible and stop automatic entry until a deliberate profile choice.
    failed_restore: Option<Game>,
    suppressed: HashSet<ProcessIdentity>,
    next_token: u64,
    status: Status,
}

impl Tracker {
    pub(crate) fn status(&self) -> &Status {
        &self.status
    }

    /// The Win32 observer only needs to query known candidate/owned/suppressed
    /// PIDs and the new foreground PID, not open every process at every poll.
    pub(crate) fn known_processes(&self) -> HashSet<ProcessIdentity> {
        let mut known = self.suppressed.clone();
        if let Some(p) = &self.pending { known.insert(p.process.clone()); }
        if let Some(g) = &self.active { known.insert(g.process.clone()); }
        if let Some(f) = &self.in_flight { known.insert(f.game.process.clone()); }
        known
    }

    pub(crate) fn is_transition_current(&self, token: u64) -> bool {
        self.in_flight
            .as_ref()
            .is_some_and(|f| f.intent.token == token)
    }

    /// The coordinator can inherit the original restoration baseline when a
    /// transient explicit process-rule preempts an active game. Never use this
    /// to override a manual choice or a schedule's intentionally new profile.
    /// Call before evaluating the higher-priority rule.
    pub(crate) fn owned_previous_profile(&self, current: Option<&str>) -> Option<&str> {
        let game = self.active.as_ref().or_else(|| {
            self.in_flight
                .as_ref()
                .filter(|f| f.intent.kind == TransitionKind::Restore)
                .map(|f| &f.game)
        }).or(self.failed_restore.as_ref())?;
        (current == Some(game.target_profile_id.as_str()))
            .then_some(game.previous_profile_id.as_str())
    }

    /// Call for every manual profile switch, even when it selects the same
    /// profile as the game. It revokes automatic restoration and old intents.
    pub(crate) fn notify_manual_profile_switch(&mut self) {
        self.abandon(Reason::ManualOverride);
    }

    fn set_status(
        &mut self,
        phase: Phase,
        reason: Reason,
        process: Option<ProcessIdentity>,
        profile_id: Option<String>,
        elapsed: Duration,
    ) {
        self.status = Status {
            phase,
            reason,
            process,
            profile_id,
            elapsed,
        };
    }

    fn idle(&mut self, reason: Reason) {
        self.set_status(Phase::Idle, reason, None, None, Duration::ZERO);
    }

    /// A higher-priority or manual profile change owns the new choice. Never
    /// try to restore a profile beneath it. Suppress this same process only
    /// until it exits; a future launch can become a candidate again.
    fn abandon(&mut self, reason: Reason) {
        let abandoned = self
            .in_flight
            .take()
            .map(|f| f.game)
            .or_else(|| self.active.take())
            .or_else(|| self.failed_restore.take())
            .or_else(|| {
                self.pending.take().map(|p| Game {
                    process: p.process,
                    previous_profile_id: p.previous_profile_id,
                    target_profile_id: p.target_profile_id,
                })
            });
        self.active = None;
        self.pending = None;
        self.failed_restore = None;
        if let Some(game) = abandoned {
            self.suppressed.insert(game.process.clone());
            self.set_status(
                Phase::Suppressed,
                reason,
                Some(game.process),
                Some(game.target_profile_id),
                Duration::ZERO,
            );
        } else {
            self.idle(reason);
        }
    }

    fn emit(&mut self, game: Game, kind: TransitionKind, reason: Reason) -> Transition {
        // A unique token during this process's lifetime. Nothing persists it.
        self.next_token = self
            .next_token
            .checked_add(1)
            .expect("game transition token exhausted");
        let (from, target, phase) = match kind {
            TransitionKind::Enter => (
                &game.previous_profile_id,
                &game.target_profile_id,
                Phase::Entering,
            ),
            TransitionKind::Restore => (
                &game.target_profile_id,
                &game.previous_profile_id,
                Phase::Restoring,
            ),
        };
        let intent = Transition {
            token: self.next_token,
            kind,
            process: game.process.clone(),
            expected_current_profile_id: from.clone(),
            target_profile_id: target.clone(),
            reason,
        };
        self.set_status(
            phase,
            reason,
            Some(game.process.clone()),
            Some(target.clone()),
            Duration::ZERO,
        );
        self.in_flight = Some(InFlight {
            intent: intent.clone(),
            game,
        });
        intent
    }

    fn begin_restore(
        &mut self,
        game: Game,
        current: Option<&str>,
        available: &HashSet<String>,
        reason: Reason,
    ) -> Option<Transition> {
        self.suppressed.insert(game.process.clone());
        // We may only restore while we still own the profile we entered.
        if current != Some(game.target_profile_id.as_str()) {
            self.set_status(
                Phase::Suppressed,
                Reason::ManualOverride,
                Some(game.process),
                None,
                Duration::ZERO,
            );
            return None;
        }
        if game.previous_profile_id == game.target_profile_id {
            self.idle(reason);
            return None;
        }
        if !available.contains(&game.previous_profile_id) {
            self.set_status(
                Phase::Idle,
                Reason::PreviousProfileMissing,
                Some(game.process),
                Some(game.previous_profile_id),
                Duration::ZERO,
            );
            return None;
        }
        Some(self.emit(game, TransitionKind::Restore, reason))
    }

    pub(crate) fn evaluate(&mut self, tick: Tick<'_>) -> Option<Transition> {
        let p = tick.preferences;
        if let Some(running) = tick.running {
            self.suppressed.retain(|process| running.contains(process));
        }

        if tick.higher_priority {
            if self.active.is_some() || self.in_flight.is_some() || self.failed_restore.is_some() {
                self.abandon(Reason::HigherPriority);
            } else {
                // A mere candidate never owned a profile. Clear its timer and
                // allow a fresh three-second confirmation once the rule ends.
                self.pending = None;
                self.idle(Reason::HigherPriority);
            }
            return None;
        }

        // Do not discard restoration failure on the next empty foreground scan.
        // No automatic retry or new game may overwrite the retained baseline.
        if let Some(game) = self.failed_restore.as_ref() {
            if tick.current_profile_id.is_some_and(|id| id != game.target_profile_id && id != game.previous_profile_id) {
                self.abandon(Reason::ManualOverride);
            }
            return None;
        }

        // Intents require a coordinator acknowledgement before normal evaluation
        // proceeds. Cancel an obsolete entry before it can apply; the serialized
        // coordinator acknowledges any already-completed write before another tick.
        if let Some(flight) = self.in_flight.as_ref() {
            if tick.current_profile_id.is_some_and(|current| {
                current != flight.intent.expected_current_profile_id
                    && current != flight.intent.target_profile_id
            }) {
                self.abandon(Reason::ManualOverride);
                return None;
            }
            if flight.intent.kind == TransitionKind::Enter {
                let game = &flight.game;
                if !p.enabled
                    || p.profile_id != Some(game.target_profile_id.as_str())
                    || !tick.available_profiles.contains(&game.target_profile_id)
                    || tick.running.is_some_and(|r| !r.contains(&game.process))
                    || is_excluded(&game.process.exe_name, p.excluded_exes)
                {
                    self.abandon(Reason::PreferenceChanged);
                }
            }
            return None;
        }

        // While a game is active, foreground changes are deliberately ignored:
        // Alt+Tab does not end it. Only known process exit or a preference/manual
        // change can stop it. A failed process snapshot cannot trigger restoration.
        if let Some(game) = self.active.take() {
            // A missing profile observation is not evidence that someone chose
            // another profile. Hold ownership until a trustworthy observation.
            if tick.current_profile_id.is_none() {
                self.active = Some(game);
                return None;
            }
            if tick.current_profile_id != Some(game.target_profile_id.as_str()) {
                self.suppressed.insert(game.process.clone());
                self.set_status(
                    Phase::Suppressed,
                    Reason::ManualOverride,
                    Some(game.process),
                    None,
                    Duration::ZERO,
                );
                return None;
            }
            let end = if !p.enabled {
                Some(Reason::Disabled)
            } else if p.profile_id != Some(game.target_profile_id.as_str())
                || !tick.available_profiles.contains(&game.target_profile_id)
            {
                Some(Reason::PreferenceChanged)
            } else if is_excluded(&game.process.exe_name, p.excluded_exes) {
                Some(Reason::UserExcluded)
            } else if tick.running.is_some_and(|r| !r.contains(&game.process)) {
                Some(Reason::ProcessExited)
            } else {
                None
            };
            if let Some(reason) = end {
                return self.begin_restore(
                    game,
                    tick.current_profile_id,
                    tick.available_profiles,
                    reason,
                );
            }
            self.active = Some(game);
            return None;
        }

        if !p.enabled {
            self.pending = None;
            self.idle(Reason::Disabled);
            return None;
        }
        let Some(target_profile) = p
            .profile_id
            .filter(|id| tick.available_profiles.contains(*id))
        else {
            self.pending = None;
            self.idle(Reason::ProfileMissing);
            return None;
        };
        let Some(previous_profile) = tick
            .current_profile_id
            .filter(|id| tick.available_profiles.contains(*id))
        else {
            self.pending = None;
            self.idle(Reason::PreviousProfileMissing);
            return None;
        };
        let Some(fg) = tick.foreground.filter(|f| {
            f.eligible(p.excluded_exes)
                && tick
                    .running
                    .is_some_and(|running| running.contains(&f.process))
        }) else {
            self.pending = None;
            self.idle(Reason::NoCandidate);
            return None;
        };
        if self.suppressed.contains(&fg.process) {
            self.pending = None;
            // Do not silently restore/enter again while a manually dismissed or
            // preempted process is still alive.
            if self.status.phase != Phase::Suppressed
                || self.status.process.as_ref() != Some(&fg.process)
            {
                self.set_status(
                    Phase::Suppressed,
                    Reason::ManualOverride,
                    Some(fg.process.clone()),
                    Some(target_profile.to_owned()),
                    Duration::ZERO,
                );
            }
            return None;
        }

        let old = self.pending.take();
        if let Some(old) = &old {
            if old.process == fg.process && old.previous_profile_id != previous_profile {
                self.suppressed.insert(fg.process.clone());
                self.set_status(
                    Phase::Suppressed,
                    Reason::ManualOverride,
                    Some(fg.process.clone()),
                    Some(target_profile.to_owned()),
                    Duration::ZERO,
                );
                return None;
            }
        }
        let mut pending = match old {
            Some(old)
                if old.process == fg.process
                    && old.target_profile_id == target_profile
                    && tick.now >= old.last_seen
                    && tick.now.saturating_sub(old.last_seen) <= MAX_OBSERVATION_GAP =>
            {
                old
            }
            _ => Pending {
                process: fg.process.clone(),
                previous_profile_id: previous_profile.to_owned(),
                target_profile_id: target_profile.to_owned(),
                since: tick.now,
                last_seen: tick.now,
            },
        };
        pending.last_seen = tick.now;
        let elapsed = tick.now.saturating_sub(pending.since);
        if elapsed < CONFIRM_AFTER {
            self.set_status(
                Phase::Pending,
                Reason::Confirming,
                Some(pending.process.clone()),
                Some(target_profile.to_owned()),
                elapsed,
            );
            self.pending = Some(pending);
            return None;
        }
        let game = Game {
            process: pending.process,
            previous_profile_id: pending.previous_profile_id,
            target_profile_id: pending.target_profile_id,
        };
        if game.previous_profile_id == game.target_profile_id {
            // Already selected manually before this launch. There is nothing to restore.
            self.set_status(
                Phase::Active,
                Reason::AlreadySelected,
                Some(game.process.clone()),
                Some(game.target_profile_id.clone()),
                elapsed,
            );
            self.active = Some(game);
            return None;
        }
        Some(self.emit(game, TransitionKind::Enter, Reason::Detected))
    }

    /// Acknowledge only the most recent intent. Report failures and never loop
    /// on a failing write. The coordinator must report actual resulting profile.
    pub(crate) fn finish_transition(
        &mut self,
        token: u64,
        succeeded: bool,
        actual_profile: Option<&str>,
    ) -> bool {
        if !self.is_transition_current(token) {
            return false;
        }
        let flight = self.in_flight.take().expect("checked token");
        let success = succeeded && actual_profile == Some(flight.intent.target_profile_id.as_str());
        let game = flight.game;
        match (flight.intent.kind, success) {
            (TransitionKind::Enter, true) => {
                self.set_status(
                    Phase::Active,
                    Reason::Detected,
                    Some(game.process.clone()),
                    Some(game.target_profile_id.clone()),
                    CONFIRM_AFTER,
                );
                self.active = Some(game);
            }
            (TransitionKind::Enter, false) if actual_profile == Some(game.target_profile_id.as_str()) => {
                // A failed ancillary operation/rollback may leave the game
                // profile actually selected. Retain ownership so exit can still
                // restore the previous scene; the failed status remains visible.
                self.set_status(Phase::Active, Reason::ApplyFailed, Some(game.process.clone()),
                    Some(game.target_profile_id.clone()), CONFIRM_AFTER);
                self.active = Some(game);
            }
            (TransitionKind::Enter, false) => {
                self.suppressed.insert(game.process.clone());
                self.set_status(
                    Phase::Suppressed,
                    Reason::ApplyFailed,
                    Some(game.process),
                    Some(game.target_profile_id),
                    Duration::ZERO,
                );
            }
            (TransitionKind::Restore, true) => self.idle(Reason::Restored),
            (TransitionKind::Restore, false) => {
                self.suppressed.insert(game.process.clone());
                self.set_status(
                    Phase::Suppressed,
                    Reason::RestoreFailed,
                    Some(game.process.clone()),
                    Some(game.previous_profile_id.clone()),
                    Duration::ZERO,
                );
                self.failed_restore=Some(game);
            }
        }
        true
    }

    /// "This is not a game": match the exact live candidate identity, not just
    /// a name. The caller must persist the returned exclusion. If we no longer
    /// own that profile, there is nothing to restore; stale buttons are ignored.
    pub(crate) fn dismiss(
        &mut self,
        process: &ProcessIdentity,
        current: Option<&str>,
        available: &HashSet<String>,
    ) -> Option<Dismissal> {
        let matches_active = self.active.as_ref().is_some_and(|g| &g.process == process);
        let matches_pending = self.pending.as_ref().is_some_and(|p| &p.process == process);
        let matches_entering = self
            .in_flight
            .as_ref()
            .is_some_and(|f| f.intent.kind == TransitionKind::Enter && &f.game.process == process);
        if !(matches_active || matches_pending || matches_entering) {
            return None;
        }
        self.suppressed.insert(process.clone());
        let restore = if matches_active {
            let game = self.active.take().expect("matched");
            self.begin_restore(game, current, available, Reason::UserExcluded)
        } else {
            self.abandon(Reason::UserExcluded);
            None
        };
        Some(Dismissal {
            excluded_exe: process.exe_name.clone(),
            restore,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, started: u64, name: &str) -> ProcessIdentity {
        ProcessIdentity::new(pid, started, name).unwrap()
    }

    fn foreground(process: &ProcessIdentity) -> Foreground {
        Foreground {
            process: process.clone(),
            valid_window: true,
            coverage: Coverage::Borderless,
            has_render_audio_session: true,
            self_process_tree: false,
        }
    }

    struct Fixture {
        tracker: Tracker,
        available: HashSet<String>,
        running: HashSet<ProcessIdentity>,
        exclusions: Vec<String>,
        current: String,
        target: String,
        enabled: bool,
        priority: bool,
    }

    impl Fixture {
        fn new(process: &ProcessIdentity) -> Self {
            Self {
                tracker: Tracker::default(),
                available: HashSet::from(["normal".into(), "gaming".into(), "focus".into()]),
                running: HashSet::from([process.clone()]),
                exclusions: vec![],
                current: "normal".into(),
                target: "gaming".into(),
                enabled: true,
                priority: false,
            }
        }

        fn tick(&mut self, ms: u64, foreground: Option<&Foreground>) -> Option<Transition> {
            self.observe(ms, foreground, true)
        }

        fn observe(
            &mut self,
            ms: u64,
            foreground: Option<&Foreground>,
            known_running: bool,
        ) -> Option<Transition> {
            self.tracker.evaluate(Tick {
                now: Duration::from_millis(ms),
                preferences: Preferences {
                    enabled: self.enabled,
                    profile_id: Some(&self.target),
                    excluded_exes: &self.exclusions,
                },
                current_profile_id: Some(&self.current),
                available_profiles: &self.available,
                foreground,
                running: known_running.then_some(&self.running),
                higher_priority: self.priority,
            })
        }

        fn confirm(&mut self, start_ms: u64, fg: &Foreground) -> Option<Transition> {
            for step in 0..6 {
                assert!(self.tick(start_ms + step * 500, Some(fg)).is_none());
            }
            self.tick(start_ms + 3000, Some(fg))
        }

        fn complete(&mut self, intent: &Transition) {
            self.current = intent.target_profile_id.clone();
            assert!(self
                .tracker
                .finish_transition(intent.token, true, Some(&self.current)));
        }
    }

    #[test]
    fn disabled_by_default_and_no_implicit_or_missing_profile() {
        let game = process(1, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        assert!(!Preferences::default().enabled);
        f.enabled = false;
        assert!(f.confirm(0, &fg).is_none());
        assert_eq!(f.tracker.status().reason, Reason::Disabled);
        f.enabled = true;
        f.target = "missing".into();
        assert!(f.confirm(5000, &fg).is_none());
        assert_eq!(f.tracker.status().reason, Reason::ProfileMissing);
    }

    #[test]
    fn needs_three_seconds_of_continuous_foreground_and_current_token() {
        let game = process(2, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        assert_eq!(enter.kind, TransitionKind::Enter);
        assert_eq!(enter.expected_current_profile_id, "normal");
        assert_eq!(enter.target_profile_id, "gaming");
        assert!(f.tracker.is_transition_current(enter.token));
        assert!(f.tick(3100, Some(&fg)).is_none());
        f.complete(&enter);
        assert!(!f.tracker.is_transition_current(enter.token));
        assert_eq!(f.tracker.status().phase, Phase::Active);
    }

    #[test]
    fn gaps_interruption_and_reused_pid_restart_the_clock() {
        let game = process(3, 100, "game.exe");
        let reused = process(3, 200, "game.exe");
        let fg = foreground(&game);
        let fg2 = foreground(&reused);
        let mut f = Fixture::new(&game);
        assert!(f.tick(0, Some(&fg)).is_none());
        assert!(f.tick(3000, Some(&fg)).is_none()); // watcher slept
        assert_eq!(f.tracker.status().elapsed, Duration::ZERO);
        assert!(f.tick(3500, None).is_none()); // pulled out of foreground
        assert!(f.tick(4000, Some(&fg)).is_none());
        assert!(f.tick(4500, Some(&fg)).is_none());
        f.running = HashSet::from([reused.clone()]);
        let enter = f.confirm(5000, &fg2).unwrap();
        assert_eq!(enter.process, reused);
    }

    #[test]
    fn borderless_needs_audio_normal_windows_are_not_candidates() {
        let game = process(4, 100, "game.exe");
        let mut f = Fixture::new(&game);
        let mut fg = foreground(&game);
        fg.has_render_audio_session = false;
        assert!(f.confirm(0, &fg).is_none());
        fg.coverage = Coverage::Other;
        fg.has_render_audio_session = true;
        assert!(f.confirm(4000, &fg).is_none());
        fg.coverage = Coverage::Fullscreen;
        fg.valid_window = false;
        assert!(f.confirm(8000, &fg).is_none());
        fg.valid_window = true;
        fg.self_process_tree = true;
        assert!(f.confirm(12000, &fg).is_none());
        fg.self_process_tree = false;
        fg.has_render_audio_session = false;
        assert!(f.confirm(16000, &fg).is_some());
    }

    #[test]
    fn excludes_known_non_games_and_normalized_user_names() {
        for name in [
            "Discord.EXE",
            "telegram",
            "OBS64.exe",
            "wallpaper32.exe",
            "vegas220.exe",
            "VegasPro.EXE",
            "ms-teams.exe",
            "zoom.exe",
            "SkypeApp.exe",
            "ts3client_win64.exe",
            "Code.exe",
            "chrome.exe",
            "vlc.exe",
            "explorer.exe",
            "FlowMix.exe",
        ] {
            let game = process(5, 100, name);
            let fg = foreground(&game);
            assert!(Fixture::new(&game).confirm(0, &fg).is_none(), "{name}");
        }
        let game = process(6, 100, r"C:\Games\NotGame.EXE");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        f.exclusions.push(r" C:\Elsewhere\NOTGAME.exe ".into());
        assert!(f.confirm(0, &fg).is_none());
        assert!(ProcessIdentity::new(0, 100, "game.exe").is_none());
        assert!(ProcessIdentity::new(6, 0, "game.exe").is_none());
    }

    #[test]
    fn alt_tab_and_unknown_process_snapshot_do_not_restore_but_confirmed_exit_does() {
        let game = process(7, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.complete(&enter);
        assert!(f.tick(4000, None).is_none());
        assert!(f.observe(4500, None, false).is_none());
        assert_eq!(f.tracker.status().phase, Phase::Active);
        f.running.clear();
        let restore = f.tick(5000, None).unwrap();
        assert_eq!(restore.kind, TransitionKind::Restore);
        assert_eq!(restore.reason, Reason::ProcessExited);
        assert_eq!(restore.target_profile_id, "normal");
        f.complete(&restore);
        assert_eq!(f.tracker.status().reason, Reason::Restored);
    }

    #[test]
    fn explicit_rule_preempts_pending_and_active_without_overriding_it() {
        let game = process(8, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        assert!(f.tick(0, Some(&fg)).is_none());
        f.priority = true;
        assert!(f.confirm(500, &fg).is_none());
        f.priority = false;
        // The game gets a fresh full confirmation after an explicit rule ends;
        // it does not inherit time spent confirming before/under that rule.
        let enter = f.confirm(4000, &fg).unwrap();
        f.complete(&enter);
        assert_eq!(
            f.tracker.owned_previous_profile(Some("gaming")),
            Some("normal")
        );
        assert_eq!(f.tracker.owned_previous_profile(Some("focus")), None);
        f.priority = true;
        f.current = "focus".into();
        assert!(f.tick(7500, None).is_none()); // no restore over explicit rule
        f.priority = false;
        assert!(f.confirm(8000, &fg).is_none());
        f.running.clear();
        assert!(f.tick(11500, None).is_none());
        assert_eq!(f.current, "focus");
        let relaunched = process(8, 200, "game.exe");
        f.running.insert(relaunched.clone());
        assert!(f.confirm(12000, &foreground(&relaunched)).is_some());
    }

    #[test]
    fn manual_switch_invalidates_inflight_intent_and_suppresses_until_exit() {
        let game = process(9, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.tracker.notify_manual_profile_switch();
        assert!(!f.tracker.is_transition_current(enter.token));
        assert!(!f
            .tracker
            .finish_transition(enter.token, true, Some("gaming")));
        f.current = "focus".into();
        assert!(f.confirm(3500, &fg).is_none());
        f.running.clear();
        assert!(f.tick(7000, None).is_none());
        let restarted = process(9, 200, "game.exe");
        f.running.insert(restarted.clone());
        let second = f.confirm(7500, &foreground(&restarted)).unwrap();
        assert!(second.token > enter.token);
        f.complete(&second);
        f.tracker.notify_manual_profile_switch(); // manual choosing even same profile
        f.running.clear();
        assert!(f.tick(11000, None).is_none());
        assert_eq!(f.current, "gaming");
    }

    #[test]
    fn dismiss_live_candidate_only_and_restore_with_user_exclusion() {
        let game = process(10, 100, "game.exe");
        let stale = process(10, 50, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.complete(&enter);
        assert!(f
            .tracker
            .dismiss(&stale, Some(&f.current), &f.available)
            .is_none());
        let dismiss = f
            .tracker
            .dismiss(&game, Some(&f.current), &f.available)
            .unwrap();
        f.exclusions.push(dismiss.excluded_exe);
        let restore = dismiss.restore.unwrap();
        assert_eq!(restore.reason, Reason::UserExcluded);
        f.complete(&restore);
        assert!(f.confirm(4000, &fg).is_none());
        assert_eq!(f.current, "normal");
    }

    #[test]
    fn off_restores_only_owned_and_existing_previous_profile() {
        let game = process(11, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.complete(&enter);
        f.enabled = false;
        let restore = f.tick(3500, None).unwrap();
        assert_eq!(restore.reason, Reason::Disabled);
        f.complete(&restore);
        assert_eq!(f.current, "normal");

        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.complete(&enter);
        f.available.remove("normal");
        f.running.clear();
        assert!(f.tick(3500, None).is_none());
        assert_eq!(f.tracker.status().reason, Reason::PreviousProfileMissing);
    }

    #[test]
    fn failed_transition_is_not_retried_on_every_tick() {
        let game = process(12, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        assert!(f
            .tracker
            .finish_transition(enter.token, false, Some("normal")));
        assert_eq!(f.tracker.status().reason, Reason::ApplyFailed);
        assert!(f.confirm(3500, &fg).is_none());

        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.complete(&enter);
        f.running.clear();
        let restore = f.tick(3500, None).unwrap();
        assert!(f
            .tracker
            .finish_transition(restore.token, false, Some("gaming")));
        assert_eq!(f.tracker.status().reason, Reason::RestoreFailed);
        assert!(f.tick(4000, None).is_none());
    }

    #[test]
    fn failed_restore_retains_baseline_and_notice_until_explicit_profile_choice() {
        let game=process(12,100,"game.exe"); let fg=foreground(&game);
        let mut f=Fixture::new(&game);
        let enter=f.confirm(0,&fg).unwrap();f.complete(&enter);
        f.running.clear();
        let restore=f.tick(3500,None).unwrap();
        assert_eq!(restore.target_profile_id,"normal");
        assert!(f.tracker.finish_transition(restore.token,false,Some("gaming")));
        assert!(f.tick(4000,None).is_none());
        assert_eq!(f.tracker.status().reason,Reason::RestoreFailed);
        assert_eq!(f.tracker.owned_previous_profile(Some("gaming")),Some("normal"));
        let second=process(13,200,"game.exe"); let second_fg=foreground(&second);
        f.running.insert(second);
        assert!(f.confirm(5000,&second_fg).is_none());
        assert_eq!(f.tracker.status().reason,Reason::RestoreFailed);
        assert_eq!(f.tracker.owned_previous_profile(Some("gaming")),Some("normal"));
        f.tracker.notify_manual_profile_switch();f.current="focus".into();
        let next=f.confirm(9000,&second_fg).unwrap();
        assert_eq!(next.expected_current_profile_id,"focus");
    }

    #[test]
    fn ancillary_restore_failure_retains_notice_without_claiming_old_game_over_baseline() {
        let game=process(12,100,"game.exe");let fg=foreground(&game);let mut f=Fixture::new(&game);
        let enter=f.confirm(0,&fg).unwrap();f.complete(&enter);f.running.clear();
        let restore=f.tick(3500,None).unwrap();f.current="normal".into();
        assert!(f.tracker.finish_transition(restore.token,false,Some("normal")));
        assert!(f.tick(4000,None).is_none());
        assert_eq!(f.tracker.status().reason,Reason::RestoreFailed);
        assert_eq!(f.tracker.owned_previous_profile(Some("normal")),None);
        f.tracker.notify_manual_profile_switch();
        assert_ne!(f.tracker.status().reason,Reason::RestoreFailed);
    }

    #[test]
    fn partial_enter_failure_retains_selected_profile_ownership_until_exit() {
        let game = process(18, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.current = enter.target_profile_id.clone();
        assert!(f.tracker.finish_transition(enter.token, false, Some(&f.current)));
        assert_eq!(f.tracker.status().phase, Phase::Active);
        assert_eq!(f.tracker.status().reason, Reason::ApplyFailed);
        assert_eq!(f.tracker.owned_previous_profile(Some("gaming")), Some("normal"));
        f.running.clear();
        let restore = f.tick(3500, None).unwrap();
        assert_eq!(restore.target_profile_id, "normal");
        f.complete(&restore);
        assert_eq!(f.tracker.status().reason, Reason::Restored);
    }

    #[test]
    fn unknown_current_profile_is_not_a_manual_override_and_dismiss_pending_is_safe() {
        let game = process(17, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        assert!(f.tick(0, Some(&fg)).is_none());
        let dismissed = f
            .tracker
            .dismiss(&game, Some("normal"), &f.available)
            .unwrap();
        assert!(dismissed.restore.is_none());

        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.complete(&enter);
        assert!(f
            .tracker
            .evaluate(Tick {
                now: Duration::from_millis(3500),
                preferences: Preferences {
                    enabled: true,
                    profile_id: Some("gaming"),
                    excluded_exes: &[]
                },
                current_profile_id: None,
                available_profiles: &f.available,
                foreground: None,
                running: Some(&f.running),
                higher_priority: false,
            })
            .is_none());
        assert_eq!(f.tracker.status().phase, Phase::Active);
        f.running.clear();
        assert_eq!(f.tick(4000, None).unwrap().target_profile_id, "normal");
    }

    #[test]
    fn already_selected_profile_does_not_restore_something_else() {
        let game = process(13, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        f.current = "gaming".into();
        assert!(f.confirm(0, &fg).is_none());
        assert_eq!(f.tracker.status().reason, Reason::AlreadySelected);
        f.running.clear();
        assert!(f.tick(4000, None).is_none());
        assert_eq!(f.current, "gaming");
    }

    #[test]
    fn changed_profile_without_manual_notification_is_conservatively_honored() {
        let game = process(14, 100, "game.exe");
        let fg = foreground(&game);
        let mut f = Fixture::new(&game);
        let enter = f.confirm(0, &fg).unwrap();
        f.complete(&enter);
        f.current = "focus".into();
        assert!(f.tick(3500, None).is_none());
        assert_eq!(f.tracker.status().reason, Reason::ManualOverride);
        f.running.clear();
        assert!(f.tick(4000, None).is_none());
        assert_eq!(f.current, "focus");
    }
}
