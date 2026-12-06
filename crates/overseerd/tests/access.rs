//! Who may call the daemon: root, named users and members of named existing groups. Nothing is assumed about a group
//! called `overseer`, and nothing here creates or changes an account.

use nix::unistd::{Group, Uid, User, getgid, getuid};
use overseerd::{Config, authorize};

fn my_group_name() -> String {
    Group::from_gid(getgid()).unwrap().unwrap().name
}

#[test]
fn by_default_only_root_may_call() {
    let cfg = Config::production();
    assert!(cfg.client_groups.is_empty() && cfg.extra_uids.is_empty(), "no group is assumed");
    assert!(authorize(&cfg, 0).is_some());
    if getuid().as_raw() != 0 {
        assert!(authorize(&cfg, getuid().as_raw()).is_none());
    }
}

#[test]
fn a_named_user_may_call_and_others_may_not() {
    let me = getuid().as_raw();
    if me == 0 {
        return;
    }
    let mut cfg = Config::production();
    cfg.extra_uids = vec![me];
    let caller = authorize(&cfg, me).expect("a named user is allowed");
    assert_eq!(caller.name, User::from_uid(Uid::from_raw(me)).unwrap().unwrap().name);
    assert!(authorize(&cfg, me.wrapping_add(1)).is_none());
}

#[test]
fn members_of_a_named_existing_group_may_call() {
    if getuid().as_raw() == 0 {
        return;
    }
    let mut cfg = Config::production();
    cfg.client_groups = vec![my_group_name()];
    assert!(authorize(&cfg, getuid().as_raw()).is_some(), "my own primary group admits me");
}

#[test]
fn a_group_that_does_not_exist_or_does_not_include_the_caller_admits_nobody() {
    if getuid().as_raw() == 0 {
        return;
    }
    let me = getuid().as_raw();
    let mut cfg = Config::production();
    cfg.client_groups = vec!["no-such-group-overseer-test".into()];
    assert!(authorize(&cfg, me).is_none(), "a missing group is not created and admits no one");
    // `root` is a real group that an ordinary account is not in
    cfg.client_groups = vec!["root".into()];
    assert!(authorize(&cfg, me).is_none());
}

fn write_record(dir: &std::path::Path, users: &str, groups: &str) -> std::path::PathBuf {
    let p = dir.join("install.json");
    std::fs::write(&p, format!(r#"{{"account":{{"mode":"created"}},"access":{{"users":[{users}],"groups":[{groups}]}}}}"#)).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap(); // whatever the umask was
    p
}

/// The access file is honoured only when root owns it. A test cannot make root's file, so what is checked here is the
/// other half: a file this user owns is never trusted, whatever it says.
#[test]
fn an_access_file_that_root_does_not_own_is_ignored() {
    let me = getuid().as_raw();
    if me == 0 {
        return;
    }
    let name = User::from_uid(Uid::from_raw(me)).unwrap().unwrap().name;
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::production();
    cfg.access_file = Some(write_record(dir.path(), &format!("\"{name}\""), ""));
    assert!(authorize(&cfg, me).is_none(), "a record the caller could have written themselves must not admit them");
    cfg.access_file = Some(dir.path().join("missing.json"));
    assert!(authorize(&cfg, me).is_none(), "a missing file admits nobody");
}

#[test]
fn a_trusted_access_file_admits_listed_users_and_groups_and_is_read_fresh_each_time() {
    use std::os::unix::fs::PermissionsExt;
    let me = getuid().as_raw();
    if me == 0 {
        return;
    }
    let name = User::from_uid(Uid::from_raw(me)).unwrap().unwrap().name;
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::production();
    cfg.access_owner = me; // stands in for root in this test
    let path = write_record(dir.path(), "", "");
    cfg.access_file = Some(path.clone());
    assert!(authorize(&cfg, me).is_none(), "an empty list admits nobody");
    write_record(dir.path(), &format!("\"{name}\""), "");
    assert!(authorize(&cfg, me).is_some(), "a change takes effect on the next connection, with no restart");
    write_record(dir.path(), "", &format!("\"{}\"", my_group_name()));
    assert!(authorize(&cfg, me).is_some(), "a listed group admits its members");
    write_record(dir.path(), "\"someone-else\"", "");
    assert!(authorize(&cfg, me).is_none(), "removing a name removes the access");
    write_record(dir.path(), &format!("\"{name}\""), "");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(authorize(&cfg, me).is_none(), "a file anyone can write is not trusted");
}
