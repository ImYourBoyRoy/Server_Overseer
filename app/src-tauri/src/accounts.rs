//! Saved accounts: a user name and a password the person chooses to keep, so a fleet-wide action does not ask
//! for the same sudo password on every machine.
//!
//! * The **password lives only in the operating system's keyring** (Secret Service on Linux, Keychain on macOS,
//!   Credential Manager on Windows), under this app's service name. Nothing here writes it to a file, a log, an
//!   argv or an environment variable, and no command returns it to the window: the window can only learn
//!   *whether* an account has one.
//! * `accounts.json` (mode 0600, in the app's config folder) holds the non-secret part: a label, the user name,
//!   a note, and which account each server uses to sign in over SSH and for sudo.
//! * SSH sign-in stays key-based. An "SSH account" decides the **user name** the app signs in as; the password is
//!   only ever sent to `sudo` on the server, as the first thing on its standard input, never to the daemon.
//! * `sudo` asks for the password of the account that signed in, so the sudo account's user name must be that
//!   account's. A mismatch is refused rather than sent to the wrong place.

use crate::inventory::{Host, valid_user};
use keyring_core::{CredentialStore, Entry};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use zeroize::Zeroizing;

/// The keyring service name every saved password is filed under.
pub const SERVICE: &str = "com.imyourboyroy.server-overseer";

/// The name passwords were filed under before the identifier changed. Read once to move them across.
const LEGACY_SERVICE: &str = "com.glassprovidence.server-overseer";

const MAX_ACCOUNTS: usize = 64;
const MAX_PASSWORD: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub username: String,
    #[serde(default)]
    pub note: String,
    /// Whether a password was saved for it. The password itself is only in the keyring.
    #[serde(default)]
    pub has_password: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Assignment {
    /// The account whose user name the app signs in as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
    /// The account whose password is given to sudo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sudo: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    accounts: Vec<Account>,
    #[serde(default)]
    assign: BTreeMap<String, Assignment>,
}

/// What the window may see: no secrets.
#[derive(Debug, Serialize)]
pub struct Book {
    pub accounts: Vec<Account>,
    pub assign: BTreeMap<String, Assignment>,
    /// Whether the keyring answered, and if not, why (a locked or missing keyring is the usual cause).
    pub vault_ok: bool,
    pub vault_message: String,
}

#[derive(Debug, Deserialize)]
pub struct AccountInput {
    #[serde(default)]
    pub id: Option<String>,
    pub label: String,
    pub username: String,
    #[serde(default)]
    pub note: String,
    /// A new password. `None` keeps the saved one.
    #[serde(default)]
    pub password: Option<String>,
    /// Forget the saved password (ignored when a new one is given).
    #[serde(default)]
    pub clear_password: bool,
}

// ---- the keyring ---------------------------------------------------------------------------------------

/// The operating system's own credential store: Secret Service on Linux, the login Keychain on macOS, Credential
/// Manager on Windows.
fn native_store() -> Result<Arc<CredentialStore>, String> {
    #[cfg(target_os = "linux")]
    {
        zbus_secret_service_keyring_store::Store::new().map(|s| s as Arc<CredentialStore>).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        apple_native_keyring_store::keychain::Store::new().map(|s| s as Arc<CredentialStore>).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "windows")]
    {
        windows_native_keyring_store::Store::new().map(|s| s as Arc<CredentialStore>).map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err("this system has no supported credential store".to_string())
    }
}

/// The place passwords are kept. The real one is the OS keyring; tests use an in-memory stand-in.
#[derive(Clone)]
pub struct Vault {
    store: Arc<CredentialStore>,
}

impl Vault {
    pub fn with_store(store: Arc<CredentialStore>) -> Self {
        Self { store }
    }

    /// The operating system's keyring, opened once.
    pub fn system() -> Result<Self, String> {
        static STORE: OnceLock<Result<Arc<CredentialStore>, String>> = OnceLock::new();
        let opened = STORE.get_or_init(|| {
            native_store().map_err(|e| format!("The system keyring is not available: {e}. Passwords cannot be saved without it."))
        });
        opened.clone().map(Self::with_store)
    }

    fn entry_in(&self, service: &str, id: &str) -> Result<Entry, String> {
        Entry::new_in_store(&self.store, service, &format!("account/{id}")).map_err(|e| e.to_string())
    }

    fn entry(&self, id: &str) -> Result<Entry, String> {
        self.entry_in(SERVICE, id)
    }

    pub fn put(&self, id: &str, password: &str) -> Result<(), String> {
        self.entry(id)?.set_password(password).map_err(|e| format!("The keyring would not save it: {e}"))
    }

    pub fn get(&self, id: &str) -> Result<Option<Zeroizing<String>>, String> {
        match self.entry(id)?.get_password() {
            Ok(p) => return Ok(Some(Zeroizing::new(p))),
            Err(keyring_core::Error::NoEntry) => {}
            Err(e) => return Err(format!("The keyring could not be read: {e}")),
        }
        // Saved under the old service name: move it to the current one, then forget the old copy.
        let old = self.entry_in(LEGACY_SERVICE, id)?;
        match old.get_password() {
            Ok(p) => {
                let p = Zeroizing::new(p);
                if self.put(id, &p).is_ok() {
                    let _ = old.delete_credential();
                }
                Ok(Some(p))
            }
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("The keyring could not be read: {e}")),
        }
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        for service in [SERVICE, LEGACY_SERVICE] {
            match self.entry_in(service, id)?.delete_credential() {
                Ok(()) | Err(keyring_core::Error::NoEntry) => {}
                Err(e) => return Err(format!("The keyring would not forget it: {e}")),
            }
        }
        Ok(())
    }
}

// ---- the non-secret file -------------------------------------------------------------------------------

fn path() -> std::path::PathBuf {
    crate::registry::config_dir().join("accounts.json")
}

fn read() -> Result<File, String> {
    match std::fs::read_to_string(path()) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("accounts.json could not be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn write(file: &File) -> Result<(), String> {
    let dir = crate::registry::config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    overseer_proto::fsperm::private_dir(&dir).map_err(|e| e.to_string())?;
    let target = path();
    let tmp = target.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    overseer_proto::fsperm::private_file(&tmp).map_err(|e| e.to_string())?;
    overseer_proto::fsperm::replace_file(&tmp, &target).map_err(|e| e.to_string())
}

fn clean_text(s: &str, max: usize, what: &str) -> Result<String, String> {
    let t = s.trim();
    if t.chars().count() > max || t.chars().any(|c| c.is_control()) {
        return Err(format!("{what} is at most {max} characters with no control characters."));
    }
    Ok(t.to_string())
}

/// A password goes to `sudo` as one line of standard input, so it cannot contain a line break or a NUL.
pub fn valid_password(p: &str) -> Result<(), String> {
    if p.is_empty() {
        return Err("The password is empty.".into());
    }
    if p.len() > MAX_PASSWORD {
        return Err(format!("A password is at most {MAX_PASSWORD} characters."));
    }
    if p.contains(['\n', '\r', '\0']) {
        return Err("A password cannot contain a line break.".into());
    }
    Ok(())
}

// ---- operations ----------------------------------------------------------------------------------------

/// Everything the window may show. The keyring is not touched, so listing never prompts to unlock it.
pub fn book(vault_state: Result<(), String>) -> Result<Book, String> {
    let f = read()?;
    Ok(Book { accounts: f.accounts, assign: f.assign, vault_ok: vault_state.is_ok(), vault_message: vault_state.err().unwrap_or_default() })
}

/// Create or change an account. Returns its id.
pub fn save_account(vault: &Vault, input: AccountInput) -> Result<String, String> {
    let label = clean_text(&input.label, 40, "A label")?;
    if label.is_empty() {
        return Err("Give the account a label.".into());
    }
    let username = input.username.trim().to_string();
    if !valid_user(&username) {
        return Err("The user name has characters that are not allowed.".into());
    }
    let note = clean_text(&input.note, 120, "A note")?;
    let new_password = match input.password.as_deref() {
        Some(p) if !p.is_empty() => {
            valid_password(p)?;
            Some(p.to_string())
        }
        _ => None,
    };

    let mut f = read()?;
    if f.accounts.iter().any(|a| a.label.eq_ignore_ascii_case(&label) && Some(&a.id) != input.id.as_ref()) {
        return Err(format!("There is already an account called {label:?}."));
    }
    let id = match &input.id {
        Some(id) => {
            if !f.accounts.iter().any(|a| &a.id == id) {
                return Err("That account no longer exists.".into());
            }
            id.clone()
        }
        None => {
            if f.accounts.len() >= MAX_ACCOUNTS {
                return Err(format!("At most {MAX_ACCOUNTS} accounts."));
            }
            (1..).map(|n| format!("a{n}")).find(|c| !f.accounts.iter().any(|a| &a.id == c)).unwrap_or_default()
        }
    };

    // The keyring first: an account never claims a password the keyring does not hold.
    let mut has_password = f.accounts.iter().find(|a| a.id == id).is_some_and(|a| a.has_password);
    if let Some(p) = &new_password {
        vault.put(&id, p)?;
        has_password = true;
    } else if input.clear_password && has_password {
        vault.remove(&id)?;
        has_password = false;
    }

    let account = Account { id: id.clone(), label, username, note, has_password };
    match f.accounts.iter_mut().find(|a| a.id == id) {
        Some(slot) => *slot = account,
        None => f.accounts.push(account),
    }
    write(&f)?;
    Ok(id)
}

/// Delete an account, its saved password and every assignment that used it.
pub fn delete_account(vault: &Vault, id: &str) -> Result<(), String> {
    let mut f = read()?;
    if !f.accounts.iter().any(|a| a.id == id) {
        return Ok(());
    }
    vault.remove(id)?;
    f.accounts.retain(|a| a.id != id);
    for a in f.assign.values_mut() {
        if a.ssh.as_deref() == Some(id) {
            a.ssh = None;
        }
        if a.sudo.as_deref() == Some(id) {
            a.sudo = None;
        }
    }
    f.assign.retain(|_, a| a.ssh.is_some() || a.sudo.is_some());
    write(&f)
}

/// Choose the accounts a server uses. `None` clears a slot.
pub fn assign(host: &str, ssh: Option<String>, sudo: Option<String>) -> Result<(), String> {
    let mut f = read()?;
    for id in [&ssh, &sudo].into_iter().flatten() {
        if !f.accounts.iter().any(|a| &a.id == id) {
            return Err("That account no longer exists.".into());
        }
    }
    if ssh.is_none() && sudo.is_none() {
        f.assign.remove(host);
    } else {
        f.assign.insert(host.to_string(), Assignment { ssh, sudo });
    }
    write(&f)
}

/// Layer each server's SSH account over its user name. A missing or unreadable file changes nothing.
pub fn apply(hosts: &mut [Host]) {
    let Ok(f) = read() else { return };
    for h in hosts.iter_mut().filter(|h| !h.local) {
        let Some(a) = f.assign.get(&h.id) else { continue };
        let Some(acct) = a.ssh.as_ref().and_then(|id| f.accounts.iter().find(|x| &x.id == id)) else { continue };
        if valid_user(&acct.username) {
            h.user = acct.username.clone();
            h.login_account = acct.label.clone();
        }
    }
}

/// The password sudo needs for this server, or a sentence saying why there is none. `login_user` is the account
/// the app signs in as: sudo asks for that user's password, so the saved one must belong to the same user name.
pub fn sudo_secret(vault: &Vault, host_id: &str, login_user: &str) -> Result<crate::installer::Secret, String> {
    let f = read()?;
    let id =
        f.assign.get(host_id).and_then(|a| a.sudo.clone()).ok_or_else(|| {
            "No sudo account is chosen for this server. Pick one in its Connection tab or on the Accounts page.".to_string()
        })?;
    let acct =
        f.accounts.iter().find(|a| a.id == id).ok_or_else(|| "The sudo account for this server was deleted. Pick another.".to_string())?;
    if acct.username != login_user {
        return Err(format!(
            "The sudo account {:?} is for the user {:?}, but the app signs in to this server as {:?}. sudo asks for the password of the user that signed in, so choose an account for {:?}.",
            acct.label, acct.username, login_user, login_user
        ));
    }
    if !acct.has_password {
        return Err(format!("The account {:?} has no saved password. Add one in Accounts.", acct.label));
    }
    let pw = vault
        .get(&id)?
        .ok_or_else(|| format!("The keyring no longer holds a password for {:?}. Enter it again in Accounts.", acct.label))?;
    Ok(crate::installer::Secret::new(pw.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::with_config;

    fn vault() -> Vault {
        Vault::with_store(keyring_core::mock::Store::new().unwrap())
    }

    fn input(label: &str, user: &str, password: Option<&str>) -> AccountInput {
        AccountInput {
            id: None,
            label: label.into(),
            username: user.into(),
            note: String::new(),
            password: password.map(Into::into),
            clear_password: false,
        }
    }

    #[test]
    fn a_password_saved_under_the_old_service_name_is_moved_when_read() {
        let v = vault();
        v.entry_in(LEGACY_SERVICE, "acc1").unwrap().set_password("pw-old").unwrap();
        assert_eq!(v.get("acc1").unwrap().as_deref().map(String::as_str), Some("pw-old"));
        // Now under the current name, and gone from the old one.
        assert_eq!(v.entry("acc1").unwrap().get_password().unwrap(), "pw-old");
        assert!(matches!(v.entry_in(LEGACY_SERVICE, "acc1").unwrap().get_password(), Err(keyring_core::Error::NoEntry)));
        v.remove("acc1").unwrap();
        assert!(v.get("acc1").unwrap().is_none());
    }

    #[test]
    fn a_password_goes_to_the_keyring_and_never_to_the_file_or_the_window() {
        with_config(|dir| {
            let v = vault();
            let id = save_account(&v, input("Build servers", "alice", Some("correct horse battery"))).unwrap();
            let file = std::fs::read_to_string(dir.join("accounts.json")).unwrap();
            assert!(!file.contains("correct horse"), "the file must not hold the password: {file}");
            let shown = serde_json::to_string(&book(Ok(())).unwrap()).unwrap();
            assert!(!shown.contains("correct horse") && shown.contains("\"has_password\":true"));
            assert_eq!(v.get(&id).unwrap().unwrap().as_str(), "correct horse battery");
            if cfg!(unix) {
                assert_eq!(overseer_proto::fsperm::mode_bits(dir.join("accounts.json")), Some(0o600));
            }
        });
    }

    #[test]
    fn editing_keeps_the_password_unless_told_otherwise() {
        with_config(|_| {
            let v = vault();
            let id = save_account(&v, input("A", "alice", Some("one"))).unwrap();
            let mut edit = input("A renamed", "alice", None);
            edit.id = Some(id.clone());
            save_account(&v, edit).unwrap();
            assert_eq!(v.get(&id).unwrap().unwrap().as_str(), "one");
            let mut change = input("A renamed", "alice", Some("two"));
            change.id = Some(id.clone());
            save_account(&v, change).unwrap();
            assert_eq!(v.get(&id).unwrap().unwrap().as_str(), "two");
            let mut clear = input("A renamed", "alice", None);
            clear.id = Some(id.clone());
            clear.clear_password = true;
            save_account(&v, clear).unwrap();
            assert!(v.get(&id).unwrap().is_none());
            assert!(!book(Ok(())).unwrap().accounts[0].has_password);
        });
    }

    #[test]
    fn bad_input_is_refused_before_anything_is_stored() {
        with_config(|_| {
            let v = vault();
            assert!(save_account(&v, input("", "alice", None)).is_err());
            assert!(save_account(&v, input("A", "bad user; rm", None)).is_err());
            assert!(save_account(&v, input("A", "alice", Some("line\nbreak"))).is_err());
            assert!(save_account(&v, input("A", "alice", Some(&"x".repeat(300)))).is_err());
            assert!(book(Ok(())).unwrap().accounts.is_empty());
            save_account(&v, input("Same", "alice", None)).unwrap();
            assert!(save_account(&v, input("same", "root", None)).is_err(), "labels are unique");
        });
    }

    #[test]
    fn deleting_an_account_forgets_its_password_and_every_use_of_it() {
        with_config(|_| {
            let v = vault();
            let id = save_account(&v, input("A", "alice", Some("pw"))).unwrap();
            assign("builder", Some(id.clone()), Some(id.clone())).unwrap();
            assign("spare", None, Some(id.clone())).unwrap();
            delete_account(&v, &id).unwrap();
            let b = book(Ok(())).unwrap();
            assert!(b.accounts.is_empty() && b.assign.is_empty());
            assert!(v.get(&id).unwrap().is_none());
        });
    }

    #[test]
    fn assignment_needs_real_accounts() {
        with_config(|_| {
            assert!(assign("builder", Some("a9".into()), None).is_err());
        });
    }

    #[test]
    fn the_sudo_password_is_only_handed_over_for_the_user_that_signs_in() {
        with_config(|_| {
            let v = vault();
            assert!(sudo_secret(&v, "builder", "alice").unwrap_err().contains("No sudo account"));
            let mine = save_account(&v, input("Mine", "alice", Some("pw-mine"))).unwrap();
            let other = save_account(&v, input("Root", "root", Some("pw-root"))).unwrap();
            let none = save_account(&v, input("No password", "alice", None)).unwrap();
            assign("builder", None, Some(mine.clone())).unwrap();
            assert!(sudo_secret(&v, "builder", "alice").is_ok());
            let wrong_user = sudo_secret(&v, "builder", "deploy").unwrap_err();
            assert!(wrong_user.contains("signs in"), "{wrong_user}");
            assign("builder", None, Some(other)).unwrap();
            assert!(sudo_secret(&v, "builder", "alice").unwrap_err().contains("\"root\""));
            assign("builder", None, Some(none)).unwrap();
            assert!(sudo_secret(&v, "builder", "alice").unwrap_err().contains("no saved password"));
            // The keyring lost it behind our back.
            assign("builder", None, Some(mine.clone())).unwrap();
            v.remove(&mine).unwrap();
            assert!(sudo_secret(&v, "builder", "alice").unwrap_err().contains("no longer holds"));
        });
    }

    #[test]
    fn an_ssh_account_sets_the_user_name_the_app_signs_in_as() {
        with_config(|_| {
            let v = vault();
            let id = save_account(&v, input("Deploy", "deploy", None)).unwrap();
            assign("spare", Some(id), None).unwrap();
            let mut hosts = vec![crate::inventory::tests_host("spare", "alice"), crate::inventory::tests_host("builder", "alice")];
            apply(&mut hosts);
            assert_eq!((hosts[0].user.as_str(), hosts[0].login_account.as_str()), ("deploy", "Deploy"));
            assert_eq!((hosts[1].user.as_str(), hosts[1].login_account.as_str()), ("alice", ""));
        });
    }

    /// Against the real keyring, on a blocking thread as the app does it. Writes one throwaway entry and removes
    /// it: `cargo test --lib -- --ignored real_keyring`. A locked keyring may ask to be unlocked.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "uses the real system keyring"]
    async fn real_keyring_round_trip() {
        let out = tokio::task::spawn_blocking(|| {
            let v = Vault::system()?;
            v.put("zz-test-ignore", "not-a-real-password")?;
            let got = v.get("zz-test-ignore")?.map(|p| p.to_string());
            v.remove("zz-test-ignore")?;
            let gone = v.get("zz-test-ignore")?.is_none();
            Ok::<_, String>((got, gone))
        })
        .await
        .unwrap();
        let (got, gone) = out.expect("the keyring answered");
        assert_eq!(got.as_deref(), Some("not-a-real-password"));
        assert!(gone);
    }
}
