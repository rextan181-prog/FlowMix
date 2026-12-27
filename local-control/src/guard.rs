use crate::{Failure, Result};
/// Check the exact live COM state without exporting paths. Several sessions of the
/// same application are valid; opaque keys shared by different binaries are not.
pub fn writable<'a>(
    key: &str,
    protected: bool,
    sessions: impl IntoIterator<Item = (&'a str, &'a str, bool)>,
) -> Result<()> {
    if protected {
        return Err(Failure::new(
            "protected",
            "Locked, linked, or solo-managed channel; use FlowMix",
        ));
    }
    let mut origin = None;
    for (_, path, is_system) in sessions.into_iter().filter(|(k, _, _)| *k == key) {
        if path.is_empty() || is_system {
            return Err(Failure::new(
                "protected",
                "Unidentified or system audio channel",
            ));
        }
        if origin.is_some_and(|p: &str| !p.eq_ignore_ascii_case(path)) {
            return Err(Failure::new("ambiguous", "Conflicting live app identities"));
        }
        origin = Some(path);
    }
    origin
        .map(|_| ())
        .ok_or_else(|| Failure::new("not_found", "No live session for exact app key"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_live_match_does_not_update_an_offline_pin() {
        assert_eq!(
            writable("A", false, [("a", "foo.exe", false)])
                .unwrap_err()
                .code,
            "not_found"
        )
    }
    #[test]
    fn duplicate_name_different_binary_is_ambiguous() {
        assert_eq!(
            writable(
                "x",
                false,
                [("x", "one/foo.exe", false), ("x", "two/foo.exe", false)]
            )
            .unwrap_err()
            .code,
            "ambiguous"
        )
    }
    #[test]
    fn same_binary_multiple_sessions_allowed() {
        assert!(writable(
            "x",
            false,
            [
                ("x", "One/a.exe", false),
                ("x", "one/A.EXE", false),
                ("other", "unrelated", true)
            ]
        )
        .is_ok())
    }
    #[test]
    fn protected_policy_checked_before_any_write() {
        for (gate, rows) in [
            (true, vec![("x", "one", false)]),
            (false, vec![("x", "", false)]),
            (false, vec![("x", "one", false), ("x", "one", true)]),
        ] {
            assert_eq!(writable("x", gate, rows).unwrap_err().code, "protected")
        }
    }
}
