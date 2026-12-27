use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub mod guard;
#[cfg(windows)]
pub mod pipe;

pub const MAX_REQUEST: usize = 8192;
pub const MAX_RESPONSE: usize = 524288;
pub const USAGE: &str = "flowmixctl apps list | apps get <app_key> | apps volume <app_key> <0..100> | apps mute <app_key> <on|off> | profiles list | profiles apply <profile_id>";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub v: u32,
    pub command: Command,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    AppsList {},
    AppGet { app_key: String },
    AppVolume { app_key: String, percent: u8 },
    AppMute { app_key: String, muted: bool },
    ProfilesList {},
    ProfileApply { profile_id: String },
}
impl Command {
    pub fn mutates(&self) -> bool {
        matches!(
            self,
            Self::AppVolume { .. } | Self::AppMute { .. } | Self::ProfileApply { .. }
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub code: String,
    pub message: String,
}
pub type Result<T> = std::result::Result<T, Failure>;
impl Failure {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    pub fn exit(&self) -> i32 {
        match self.code.as_str() {
            "invalid_arguments" | "invalid_request" | "protocol_version" => 2,
            "offline" | "busy" | "not_ready" => 3,
            "not_found" | "ambiguous" | "protected" => 4,
            "permission_denied" => 5,
            "timeout" | "outcome_unknown" => 6,
            _ => 7,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub v: u32,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Failure>,
}
impl Reply {
    pub fn from_result(res: Result<Value>) -> Self {
        match res {
            Ok(v) => Self {
                v: 1,
                ok: true,
                data: Some(v),
                error: None,
            },
            Err(e) => Self {
                v: 1,
                ok: false,
                data: None,
                error: Some(e),
            },
        }
    }
    pub fn valid(&self) -> bool {
        self.v == 1
            && if self.ok {
                self.data.is_some() && self.error.is_none()
            } else {
                self.data.is_none() && self.error.as_ref().is_some_and(|e| !e.code.is_empty())
            }
    }
}
pub fn validate(req: &Request) -> Result<()> {
    if req.v != 1 {
        return Err(Failure::new("protocol_version", "Expected protocol v1"));
    }
    let id = match &req.command {
        Command::AppGet { app_key } | Command::AppMute { app_key, .. } => Some(app_key),
        Command::AppVolume { app_key, percent } => {
            if *percent > 100 {
                return Err(Failure::new("invalid_request", "Volume must be 0..100"));
            }
            Some(app_key)
        }
        Command::ProfileApply { profile_id } => Some(profile_id),
        _ => None,
    };
    if id.is_some_and(|s| s.trim().is_empty() || s.len() > 2048 || s.chars().any(char::is_control))
    {
        return Err(Failure::new(
            "invalid_request",
            "Pass the exact opaque ID returned by list",
        ));
    }
    Ok(())
}
pub fn parse(xs: &[String]) -> Result<Request> {
    let xs: Vec<_> = xs.iter().map(String::as_str).collect();
    let bad = || Failure::new("invalid_arguments", USAGE);
    let command = match xs.as_slice() {
        ["apps", "list"] => Command::AppsList {},
        ["apps", "get", id] => Command::AppGet {
            app_key: (*id).into(),
        },
        ["apps", "volume", id, p] if !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) => {
            Command::AppVolume {
                app_key: (*id).into(),
                percent: p.parse::<u8>().map_err(|_| bad())?,
            }
        }
        ["apps", "mute", id, "on"] => Command::AppMute {
            app_key: (*id).into(),
            muted: true,
        },
        ["apps", "mute", id, "off"] => Command::AppMute {
            app_key: (*id).into(),
            muted: false,
        },
        ["profiles", "list"] => Command::ProfilesList {},
        ["profiles", "apply", id] => Command::ProfileApply {
            profile_id: (*id).into(),
        },
        _ => return Err(bad()),
    };
    let req = Request { v: 1, command };
    validate(&req).map_err(|_| bad())?;
    Ok(req)
}
pub fn exact<'a, T, F>(rows: &'a [T], key: &str, id: F) -> Result<&'a T>
where
    F: Fn(&T) -> &str,
{
    let mut found = rows.iter().filter(|row| id(row) == key);
    match (found.next(), found.next()) {
        (None, _) => Err(Failure::new("not_found", "Exact ID is absent; list again")),
        (Some(_), Some(_)) => Err(Failure::new(
            "ambiguous",
            "ID is not unique; nothing changed",
        )),
        (Some(row), None) => Ok(row),
    }
}
pub fn applied() -> Value {
    json!({"applied":true})
}
#[cfg(test)]
mod tests {
    use super::*;
    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }
    #[test]
    fn all_verbs() {
        for x in [
            &["apps", "list"][..],
            &["apps", "get", "exact key"],
            &["apps", "volume", "x", "0"],
            &["apps", "volume", "x", "100"],
            &["apps", "mute", "x", "on"],
            &["apps", "mute", "x", "off"],
            &["profiles", "list"],
            &["profiles", "apply", "UUID-A"],
        ] {
            let req = parse(&args(x)).unwrap();
            assert_eq!(
                serde_json::from_slice::<Request>(&serde_json::to_vec(&req).unwrap()).unwrap(),
                req
            )
        }
    }
    #[test]
    fn rejects_bad_inputs() {
        for x in [
            &["apps", "volume", "x", "101"][..],
            &["apps", "volume", "x", "1.5"],
            &["apps", "volume", "x", "-1"],
            &["apps", "volume", "x", "+3"],
            &["apps", "mute", "x", "toggle"],
            &["apps", "get", " "],
            &["apps", "list", "extra"],
            &["profiles", "apply", "a\nb"],
            &["http", "http://localhost"],
            &["apps", "mute", "", "on"],
        ] {
            assert!(parse(&args(x)).is_err())
        }
    }
    #[test]
    fn rejects_unknown_fields_and_versions() {
        for s in [
            r#"{"v":1,"command":{"op":"apps_list","remote":true}}"#,
            r#"{"v":1,"command":{"op":"profile_delete","profile_id":"x"}}"#,
            r#"{"v":1,"command":{"op":"apps_list"},"extra":42}"#,
        ] {
            assert!(serde_json::from_str::<Request>(s).is_err())
        }
        let r = Request {
            v: 2,
            command: Command::AppsList {},
        };
        assert_eq!(validate(&r).unwrap_err().code, "protocol_version")
    }
    #[test]
    fn exact_never_picks_first() {
        assert_eq!(
            exact(&["App-A", "App-A"], "App-A", |x| *x)
                .unwrap_err()
                .code,
            "ambiguous"
        );
        assert_eq!(
            exact(&["App-A"], "app-a", |x| *x).unwrap_err().code,
            "not_found"
        );
        assert_eq!(
            *exact(&["App-A", "app-a"], "app-a", |x| *x).unwrap(),
            "app-a"
        )
    }
    #[test]
    fn envelope_and_limit() {
        let ok = Reply::from_result(Ok(applied()));
        assert!(ok.valid());
        assert_eq!(
            serde_json::to_value(ok).unwrap(),
            json!({"v":1,"ok":true,"data":{"applied":true}})
        );
        let bad = Reply {
            v: 1,
            ok: true,
            data: Some(applied()),
            error: Some(Failure::new("x", "x")),
        };
        assert!(!bad.valid());
        assert!(validate(&Request {
            v: 1,
            command: Command::AppGet {
                app_key: "x".repeat(2049)
            }
        })
        .is_err());
    }
}
