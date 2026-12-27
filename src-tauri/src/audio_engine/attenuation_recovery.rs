//! Keep temporary attenuation recovery until a native write actually succeeds.

#[derive(Default)]
pub(super) struct RestoreRetry {
    failure_reported: bool,
}

pub(super) struct RestoreResult<E> {
    pub(super) confirmed: bool,
    pub(super) first_error: Option<E>,
}

impl RestoreRetry {
    pub(super) fn record<E>(&mut self, result: Result<(), E>) -> RestoreResult<E> {
        match result {
            Ok(()) => {
                self.failure_reported = false;
                RestoreResult { confirmed: true, first_error: None }
            }
            Err(err) => {
                let previously_reported = std::mem::replace(&mut self.failure_reported, true);
                RestoreResult { confirmed: false, first_error: (!previously_reported).then_some(err) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn failed_restore_preserves_entry_and_first_failure_is_reported_once() {
        let mut retry = RestoreRetry::default();
        let mut tracked = BTreeMap::from([("example", 0.8f32)]);
        let first = retry.record(Err("device unavailable"));
        if first.confirmed { tracked.remove("example"); }
        assert_eq!(first.first_error, Some("device unavailable"));
        assert_eq!(tracked.get("example"), Some(&0.8));
        for _ in 0..100 {
            let next = retry.record(Err("still unavailable"));
            if next.confirmed { tracked.remove("example"); }
            assert_eq!(next.first_error, None);
            assert_eq!(tracked.get("example"), Some(&0.8));
        }
        // A successful retry ends recovery; a different later failure is visible.
        let success = retry.record::<&str>(Ok(()));
        if success.confirmed { tracked.remove("example"); }
        assert!(tracked.is_empty());
        assert_eq!(retry.record(Err("new failure")).first_error, Some("new failure"));
    }

    #[test]
    fn clean_first_restore_is_confirmed_without_a_warning() {
        let mut retry = RestoreRetry::default();
        let result=retry.record::<&str>(Ok(()));
        assert!(result.confirmed);
        assert_eq!(result.first_error, None);
    }
}
