//! Account names, the install record's shape, and who may call the daemon. Shared by the executor (which writes the
//! record), the daemon (which reads who may call it on every connection) and the CLI.
//!
//! The record is `/etc/overseer/install.json`: root-owned, one JSON line, no secrets.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const INSTALL_RECORD: &str = "/etc/overseer/install.json";
/// Most users, and most groups, the access list may hold.
pub const MAX_ACCESS: usize = 64;

/// A user or group name Overseer will handle: letters, digits, `_ . -`, starting with a letter or underscore, at most 32.
pub fn valid_account_name(n: &str) -> bool {
    n.len() <= 32
        && n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Whether the installer made the account the daemon runs as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountOrigin {
    /// Created at the person's request (by the installer, or by a switch). Overseer may offer to remove it.
    Created,
    /// An account that was already on the host; Overseer only runs as it and never removes it.
    Existing,
    /// No install record: installed before records existed, or by hand.
    Unknown,
}

/// The account to run as, as a person chose it. Nothing is created unless the choice says `create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum AccountSpec {
    /// An account that already exists. It is not changed.
    Existing { user: String },
    /// Create a dedicated system account and a group of the same name (refused if either exists).
    Create { name: String },
}

impl AccountSpec {
    pub fn name(&self) -> &str {
        match self {
            AccountSpec::Existing { user } => user,
            AccountSpec::Create { name } => name,
        }
    }
}

/// The parts of the record the daemon and the status read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Record {
    pub origin: Option<AccountOrigin>,
    pub users: Vec<String>,
    pub groups: Vec<String>,
    /// The account before the last switch, and whether it was created by Overseer.
    pub previous: Option<(String, AccountOrigin)>,
}

/// Names in a record are short printable words; anything else is data, not a name.
fn names(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter(|n| valid_account_name(n)).map(String::from).collect())
        .unwrap_or_default()
}

fn origin_of(s: Option<&str>) -> AccountOrigin {
    match s {
        Some("created") => AccountOrigin::Created,
        Some("existing") => AccountOrigin::Existing,
        _ => AccountOrigin::Unknown,
    }
}

/// A record that cannot be read gives `None`, never a guess.
pub fn parse_record(text: &str) -> Option<Record> {
    let v = serde_json::from_str::<Value>(text).ok()?;
    if !v.is_object() {
        return None;
    }
    let origin = Some(origin_of(v.pointer("/account/mode").and_then(Value::as_str)));
    let previous = v
        .get("previous_account")
        .and_then(Value::as_str)
        .filter(|n| valid_account_name(n))
        .map(|n| (n.to_string(), origin_of(v.get("previous_origin").and_then(Value::as_str))));
    Some(Record { origin, users: names(v.pointer("/access/users")), groups: names(v.pointer("/access/groups")), previous })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_installer_rule() {
        for ok in ["overseer", "svc-overseer", "_svc", "a.b", "A1"] {
            assert!(valid_account_name(ok), "{ok}");
        }
        for bad in ["", "1abc", "-x", "a b", "a;b", "$(x)", &"x".repeat(33)] {
            assert!(!valid_account_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_record_says_who_made_the_account_who_may_call_and_what_it_replaced() {
        let t = r#"{"account":{"user":"overseer","mode":"created"},"access":{"users":["alice","bob"],"groups":["ops"]},"previous_account":"old-svc","previous_origin":"created"}"#;
        let r = parse_record(t).unwrap();
        assert_eq!(r.origin, Some(AccountOrigin::Created));
        assert_eq!((r.users, r.groups), (vec!["alice".to_string(), "bob".into()], vec!["ops".to_string()]));
        assert_eq!(r.previous, Some(("old-svc".to_string(), AccountOrigin::Created)));
    }

    #[test]
    fn an_unreadable_record_is_none_and_hostile_names_are_dropped() {
        for t in ["", "not json", "[]", "5"] {
            assert_eq!(parse_record(t), None, "{t}");
        }
        assert_eq!(parse_record(r#"{"account":{"mode":"bespoke"}}"#).unwrap().origin, Some(AccountOrigin::Unknown));
        let r = parse_record(r#"{"account":{"mode":"created"},"access":{"users":["ok","bad name","$(x)","",7],"groups":[null,"fine"]},"previous_account":"a b"}"#).unwrap();
        assert_eq!(r.users, vec!["ok".to_string()]);
        assert_eq!(r.groups, vec!["fine".to_string()]);
        assert_eq!(r.previous, None);
    }
}
