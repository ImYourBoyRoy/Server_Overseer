//! Which account the daemon runs as, for the status. Read only: nothing here creates, changes or removes an account.
//!
//! The installer writes `/etc/overseer/install.json` (root-owned) when it runs: the account, whether it created it, and
//! who it allowed to call the daemon. The executor reads it, and resolves the live account from the system, so the
//! status shows what is really running even when the record is missing (a host installed before records existed).

use nix::unistd::{Group, Uid, User, getgrouplist};
use overseer_proto::account::parse_record;
use overseer_proto::{AccountInfo, AccountOrigin, PreviousAccount};
use std::ffi::CString;
use std::path::Path;

pub use overseer_proto::account::INSTALL_RECORD;

/// The account the daemon runs as: the one non-root uid the executor accepts.
pub fn account_info(allowed_uids: &[u32], record: &Path, note: &Path) -> Option<AccountInfo> {
    let uid = allowed_uids.iter().copied().find(|u| *u != 0)?;
    let user = User::from_uid(Uid::from_raw(uid)).ok().flatten()?;
    let group = Group::from_gid(user.gid).ok().flatten().map(|g| g.name).unwrap_or_else(|| user.gid.to_string());
    let cname = CString::new(user.name.clone()).ok()?;
    let mut groups = vec![group.clone()];
    for gid in getgrouplist(&cname, user.gid).unwrap_or_default() {
        if let Some(g) = Group::from_gid(gid).ok().flatten()
            && !groups.contains(&g.name)
        {
            groups.push(g.name);
        }
    }
    let rec = std::fs::read_to_string(record).ok().and_then(|t| parse_record(&t)).unwrap_or_default();
    let note = std::fs::read_to_string(note).ok().map(|t| t.trim().chars().take(400).collect::<String>()).filter(|t| !t.is_empty());
    Some(AccountInfo {
        user: user.name,
        uid,
        group,
        groups,
        origin: rec.origin.unwrap_or(AccountOrigin::Unknown),
        allowed_users: rec.users,
        allowed_groups: rec.groups,
        previous: rec.previous.map(|(user, origin)| PreviousAccount { user, origin }),
        note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> std::path::PathBuf {
        std::path::PathBuf::from("/nonexistent/x")
    }

    #[test]
    fn the_live_account_is_resolved_from_the_system_not_assumed() {
        let me = nix::unistd::getuid().as_raw();
        assert!(account_info(&[0], &none(), &none()).is_none(), "root alone is not a service account");
        let a = account_info(&[0, me], &none(), &none()).unwrap();
        assert_eq!(a.uid, me);
        assert_eq!(a.origin, AccountOrigin::Unknown, "no record: the origin is not guessed");
        assert_eq!(a.groups.first(), Some(&a.group), "the primary group comes first");
        assert_eq!(User::from_uid(Uid::from_raw(me)).unwrap().unwrap().name, a.user);
        assert!(a.previous.is_none() && a.note.is_none());
    }

    #[test]
    fn a_record_and_a_note_next_to_the_account_are_used() {
        let me = nix::unistd::getuid().as_raw();
        let dir = tempfile::tempdir().unwrap();
        let rec = dir.path().join("install.json");
        std::fs::write(
            &rec,
            r#"{"account":{"mode":"existing"},"access":{"users":["alice"],"groups":["ops"]},"previous_account":"old-svc","previous_origin":"created"}"#,
        )
        .unwrap();
        let note = dir.path().join("note");
        std::fs::write(&note, "the last switch was undone\n").unwrap();
        let a = account_info(&[0, me], &rec, &note).unwrap();
        assert_eq!(
            (a.origin, a.allowed_users, a.allowed_groups),
            (AccountOrigin::Existing, vec!["alice".to_string()], vec!["ops".to_string()])
        );
        assert_eq!(a.previous, Some(PreviousAccount { user: "old-svc".into(), origin: AccountOrigin::Created }));
        assert_eq!(a.note.as_deref(), Some("the last switch was undone"));
    }
}
