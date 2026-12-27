//! Pure monitoring policy. No device I/O; workers supply authoritative observations.
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MonitorEndpoints {
    pub input: String,
    pub output: String,
}
pub(crate) fn follows_default(id: Option<&str>) -> bool {
    id.is_none_or(str::is_empty)
}
pub(crate) fn resolve_monitor_pair(
    input: Option<&str>,
    output: Option<&str>,
    default_input: Option<&str>,
    default_output: Option<&str>,
) -> Result<MonitorEndpoints, String> {
    let input = input
        .filter(|s| !s.is_empty())
        .or(default_input.filter(|s| !s.is_empty()))
        .ok_or("No confirmed default microphone for sidetone")?;
    let output = output
        .filter(|s| !s.is_empty())
        .or(default_output.filter(|s| !s.is_empty()))
        .ok_or("No confirmed default output for sidetone")?;
    Ok(MonitorEndpoints {
        input: input.to_owned(),
        output: output.to_owned(),
    })
}
/// Keep the existing global mic-mute as an additional gate, but never monitor a
/// captured endpoint whose actual mute state cannot be confirmed.
pub(crate) fn monitor_mic_muted(
    global: bool,
    actual: Result<bool, String>,
) -> Result<bool, String> {
    actual
        .map(|m| global || m)
        .map_err(|e| format!("Cannot verify captured microphone mute: {e}"))
}
/// Call exactly once after a successful GetBuffer. Always release even if the
/// paired render/processing call failed, and preserve both errors if necessary.
pub(crate) fn finish_acquired_packet<T>(
    body: Result<T, String>,
    release: impl FnOnce() -> Result<(), String>,
) -> Result<T, String> {
    let released = release();
    match (body, released) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(e), Ok(())) | (Ok(_), Err(e)) => Err(e),
        (Err(first), Err(second)) => Err(format!("{first}; {second}")),
    }
}
/// Backoff is tied to the failed topology, not the slider-generation counter.
/// Numeric reloads may wake the thread, but cannot create a stream-reopen storm.
#[derive(Default)]
pub(crate) struct RetryGate<T> {
    failed: Option<(T, Instant, String)>,
}
impl<T> RetryGate<T> {
    pub(crate) fn clear(&mut self) {
        self.failed = None;
    }
    pub(crate) fn record(&mut self, config: T, at: Instant, delay: Duration, error: String) {
        self.failed = Some((config, at + delay, error));
    }
    pub(crate) fn remaining(
        &mut self,
        config: &T,
        now: Instant,
        same: impl FnOnce(&T, &T) -> bool,
    ) -> Option<(Duration, String)> {
        if let Some((old, due, error)) = &self.failed {
            if same(old, config) && now < *due {
                return Some((*due - now, error.clone()));
            }
        }
        self.failed = None;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn numeric_reload_does_not_skip_retry_deadline_but_endpoint_change_can() {
        let t = Instant::now();
        let mut retry = RetryGate::default();
        retry.record(("A", 10), t, Duration::from_millis(800), "failed".into());
        assert_eq!(
            retry.remaining(&("A", 99), t + Duration::from_millis(100), |a, b| a.0
                == b.0),
            Some((Duration::from_millis(700), "failed".into()))
        );
        assert_eq!(
            retry.remaining(&("A", 25), t + Duration::from_millis(800), |a, b| a.0
                == b.0),
            None
        );
        retry.record(("A", 10), t, Duration::from_millis(1200), "failed".into());
        assert_eq!(
            retry.remaining(&("B", 10), t + Duration::from_millis(50), |a, b| a.0 == b.0),
            None
        );
    }
    #[test]
    fn implicit_default_changes_reopen_but_explicit_ids_do_not_move() {
        let defaults = resolve_monitor_pair(None, None, Some("micA"), Some("headsetA")).unwrap();
        assert_ne!(
            defaults,
            resolve_monitor_pair(None, None, Some("micB"), Some("headsetA")).unwrap()
        );
        assert_ne!(
            defaults,
            resolve_monitor_pair(None, None, Some("micA"), Some("headsetB")).unwrap()
        );
        let explicit = resolve_monitor_pair(
            Some("micA"),
            Some("headsetA"),
            Some("micB"),
            Some("headsetB"),
        )
        .unwrap();
        assert_eq!(defaults, explicit);
        assert!(follows_default(None));
        assert!(follows_default(Some("")));
        assert!(!follows_default(Some("micA")));
    }
    #[test]
    fn unknown_implicit_endpoint_fails_closed_even_when_old_pair_known() {
        assert!(resolve_monitor_pair(None, None, None, Some("headsetA")).is_err());
        assert!(resolve_monitor_pair(Some("micA"), None, None, None).is_err());
        assert!(resolve_monitor_pair(Some("micA"), Some("headsetA"), None, None).is_ok());
    }
    #[test]
    fn monitor_gate_obeys_actual_capture_mute_and_global_mute_and_fails_unknown() {
        assert!(!monitor_mic_muted(false, Ok(false)).unwrap());
        assert!(monitor_mic_muted(false, Ok(true)).unwrap());
        assert!(monitor_mic_muted(true, Ok(false)).unwrap());
        assert!(monitor_mic_muted(false, Err("endpoint lost".into())).is_err());
        assert!(monitor_mic_muted(true, Err("endpoint lost".into())).is_err());
    }
    #[test]
    fn nested_render_failure_releases_render_then_capture_once_each() {
        let render = Cell::new(0);
        let capture = Cell::new(0);
        let body = finish_acquired_packet::<()>(Err("render processing failed".into()), || {
            render.set(render.get() + 1);
            Err("render release failed".into())
        });
        let error = finish_acquired_packet(body, || {
            assert_eq!(render.get(), 1);
            capture.set(capture.get() + 1);
            Ok(())
        })
        .unwrap_err();
        assert_eq!(render.get(), 1);
        assert_eq!(capture.get(), 1);
        assert!(
            error.contains("render processing failed") && error.contains("render release failed")
        );
    }
    #[test]
    fn acquired_packet_release_on_success_render_failure_and_release_failure() {
        let calls = Cell::new(0);
        assert_eq!(
            finish_acquired_packet(Ok(7), || {
                calls.set(calls.get() + 1);
                Ok(())
            })
            .unwrap(),
            7
        );
        let err = finish_acquired_packet::<()>(Err("render failed".into()), || {
            calls.set(calls.get() + 1);
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err, "render failed");
        let err = finish_acquired_packet(Ok(()), || {
            calls.set(calls.get() + 1);
            Err("capture release failed".into())
        })
        .unwrap_err();
        assert_eq!(err, "capture release failed");
        let err = finish_acquired_packet::<()>(Err("render release failed".into()), || {
            calls.set(calls.get() + 1);
            Err("capture release failed".into())
        })
        .unwrap_err();
        assert!(err.contains("render release failed") && err.contains("capture release failed"));
        assert_eq!(calls.get(), 4);
    }
}
