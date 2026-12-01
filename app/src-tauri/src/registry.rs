//! Servers added from this app, and per-host settings for ANY host. They live in the app's own file
//! (`~/.config/overseer/hosts.yaml`), never in Server_Manager's inventory, which this app only reads. A
//! setting for an inventory host is an *override* layered on top of the inventory entry. Every field is
//! validated before it is stored (and again on every read), because addresses and user names later become ssh
//! arguments.

use crate::inventory::{Address, Host, MAX_ADDRESSES, valid_addr, valid_user};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn yes() -> bool {
    true
}

fn ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoredAddress {
    pub addr: String,
    #[serde(default)]
    pub label: String,
    /// A disabled address is kept and can be tested, but is never used to connect.
    #[serde(default = "yes")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoredHost {
    pub id: String,
    pub user: String,
    /// The one private key to use for this server.
    pub ssh_key: String,
    #[serde(default)]
    pub role: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    pub addresses: Vec<StoredAddress>,
    /// Run the read-only status checks over SSH for this host.
    #[serde(default = "yes")]
    pub monitor: bool,
    /// Re-check automatically every N minutes; 0 means only when asked.
    #[serde(default)]
    pub refresh_minutes: u32,
}

/// Settings that replace what the inventory (or the stored server) says. Absent fields change nothing.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HostSettings {
    pub user: Option<String>,
    pub ssh_key: Option<String>,
    pub port: Option<u16>,
    pub addresses: Option<Vec<StoredAddress>>,
    pub monitor: Option<bool>,
    pub refresh_minutes: Option<u32>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    servers: Vec<StoredHost>,
    #[serde(default)]
    overrides: BTreeMap<String, HostSettings>,
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("OVERSEER_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(x).join("overseer");
    }
    crate::inventory::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config").join("overseer")
}

pub fn path() -> PathBuf {
    config_dir().join("hosts.yaml")
}

fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
}

const REFRESH_MAX: u32 = 1440;

fn validate_addresses(list: &[StoredAddress]) -> Result<(), String> {
    if list.is_empty() {
        return Err("Add at least one address.".into());
    }
    if list.len() > MAX_ADDRESSES {
        return Err(format!("A server can have at most {MAX_ADDRESSES} addresses."));
    }
    for (i, a) in list.iter().enumerate() {
        if !valid_addr(&a.addr) {
            return Err(format!("Address {} ({:?}) is not a valid host name or IP address.", i + 1, a.addr));
        }
        if list[..i].iter().any(|b| b.addr == a.addr) {
            return Err(format!("The address {} is listed twice.", a.addr));
        }
        if a.label.len() > 24 || a.label.chars().any(|c| c.is_control()) {
            return Err("An address label is at most 24 characters.".into());
        }
    }
    if !list.iter().any(|a| a.enabled) {
        return Err("At least one address must be enabled, or the app cannot connect.".into());
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), String> {
    if key.ends_with(".pub") || !crate::inventory::expand(key).is_file() {
        return Err("Pick a private SSH key file that exists (not the .pub file).".into());
    }
    Ok(())
}

fn validate_common(user: &str, port: u16, refresh: u32) -> Result<(), String> {
    if !valid_user(user) {
        return Err("The SSH user name has characters that are not allowed.".into());
    }
    if port == 0 {
        return Err("The SSH port must be between 1 and 65535.".into());
    }
    if refresh > REFRESH_MAX {
        return Err("Automatic refresh is at most once a day (1440 minutes).".into());
    }
    Ok(())
}

pub fn validate(h: &StoredHost) -> Result<(), String> {
    if !valid_id(&h.id) || h.id == "this-device" {
        return Err("The name must be 1 to 32 characters: lowercase letters, digits, '-' or '_', starting with a letter or digit.".into());
    }
    validate_common(&h.user, h.port, h.refresh_minutes)?;
    validate_addresses(&h.addresses)?;
    if h.role.len() > 60 || h.role.chars().any(|c| c.is_control()) {
        return Err("The role is at most 60 characters.".into());
    }
    validate_key(&h.ssh_key)
}

pub fn validate_settings(s: &HostSettings) -> Result<(), String> {
    if let Some(u) = &s.user {
        validate_common(u, s.port.unwrap_or(22), s.refresh_minutes.unwrap_or(0))?;
    } else {
        validate_common("x", s.port.unwrap_or(22), s.refresh_minutes.unwrap_or(0))?;
    }
    if let Some(a) = &s.addresses {
        validate_addresses(a)?;
    }
    if let Some(k) = &s.ssh_key {
        validate_key(k)?;
    }
    Ok(())
}

fn read_file() -> Result<File, String> {
    let p = path();
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(File::default()),
        Err(e) => return Err(e.to_string()),
    };
    serde_norway::from_str(&text).map_err(|e| e.to_string())
}

fn write_file(file: &File) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let text = serde_norway::to_string(file).map_err(|e| e.to_string())?;
    let target = path();
    let tmp = target.with_extension("yaml.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())
}

/// A hand-edited file is revalidated on every read: a bad entry is dropped, not trusted.
pub fn load() -> Result<Vec<StoredHost>, String> {
    Ok(read_file()?.servers.into_iter().filter(|h| validate(h).is_ok()).collect())
}

pub fn load_overrides() -> Result<BTreeMap<String, HostSettings>, String> {
    Ok(read_file()?.overrides.into_iter().filter(|(_, s)| validate_settings(s).is_ok()).collect())
}

pub fn add(host: StoredHost, taken_ids: &[String]) -> Result<(), String> {
    validate(&host)?;
    if taken_ids.iter().any(|t| t == &host.id) {
        return Err(format!("A server named {:?} already exists.", host.id));
    }
    let mut file = read_file()?;
    if file.servers.iter().any(|h| h.id == host.id) {
        return Err(format!("A server named {:?} already exists.", host.id));
    }
    file.servers.push(host);
    write_file(&file)
}

/// Forget a server added here, and any settings stored for it.
pub fn remove(id: &str) -> Result<bool, String> {
    let mut file = read_file()?;
    let before = file.servers.len();
    file.servers.retain(|h| h.id != id);
    file.overrides.remove(id);
    if file.servers.len() == before {
        return Ok(false);
    }
    write_file(&file)?;
    Ok(true)
}

/// Store settings for a host (inventory or added here). An empty `HostSettings` clears the override.
pub fn set_settings(id: &str, settings: HostSettings) -> Result<(), String> {
    validate_settings(&settings)?;
    let mut file = read_file()?;
    if settings == HostSettings::default() {
        file.overrides.remove(id);
    } else {
        file.overrides.insert(id.to_string(), settings);
    }
    write_file(&file)
}

pub fn clear_settings(id: &str) -> Result<(), String> {
    let mut file = read_file()?;
    if file.overrides.remove(id).is_some() {
        write_file(&file)?;
    }
    Ok(())
}

/// What the connection editor sends: every field, as the person left it.
#[derive(Debug, Clone, Deserialize)]
pub struct ConnectionInput {
    pub user: String,
    pub ssh_key: String,
    pub port: u16,
    pub addresses: Vec<StoredAddress>,
    pub monitor: bool,
    pub refresh_minutes: u32,
}

/// Keep only what differs from the base host, so a setting the person did not touch keeps following the
/// inventory, and "nothing differs" becomes an empty override (a reset).
pub fn settings_diff(base: &Host, input: &ConnectionInput) -> HostSettings {
    let base_addrs: Vec<StoredAddress> =
        base.addresses.iter().map(|a| StoredAddress { addr: a.addr.clone(), label: a.label.clone(), enabled: a.enabled }).collect();
    let input_addrs: Vec<StoredAddress> = input
        .addresses
        .iter()
        .map(|a| StoredAddress {
            addr: a.addr.trim().to_string(),
            label: if a.label.trim().is_empty() { "address".into() } else { a.label.trim().to_string() },
            enabled: a.enabled,
        })
        .collect();
    HostSettings {
        user: (input.user != base.user).then(|| input.user.clone()),
        ssh_key: (base.keys.first().map(|k| k.as_path()) != Some(crate::inventory::expand(&input.ssh_key).as_path()))
            .then(|| input.ssh_key.clone()),
        port: (input.port != base.port).then_some(input.port),
        addresses: (input_addrs != base_addrs).then_some(input_addrs),
        monitor: (input.monitor != base.monitor).then_some(input.monitor),
        refresh_minutes: (input.refresh_minutes != base.refresh_minutes).then_some(input.refresh_minutes),
    }
}

fn to_address(a: StoredAddress) -> Address {
    Address { addr: a.addr, label: if a.label.is_empty() { "address".into() } else { a.label }, enabled: a.enabled }
}

/// Layer stored settings over a host. Only present fields change anything.
pub fn apply(host: &mut Host, s: &HostSettings) {
    if let Some(u) = &s.user {
        host.user = u.clone();
    }
    if let Some(k) = &s.ssh_key {
        host.keys = vec![crate::inventory::expand(k)];
    }
    if let Some(p) = s.port {
        host.port = p;
    }
    if let Some(a) = &s.addresses {
        host.addresses = a.iter().cloned().map(to_address).collect();
    }
    if let Some(m) = s.monitor {
        host.monitor = m;
    }
    if let Some(r) = s.refresh_minutes {
        host.refresh_minutes = r;
    }
    host.overridden = true;
}

impl StoredHost {
    pub fn into_host(self) -> Host {
        Host {
            name: self.id.clone(),
            id: self.id,
            role: if self.role.is_empty() { "added here".into() } else { self.role },
            tags: Vec::new(),
            user: self.user,
            local: false,
            source: "app".into(),
            removable: true,
            port: self.port,
            monitor: self.monitor,
            refresh_minutes: self.refresh_minutes,
            key_path: String::new(),
            overridden: false,
            login_account: String::new(),
            addresses: self.addresses.into_iter().map(to_address).collect(),
            keys: vec![crate::inventory::expand(&self.ssh_key)],
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Tests that touch the config dir share one environment variable, so they run one at a time.
    pub(crate) static ENV: Mutex<()> = Mutex::new(());

    pub(crate) fn with_config<T>(f: impl FnOnce(&std::path::Path) -> T) -> T {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: serialised by ENV; no other thread reads this variable while the lock is held.
        unsafe { std::env::set_var("OVERSEER_CONFIG_DIR", dir.path()) };
        let out = f(dir.path());
        unsafe { std::env::remove_var("OVERSEER_CONFIG_DIR") };
        out
    }

    fn key(dir: &std::path::Path) -> String {
        let p = dir.join("id_test");
        std::fs::write(&p, "not a real key").unwrap();
        p.display().to_string()
    }

    fn addr(a: &str, enabled: bool) -> StoredAddress {
        StoredAddress { addr: a.into(), label: "lan".into(), enabled }
    }

    fn host(dir: &std::path::Path, id: &str) -> StoredHost {
        StoredHost {
            id: id.into(),
            user: "alice".into(),
            ssh_key: key(dir),
            role: "nas".into(),
            port: 22,
            addresses: vec![addr("10.0.0.5", true)],
            monitor: true,
            refresh_minutes: 0,
        }
    }

    #[test]
    fn a_valid_server_is_stored_with_private_permissions_and_read_back() {
        with_config(|dir| {
            add(host(dir, "nas1"), &[]).unwrap();
            let mode = std::fs::metadata(path()).unwrap().permissions();
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(mode.mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(dir).unwrap().permissions().mode() & 0o777, 0o700);
            let back = load().unwrap();
            assert_eq!(back.len(), 1);
            let h = back[0].clone().into_host();
            assert!(
                h.removable
                    && h.source == "app"
                    && h.addresses[0].label == "lan"
                    && h.addresses[0].enabled
                    && h.keys.len() == 1
                    && h.port == 22
                    && h.monitor
            );
        });
    }

    #[test]
    fn older_files_without_the_new_fields_still_load_with_sensible_defaults() {
        with_config(|dir| {
            let k = key(dir);
            std::fs::write(path(), format!("servers:\n- id: old\n  user: alice\n  ssh_key: {k}\n  addresses:\n  - addr: 10.0.0.9\n"))
                .unwrap();
            let h = load().unwrap().remove(0);
            assert_eq!((h.port, h.monitor, h.refresh_minutes, h.addresses[0].enabled), (22, true, 0, true));
        });
    }

    #[test]
    fn duplicates_and_inventory_name_clashes_are_refused() {
        with_config(|dir| {
            add(host(dir, "nas1"), &[]).unwrap();
            assert!(add(host(dir, "nas1"), &[]).unwrap_err().contains("already exists"));
            assert!(add(host(dir, "builder"), &["builder".into()]).unwrap_err().contains("already exists"));
        });
    }

    #[test]
    fn bad_names_users_ports_addresses_and_keys_are_refused() {
        with_config(|dir| {
            let ok = host(dir, "nas1");
            for bad_id in ["", "A", "-x", "a b", "a/b", "this-device", &"x".repeat(33)] {
                assert!(validate(&StoredHost { id: bad_id.into(), ..ok.clone() }).is_err(), "{bad_id:?}");
            }
            assert!(validate(&StoredHost { user: "-oProxyCommand=x".into(), ..ok.clone() }).is_err());
            assert!(validate(&StoredHost { port: 0, ..ok.clone() }).is_err());
            assert!(validate(&StoredHost { refresh_minutes: 5000, ..ok.clone() }).is_err());
            for bad in ["-oProxyCommand=evil", "a b", "a;b", "", "host name"] {
                assert!(validate(&StoredHost { addresses: vec![addr(bad, true)], ..ok.clone() }).is_err(), "{bad:?}");
            }
            assert!(validate(&StoredHost { addresses: vec![], ..ok.clone() }).is_err());
            assert!(validate(&StoredHost { ssh_key: format!("{}.pub", ok.ssh_key), ..ok.clone() }).is_err());
            assert!(validate(&StoredHost { ssh_key: "/nonexistent/key".into(), ..ok.clone() }).is_err());
        });
    }

    #[test]
    fn a_server_may_have_eight_addresses_but_not_nine_or_a_repeat_or_none_enabled() {
        with_config(|dir| {
            let many = |n: usize| (0..n).map(|i| addr(&format!("10.0.0.{}", i + 1), true)).collect::<Vec<_>>();
            assert!(validate(&StoredHost { addresses: many(8), ..host(dir, "a") }).is_ok());
            assert!(validate(&StoredHost { addresses: many(9), ..host(dir, "a") }).unwrap_err().contains("at most 8"));
            let mut dup = many(2);
            dup[1].addr = dup[0].addr.clone();
            assert!(validate(&StoredHost { addresses: dup, ..host(dir, "a") }).unwrap_err().contains("twice"));
            let off = vec![addr("10.0.0.1", false), addr("10.0.0.2", false)];
            assert!(validate(&StoredHost { addresses: off, ..host(dir, "a") }).unwrap_err().contains("must be enabled"));
        });
    }

    #[test]
    fn removal_only_touches_the_named_server_and_a_hand_edited_bad_entry_is_dropped() {
        with_config(|dir| {
            add(host(dir, "a"), &[]).unwrap();
            add(host(dir, "b"), &[]).unwrap();
            assert!(remove("a").unwrap());
            assert!(!remove("a").unwrap());
            assert_eq!(load().unwrap().iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), vec!["b"]);
            let mut text = std::fs::read_to_string(path()).unwrap();
            text.push_str("- id: BAD NAME\n  user: x\n  ssh_key: /nonexistent\n  addresses: [{addr: 1.2.3.4}]\n");
            std::fs::write(path(), text.replace("overrides: {}\n", "")).unwrap();
            assert_eq!(load().unwrap().len(), 1, "an invalid hand-added entry must not load");
        });
    }

    fn same_as(h: &Host, key: &str) -> ConnectionInput {
        ConnectionInput {
            user: h.user.clone(),
            ssh_key: key.into(),
            port: h.port,
            addresses: h
                .addresses
                .iter()
                .map(|a| StoredAddress { addr: a.addr.clone(), label: a.label.clone(), enabled: a.enabled })
                .collect(),
            monitor: h.monitor,
            refresh_minutes: h.refresh_minutes,
        }
    }

    #[test]
    fn saving_unchanged_settings_stores_nothing_and_a_change_stores_only_itself() {
        let h = inventory_like();
        let key = h.keys[0].display().to_string();
        assert_eq!(settings_diff(&h, &same_as(&h, &key)), HostSettings::default(), "no change means no override");
        let mut input = same_as(&h, &key);
        input.port = 2222;
        input.refresh_minutes = 5;
        let d = settings_diff(&h, &input);
        assert_eq!((d.port, d.refresh_minutes), (Some(2222), Some(5)));
        assert!(d.user.is_none() && d.ssh_key.is_none() && d.addresses.is_none() && d.monitor.is_none(), "{d:?}");
        let mut input = same_as(&h, &key);
        input.addresses[0].enabled = false;
        input.addresses.push(StoredAddress { addr: " 100.1.1.1 ".into(), label: String::new(), enabled: true });
        let d = settings_diff(&h, &input);
        let list = d.addresses.unwrap();
        assert_eq!(
            (list[0].enabled, list[1].addr.as_str(), list[1].label.as_str()),
            (false, "100.1.1.1", "address"),
            "addresses are trimmed and given a default label"
        );
    }

    fn inventory_like() -> Host {
        Host {
            id: "builder".into(),
            name: "builder".into(),
            role: "builder".into(),
            tags: vec![],
            user: "alice".into(),
            local: false,
            source: "inventory".into(),
            removable: false,
            port: 22,
            monitor: true,
            refresh_minutes: 0,
            key_path: String::new(),
            overridden: false,
            login_account: String::new(),
            addresses: vec![Address { addr: "192.168.1.20".into(), label: "primary".into(), enabled: true }],
            keys: vec![PathBuf::from("/old/key")],
        }
    }

    #[test]
    fn settings_for_an_inventory_host_are_an_override_and_never_touch_the_inventory() {
        with_config(|dir| {
            let settings = HostSettings {
                port: Some(2222),
                addresses: Some(vec![addr("192.168.1.20", false), addr("100.64.0.20", true)]),
                ssh_key: Some(key(dir)),
                monitor: Some(false),
                refresh_minutes: Some(15),
                user: Some("admin".into()),
            };
            set_settings("builder", settings).unwrap();
            let mut h = inventory_like();
            apply(&mut h, &load_overrides().unwrap()["builder"]);
            assert_eq!((h.port, h.user.as_str(), h.monitor, h.refresh_minutes, h.overridden), (2222, "admin", false, 15, true));
            assert_eq!(h.addresses.len(), 2);
            assert!(!h.addresses[0].enabled && h.addresses[1].enabled);
            assert_eq!(h.keys.len(), 1);
            assert_ne!(h.keys[0], PathBuf::from("/old/key"));
            clear_settings("builder").unwrap();
            assert!(load_overrides().unwrap().is_empty(), "reset removes the override");
        });
    }

    #[test]
    fn a_partial_override_changes_only_what_it_names() {
        let mut h = inventory_like();
        apply(&mut h, &HostSettings { refresh_minutes: Some(5), ..Default::default() });
        assert_eq!((h.refresh_minutes, h.port, h.user.as_str(), h.addresses.len()), (5, 22, "alice", 1));
    }

    #[test]
    fn invalid_settings_are_refused_and_not_saved() {
        with_config(|dir| {
            let ok_key = key(dir);
            for bad in [
                HostSettings { port: Some(0), ..Default::default() },
                HostSettings { user: Some("-o x".into()), ..Default::default() },
                HostSettings { addresses: Some(vec![addr("a b", true)]), ..Default::default() },
                HostSettings { addresses: Some(vec![addr("10.0.0.1", false)]), ..Default::default() },
                HostSettings { ssh_key: Some("/nonexistent".into()), ..Default::default() },
                HostSettings { ssh_key: Some(format!("{ok_key}.pub")), ..Default::default() },
                HostSettings { refresh_minutes: Some(100_000), ..Default::default() },
            ] {
                assert!(set_settings("builder", bad.clone()).is_err(), "{bad:?}");
            }
            assert!(load_overrides().unwrap().is_empty());
            // an empty settings object is how "reset" is expressed and is always allowed
            assert!(set_settings("builder", HostSettings::default()).is_ok());
        });
    }

    #[test]
    fn removing_a_server_also_forgets_its_settings() {
        with_config(|dir| {
            add(host(dir, "nas1"), &[]).unwrap();
            set_settings("nas1", HostSettings { port: Some(2200), ..Default::default() }).unwrap();
            assert_eq!(load_overrides().unwrap().len(), 1);
            remove("nas1").unwrap();
            assert!(load_overrides().unwrap().is_empty());
        });
    }
}
