//! Standalone Recovery Journal v2 callback evidence classifier proposal.
//! No COM setters, no journal I/O, no claims of native ownership. Native MTA
//! holds one Observer per exact raw session control and invokes preflight just
//! before setter and readback after; COM callback invokes `simple_change`.
use recovery_v2::schema::Field;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, TryLockError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    volume_bits: u32,
    pub muted: bool,
}
impl Pair {
    pub fn from_raw(volume: f32, muted: bool) -> Option<Self> {
        (volume.is_finite() && (0.0..=1.0).contains(&volume)).then(|| Self {
            volume_bits: if volume == 0.0 { 0 } else { volume.to_bits() },
            muted,
        })
    }
    pub fn raw_volume(self) -> f32 {
        f32::from_bits(self.volume_bits)
    }
}
/// Copy the actual GUID's fields in a fixed byte encoding; null is None.
/// The native caller must issue unique, nonzero context IDs per operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventId(pub [u8; 16]);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    TemporaryVolume,
    TemporaryMute,
    ManualVolume,
    ManualMute,
    #[allow(dead_code)] // Explicit review setter remains gated pending VM/UI acceptance.
    ReviewVolume,
    #[allow(dead_code)]
    ReviewMute,
}
impl Origin {
    fn field(self) -> Field {
        match self {
            Self::TemporaryVolume | Self::ManualVolume | Self::ReviewVolume => Field::Volume,
            _ => Field::Mute,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notification {
    /// A matching callback is correlation ONLY, not setter/readback success.
    OwnReceipt(Origin),
    Foreign,
    Unavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Receipt {
    id: EventId,
    resulting_pair: Pair,
    origin: Origin,
}
struct Book {
    recent: VecDeque<Receipt>,
    limit: usize,
}
/// A callback that has started but not classified/enqueued its event is not a
/// quiescent observation. Bounded nonblocking entry; caller invalidates on failure.
#[derive(Default)]
pub struct CallbackFence {
    running: AtomicU64,
    sequence: AtomicU64,
    poisoned: AtomicBool,
}
pub struct CallbackGuard<'a> {
    fence: &'a CallbackFence,
}
impl CallbackFence {
    pub fn quiet(&self) -> bool {
        self.quiet_version().is_some()
    }
    pub fn quiet_version(&self) -> Option<u64> {
        let before = self.sequence.load(Ordering::Acquire);
        if self.running.load(Ordering::Acquire) != 0 {
            return None;
        }
        let after = self.sequence.load(Ordering::Acquire);
        (before == after
            && self.running.load(Ordering::Acquire) == 0
            && !self.poisoned.load(Ordering::Acquire))
        .then_some(after)
    }
    pub fn enter(&self) -> Option<CallbackGuard<'_>> {
        if self.poisoned.load(Ordering::Acquire) {
            return None;
        }
        for _ in 0..8 {
            let old = self.running.load(Ordering::Acquire);
            let next = old.checked_add(1)?;
            if self
                .running
                .compare_exchange(old, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Some(CallbackGuard { fence: self });
            }
        }
        None
    }
}
impl Drop for CallbackGuard<'_> {
    fn drop(&mut self) {
        let mut done = false;
        for _ in 0..8 {
            let old = self.fence.sequence.load(Ordering::Acquire);
            let Some(next) = old.checked_add(1) else {
                break;
            };
            if self
                .fence
                .sequence
                .compare_exchange(old, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                done = true;
                break;
            }
        }
        if !done {
            self.fence.poisoned.store(true, Ordering::Release);
        }
        self.fence.running.fetch_sub(1, Ordering::AcqRel);
    }
}
/// A new COM observer registration creates a new Observer. Once invalidated,
/// this observer must never revive; old journal tokens cannot cross registration.
pub struct Observer {
    generation: AtomicU64,
    mute_generation: AtomicU64,
    valid: AtomicBool,
    callbacks: CallbackFence,
    book: Mutex<Book>,
}
impl Observer {
    pub fn new(limit: usize) -> Option<Self> {
        if !(1..=256).contains(&limit) {
            return None;
        }
        Some(Self {
            generation: AtomicU64::new(1),
            mute_generation: AtomicU64::new(1),
            valid: AtomicBool::new(true),
            callbacks: CallbackFence::default(),
            book: Mutex::new(Book {
                recent: VecDeque::with_capacity(limit),
                limit,
            }),
        })
    }
    fn counter(&self, field: Field) -> &AtomicU64 {
        match field {
            Field::Volume => &self.generation,
            Field::Mute => &self.mute_generation,
        }
    }
    fn raw_token(&self, field: Field) -> Option<u64> {
        if !self.valid.load(Ordering::Acquire) {
            return None;
        }
        let value = self.counter(field).load(Ordering::Acquire);
        self.valid.load(Ordering::Acquire).then_some(value)
    }
    pub fn token(&self, field: Field) -> Option<u64> {
        let version = self.callbacks.quiet_version()?;
        let token = self.raw_token(field)?;
        (self.callbacks.quiet_version() == Some(version)).then_some(token)
    }
    /// Recheck immediately before setter and on both sides of exact readback.
    /// This is not a native atomic CAS: an external write can still race it.
    pub fn token_matches(&self, field: Field, expected: u64) -> bool {
        self.token(field) == Some(expected)
    }
    pub fn invalidate(&self) {
        self.valid.store(false, Ordering::Release)
    }
    fn advance(&self, field: Field) -> Option<u64> {
        if !self.valid.load(Ordering::Acquire) {
            return None;
        }
        // Bounded CAS; callback contention must not spin indefinitely.
        for _ in 0..8 {
            let old = self.counter(field).load(Ordering::Acquire);
            let Some(next) = old.checked_add(1) else {
                self.invalidate();
                return None;
            };
            if self
                .counter(field)
                .compare_exchange(old, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return self.valid.load(Ordering::Acquire).then_some(next);
            }
        }
        self.invalidate();
        None
    }
    /// FlowMix manual intent supersedes prior automation even when setter is a
    /// no-op and Windows sends no event. Caller separately cancels policy lease
    /// and pending disk receipt before this; manual write remains available if None.
    pub fn manual_intent(&self, field: Field) -> Option<u64> {
        self.advance(field)
    }
    /// Worker-only. Keeps bounded exact receipts so delayed callbacks can be
    /// correlated without pretending their older values are current readback.
    /// Release lock BEFORE COM call (callback can arrive synchronously).
    pub fn arm(&self, expected: u64, id: EventId, resulting_pair: Pair, origin: Origin) -> bool {
        if id.0 == [0; 16] || !self.token_matches(origin.field(), expected) {
            return false;
        }
        let mut book = match self.book.try_lock() {
            Ok(v) => v,
            Err(TryLockError::WouldBlock) => return false,
            Err(TryLockError::Poisoned(_)) => {
                self.invalidate();
                return false;
            }
        };
        if !self.token_matches(origin.field(), expected) || book.recent.iter().any(|r| r.id == id) {
            return false;
        }
        if book.recent.len() == book.limit {
            book.recent.pop_front();
        }
        book.recent.push_back(Receipt {
            id,
            resulting_pair,
            origin,
        });
        drop(book);
        self.token_matches(origin.field(), expected)
    }
    /// COM callback: copies scalars/GUID, nonblocking try_lock, no I/O, no
    /// allocations or COM calls. Any unrecognized/mismatched context supersedes
    /// the session's temporary field ownership conservatively (both fields).
    pub fn simple_change(
        &self,
        context: Option<EventId>,
        volume: f32,
        muted: bool,
    ) -> Notification {
        let Some(_callback) = self.callbacks.enter() else {
            self.invalidate();
            return Notification::Unavailable;
        };
        if self.raw_token(Field::Volume).is_none() {
            return Notification::Unavailable;
        }
        let Some(pair) = Pair::from_raw(volume, muted) else {
            self.invalidate();
            return Notification::Unavailable;
        };
        let book = match self.book.try_lock() {
            Ok(v) => v,
            Err(TryLockError::WouldBlock) | Err(TryLockError::Poisoned(_)) => {
                self.invalidate();
                return Notification::Unavailable;
            }
        };
        let receipt = context.and_then(|id| {
            book.recent
                .iter()
                .find(|r| r.id == id && r.resulting_pair == pair)
                .copied()
        });
        drop(book);
        if let Some(receipt) = receipt {
            if self.raw_token(Field::Volume).is_some() {
                Notification::OwnReceipt(receipt.origin)
            } else {
                Notification::Unavailable
            }
        } else if self.advance(Field::Volume).is_some() && self.advance(Field::Mute).is_some() {
            Notification::Foreign
        } else {
            Notification::Unavailable
        }
    }
    /// Disconnect, expired/unknown session, registration failure, bounded raw
    /// registry loss, observer queue overflow, topology ambiguity: all must
    /// revoke this observer. Active<->Inactive alone may preserve identity.
    pub fn disconnect(&self) {
        self.invalidate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn o() -> Observer {
        Observer::new(3).unwrap()
    }
    fn id(x: u8) -> EventId {
        EventId([x; 16])
    }
    fn p(v: f32, m: bool) -> Pair {
        Pair::from_raw(v, m).unwrap()
    }
    #[test]
    fn known_manual_volume_preserves_solo_mute_generation_and_reverse() {
        let x = o();
        let mute = x.token(Field::Mute).unwrap();
        let vol = x.token(Field::Volume).unwrap();
        let new_vol = x.manual_intent(Field::Volume).unwrap();
        assert_ne!(vol, new_vol);
        assert!(x.arm(new_vol, id(1), p(0.7, true), Origin::ManualVolume));
        assert_eq!(
            x.simple_change(Some(id(1)), 0.7, true),
            Notification::OwnReceipt(Origin::ManualVolume)
        );
        assert!(x.token_matches(Field::Mute, mute));
        let new_mute = x.manual_intent(Field::Mute).unwrap();
        assert_ne!(mute, new_mute);
        assert!(x.arm(new_mute, id(2), p(0.7, false), Origin::ManualMute));
        assert_eq!(
            x.simple_change(Some(id(2)), 0.7, false),
            Notification::OwnReceipt(Origin::ManualMute)
        );
        assert!(x.token_matches(Field::Volume, new_vol));
        assert_eq!(x.simple_change(None, 0.7, false), Notification::Foreign);
        assert!(!x.token_matches(Field::Volume, new_vol));
        assert!(!x.token_matches(Field::Mute, new_mute));
    }
    #[test]
    fn completed_callback_changes_fence_even_when_inflight_returns_to_zero() {
        let f = CallbackFence::default();
        let before = f.quiet_version().unwrap();
        let guard = f.enter().unwrap();
        assert_eq!(f.quiet_version(), None);
        drop(guard);
        assert_ne!(f.quiet_version(), Some(before));
        f.sequence.store(u64::MAX, Ordering::Release);
        drop(f.enter().unwrap());
        assert_eq!(f.quiet_version(), None);
        assert!(f.enter().is_none());
    }
    #[test]
    fn observer_unavailable_during_unclassified_callback() {
        let x = o();
        let old = x.token(Field::Volume).unwrap();
        let callback = x.callbacks.enter().unwrap();
        assert_eq!(x.token(Field::Volume), None);
        assert!(!x.arm(old, id(1), p(0.2, false), Origin::TemporaryVolume));
        drop(callback);
        assert_eq!(x.token(Field::Volume), Some(old));
    }
    #[test]
    fn exact_own_callback_does_not_change_generation_or_certify_readback() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
        assert_eq!(
            x.simple_change(Some(id(1)), 0.25, false),
            Notification::OwnReceipt(Origin::TemporaryVolume)
        );
        assert_eq!(x.token(Field::Volume), Some(g));
    }
    #[test]
    fn null_or_foreign_same_value_event_supersedes_even_without_scalar_delta() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
        assert_eq!(x.simple_change(None, 0.25, false), Notification::Foreign);
        assert!(!x.token_matches(Field::Volume, g));
        let g = x.token(Field::Volume).unwrap();
        assert_eq!(
            x.simple_change(Some(id(9)), 0.25, false),
            Notification::Foreign
        );
        assert!(!x.token_matches(Field::Volume, g));
    }
    #[test]
    fn own_guid_with_wrong_other_field_is_ambiguous() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
        assert_eq!(
            x.simple_change(Some(id(1)), 0.25, true),
            Notification::Foreign
        );
        assert!(!x.token_matches(Field::Volume, g));
    }
    #[test]
    fn delayed_matching_receipt_does_not_rewrite_or_invalidate_current_generation() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
        assert!(x.arm(g, id(2), p(0.10, false), Origin::TemporaryVolume));
        assert_eq!(
            x.simple_change(Some(id(2)), 0.10, false),
            Notification::OwnReceipt(Origin::TemporaryVolume)
        );
        assert_eq!(
            x.simple_change(Some(id(1)), 0.25, false),
            Notification::OwnReceipt(Origin::TemporaryVolume)
        );
        assert_eq!(x.token(Field::Volume), Some(g));
    }
    #[test]
    fn bounded_evicted_late_receipt_is_not_trusted() {
        let x = Observer::new(1).unwrap();
        let g = x.token(Field::Volume).unwrap();
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
        assert!(x.arm(g, id(2), p(0.10, false), Origin::TemporaryVolume));
        assert_eq!(
            x.simple_change(Some(id(1)), 0.25, false),
            Notification::Foreign
        );
        assert!(!x.token_matches(Field::Volume, g));
    }
    #[test]
    fn manual_same_value_intent_revokes_even_without_windows_callback() {
        let x = o();
        let old = x.token(Field::Volume).unwrap();
        let next = x.manual_intent(Field::Volume).unwrap();
        assert_ne!(old, next);
        assert!(x.arm(next, id(1), p(0.25, false), Origin::ManualVolume));
        assert_eq!(x.token(Field::Volume), Some(next));
    }
    #[test]
    fn manual_callback_preserves_manual_epoch_but_not_older_automation() {
        let x = o();
        let old = x.token(Field::Volume).unwrap();
        let next = x.manual_intent(Field::Volume).unwrap();
        assert!(x.arm(next, id(2), p(0.75, false), Origin::ManualVolume));
        assert_eq!(
            x.simple_change(Some(id(2)), 0.75, false),
            Notification::OwnReceipt(Origin::ManualVolume)
        );
        assert_eq!(x.token(Field::Volume), Some(next));
        assert!(!x.token_matches(Field::Volume, old));
    }
    #[test]
    fn foreign_event_between_prepare_and_arm_prevents_setter_preflight() {
        let x = o();
        let old = x.token(Field::Volume).unwrap();
        assert_eq!(x.simple_change(None, 0.9, false), Notification::Foreign);
        assert!(!x.arm(old, id(1), p(0.25, false), Origin::TemporaryVolume));
    }
    #[test]
    fn foreign_event_after_arm_before_setter_fails_final_preflight() {
        let x = o();
        let old = x.token(Field::Volume).unwrap();
        assert!(x.arm(old, id(1), p(0.25, false), Origin::TemporaryVolume));
        assert_eq!(x.simple_change(None, 0.9, false), Notification::Foreign);
        assert!(!x.token_matches(Field::Volume, old));
    }
    #[test]
    fn callback_lock_contention_fails_closed_instead_of_waiting() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        let guard = x.book.lock().unwrap();
        assert_eq!(
            x.simple_change(Some(id(5)), 0.25, false),
            Notification::Unavailable
        );
        drop(guard);
        assert_eq!(x.token(Field::Volume), None);
        assert!(!x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
    }
    #[test]
    fn bad_scalar_invalidates_observer() {
        for v in [f32::NAN, f32::INFINITY, -0.01, 1.1] {
            let x = o();
            assert_eq!(x.simple_change(None, v, false), Notification::Unavailable);
            assert_eq!(x.token(Field::Volume), None)
        }
    }
    #[test]
    fn disconnect_and_rebind_cannot_reuse_old_callback_receipt() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
        x.disconnect();
        assert_eq!(
            x.simple_change(Some(id(1)), 0.25, false),
            Notification::Unavailable
        );
        let new = o();
        let g = new.token(Field::Volume).unwrap();
        assert_eq!(
            new.simple_change(Some(id(1)), 0.25, false),
            Notification::Foreign
        );
        assert!(!new.token_matches(Field::Volume, g));
    }
    #[test]
    fn generation_overflow_cannot_wrap_to_earlier_lease() {
        let x = o();
        x.generation.store(u64::MAX, Ordering::Release);
        assert_eq!(x.simple_change(None, 0.4, true), Notification::Unavailable);
        assert_eq!(x.token(Field::Volume), None);
    }
    #[test]
    fn zero_and_duplicate_guid_refused() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        assert!(!x.arm(g, EventId([0; 16]), p(0.25, false), Origin::TemporaryVolume));
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume));
        assert!(!x.arm(g, id(1), p(0.50, false), Origin::TemporaryVolume));
    }
    #[test]
    fn exact_raw_bits_not_ui_epsilon_comparison() {
        let a = p(0.4, false);
        assert_eq!(a.raw_volume().to_bits(), 0.4f32.to_bits());
        let next = f32::from_bits(0.4f32.to_bits() + 1);
        assert_ne!(a, p(next, false));
        assert_eq!(p(-0.0, false), p(0.0, false));
    }
    #[test]
    fn receipt_after_setter_error_only_correlates_not_confirms() {
        let x = o();
        let g = x.token(Field::Volume).unwrap();
        assert!(x.arm(g, id(1), p(0.25, false), Origin::TemporaryVolume)); /* native setter error: coordinator retains unresolved Prepared */
        assert_eq!(
            x.simple_change(Some(id(1)), 0.25, false),
            Notification::OwnReceipt(Origin::TemporaryVolume)
        );
        assert_eq!(x.token(Field::Volume), Some(g)); /* classification is not Outcome::Owned */
    }
}
