use serde_json::Value;
use std::process::Command;
#[test]
fn help_and_invalid_argv_are_handled_before_connecting() {
    let e = env!("CARGO_BIN_EXE_flowmixctl");
    let help = Command::new(e).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8(help.stdout)
        .unwrap()
        .contains("profiles apply"));
    for argv in [
        vec![],
        vec!["apps", "volume", "test", "101"],
        vec!["apps", "mute", "test", "toggle"],
        vec!["profiles", "apply", ""],
        vec!["--host", "127.0.0.1"],
    ] {
        let r = Command::new(e).args(argv).output().unwrap();
        assert_eq!(r.status.code(), Some(2));
        assert!(r.stderr.is_empty());
        let reply: Value = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(reply["v"], 1);
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["error"]["code"], "invalid_arguments");
    }
}
