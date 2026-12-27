//! A Windows default endpoint affects three independent roles. Require a known
//! baseline and confirm each role; compensate only confirmed writes still owned.
//! No OS calls here: the adapter supplies the verified active target and role I/O.

pub(super) fn set_roles_confirmed(
    target: &str,
    mut read: impl FnMut(usize) -> Option<String>,
    write: impl FnMut(usize, &str) -> Result<(), String>,
) -> Result<(), String> {
    let [Some(a), Some(b), Some(c)] = std::array::from_fn(&mut read) else {
        return Err(
            "Cannot confirm prior default endpoint for every role; no change attempted".into(),
        );
    };
    if target.is_empty() || [&a, &b, &c].iter().any(|id| id.is_empty()) {
        return Err("Invalid or unknown endpoint; no change attempted".into());
    }
    change_selected_roles(target, [Some(a), Some(b), Some(c)], read, write)
}

/// Automatic replug may write only roles with a continuous observed lease.
/// Unlike a user-selected new default, an unrelated role is never read back,
/// changed, or compensated by this transaction. Console proof is mandatory.
pub(super) fn restore_roles_confirmed(
    target: &str,
    prior: [Option<String>; 3],
    read: impl FnMut(usize) -> Option<String>,
    write: impl FnMut(usize, &str) -> Result<(), String>,
) -> Result<(), String> {
    if prior[0].is_none() {
        return Err("Automatic default restoration lost Console ownership; no change attempted".into());
    }
    change_selected_roles(target, prior, read, write)
}

fn change_selected_roles(
    target: &str,
    prior: [Option<String>; 3],
    mut read: impl FnMut(usize) -> Option<String>,
    mut write: impl FnMut(usize, &str) -> Result<(), String>,
) -> Result<(), String> {
    if target.is_empty() || prior.iter().flatten().any(|id| id.is_empty()) {
        return Err("Invalid or unknown endpoint; no change attempted".into());
    }
    if prior.iter().enumerate().any(|(i, expected)| {
        expected.as_ref().is_some_and(|id| read(i).as_deref() != Some(id.as_str()))
    }) {
        return Err("Default endpoint changed before operation; no change attempted".into());
    }
    let mut touched = [false; 3];
    let result = (|| {
        for (role, baseline) in prior.iter().enumerate() {
            let Some(baseline) = baseline.as_deref() else { continue; };
            if read(role).as_deref() != Some(baseline) {
                return Err("Default endpoint changed during operation".to_owned());
            }
            if baseline == target {
                continue;
            }
            let written = write(role, target);
            let observed = read(role);
            // Some APIs may report failure after a mutation: only readback is
            // eligible for compensation, never the assumed setter result.
            touched[role] = observed.as_deref() == Some(target);
            written?;
            if !touched[role] {
                return Err("Default endpoint change not confirmed for role".to_owned());
            }
        }
        if (0..3).any(|role| prior[role].is_some() && read(role).as_deref() != Some(target)) {
            return Err("Default endpoint readback disagrees across roles".to_owned());
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(()),
        Err(err) => {
            for role in (0..3).rev().filter(|role| touched[*role]) {
                // An external edit that no longer matches our write wins.
                if read(role).as_deref() == Some(target) {
                    if let Some(baseline) = prior[role].as_deref() {
                        let _ = write(role, baseline);
                    }
                }
            }
            if (0..3).all(|role| prior[role].as_ref().is_none_or(|id| read(role).as_deref() == Some(id.as_str()))) {
                Err(format!(
                    "{err}; prior default roles confirmed unchanged or restored"
                ))
            } else {
                Err(format!(
                    "{err}; prior default roles could not all be confirmed restored"
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    fn state() -> RefCell<[String; 3]> {
        RefCell::new(["A".into(), "B".into(), "C".into()])
    }
    #[test]
    fn all_roles_confirmed_after_split_baseline() {
        let roles = state();
        set_roles_confirmed(
            "D",
            |i| Some(roles.borrow()[i].clone()),
            |i, id| {
                roles.borrow_mut()[i] = id.into();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(*roles.borrow(), ["D", "D", "D"]);
    }
    #[test]
    fn partial_failure_rolls_back_first_confirmed_role() {
        let roles = state();
        let error = set_roles_confirmed(
            "D",
            |i| Some(roles.borrow()[i].clone()),
            |i, id| {
                if i == 1 && id == "D" {
                    return Err("setter failed".into());
                }
                roles.borrow_mut()[i] = id.into();
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(*roles.borrow(), ["A", "B", "C"]);
        assert!(error.contains("confirmed unchanged or restored"));
    }
    #[test]
    fn failing_setter_that_mutated_is_compensated_when_confirmed() {
        let roles = state();
        let error = set_roles_confirmed(
            "D",
            |i| Some(roles.borrow()[i].clone()),
            |i, id| {
                roles.borrow_mut()[i] = id.into();
                if i == 1 && id == "D" {
                    Err("mutated then failed".into())
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();
        assert_eq!(*roles.borrow(), ["A", "B", "C"]);
        assert!(error.contains("confirmed unchanged or restored"));
    }
    #[test]
    fn unknown_prior_role_never_writes() {
        let calls = Cell::new(0);
        let err = set_roles_confirmed(
            "D",
            |i| (i != 1).then(|| "A".into()),
            |_, _| {
                calls.set(calls.get() + 1);
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(calls.get(), 0);
        assert!(err.contains("no change attempted"));
    }
    #[test]
    fn newer_external_value_is_not_overwritten_on_failed_transaction() {
        let roles = state();
        let error = set_roles_confirmed(
            "D",
            |i| Some(roles.borrow()[i].clone()),
            |i, id| {
                if i == 1 && id == "D" {
                    roles.borrow_mut()[0] = "external".into();
                    return Err("setter failed".into());
                }
                roles.borrow_mut()[i] = id.into();
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(*roles.borrow(), ["external", "B", "C"]);
        assert!(error.contains("could not all be confirmed restored"));
    }
    #[test]
    fn selective_restore_preserves_unowned_role_even_during_compensation() {
        let roles = RefCell::new(["B".to_owned(), "B".to_owned(), "C".to_owned()]);
        let prior = [Some("B".to_owned()), Some("B".to_owned()), None];
        let error = restore_roles_confirmed(
            "A", prior.clone(),
            |i| { assert_ne!(i, 2); Some(roles.borrow()[i].clone()) },
            |i, id| {
                assert_ne!(i, 2);
                roles.borrow_mut()[i] = id.to_owned();
                if i == 1 && id == "A" { Err("mutated then failed".into()) } else { Ok(()) }
            },
        ).unwrap_err();
        assert!(error.contains("confirmed unchanged or restored"));
        assert_eq!(*roles.borrow(), ["B", "B", "C"]);
        restore_roles_confirmed(
            "A", prior,
            |i| { assert_ne!(i, 2); Some(roles.borrow()[i].clone()) },
            |i, id| { assert_ne!(i, 2); roles.borrow_mut()[i] = id.to_owned(); Ok(()) },
        ).unwrap();
        assert_eq!(*roles.borrow(), ["A", "A", "C"]);
    }

    #[test]
    fn selective_restore_preflight_rejects_stale_roles_without_any_write() {
        let roles = RefCell::new(["B".to_owned(), "external".to_owned(), "C".to_owned()]);
        let writes = Cell::new(0);
        let prior = [Some("B".to_owned()), Some("B".to_owned()), None];
        let error = restore_roles_confirmed(
            "A", prior,
            |i| Some(roles.borrow()[i].clone()),
            |_, _| { writes.set(writes.get() + 1); Ok(()) },
        ).unwrap_err();
        assert!(error.contains("no change attempted"));
        assert_eq!(writes.get(), 0);
        let error = restore_roles_confirmed(
            "A", [None, Some("B".into()), None],
            |_| panic!("no Console ownership must not read roles"),
            |_, _| panic!("no Console ownership must not write roles"),
        ).unwrap_err();
        assert!(error.contains("Console ownership"));
    }

    #[test]
    fn unknown_readback_never_claims_success_or_writes_unconfirmed_role_back() {
        let roles = state();
        let lost = Cell::new(false);
        let rollback_calls = Cell::new(0);
        let error = set_roles_confirmed(
            "D",
            |i| {
                if i == 1 && lost.get() {
                    None
                } else {
                    Some(roles.borrow()[i].clone())
                }
            },
            |i, id| {
                if i == 1 && id == "D" {
                    roles.borrow_mut()[i] = id.into();
                    lost.set(true);
                } else {
                    if i == 1 {
                        rollback_calls.set(rollback_calls.get() + 1);
                    }
                    roles.borrow_mut()[i] = id.into();
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(rollback_calls.get(), 0);
        assert_eq!(*roles.borrow(), ["A", "D", "C"]);
        assert!(error.contains("could not all be confirmed restored"));
    }
}
