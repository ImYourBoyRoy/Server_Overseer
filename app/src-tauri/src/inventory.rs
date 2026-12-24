//! Reads the host list from Server_Manager's `config/inventory.yaml` (the source of truth for hosts)
//! and adds "this device" as a locally probed entry. Read-only: this module never writes the inventory.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The design allows up to 8 addresses per server.
pub const MAX_ADDRESSES: usize = 8;

#[derive(Debug, Deserialize)]
struct RawInventory {
    #[serde(default)]
    servers: Vec<RawServer>,
    #[serde(default)]
    defaults: RawDefaults,
}

#[derive(Debug, Default, Deserialize)]
struct RawDefaults {
    ssh_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawServer {
    id: String,
    host: String,
    #[serde(default)]
    alt_hosts: Vec<String>,
    tailscale_host: Option<String>,
    user: Option<String>,
    ssh_key: Option<String>,
    role: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Address {
    pub addr: String,
    pub label: String,
    /// A disabled address is listed and testable but never used to connect.
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub role: String,
    pub tags: Vec<String>,
    pub user: String,
    pub local: bool,
    /// Where the host came from: `inventory` (Server_Manager, read-only), `app` (added here), or `local`.
    pub source: String,
    /// Only hosts added in this app can be removed from it.
    pub removable: bool,
    pub port: u16,
    /// Run the read-only SSH status checks for this host.
    pub monitor: bool,
    /// Re-check every N minutes; 0 = only when asked.
    pub refresh_minutes: u32,
    /// The private key in use (a path, not its contents).
    pub key_path: String,
    /// Settings stored in this app are layered over what the inventory says.
    pub overridden: bool,
    /// The saved account whose user name the app signs in with, or empty when none is chosen.
    pub login_account: String,
    pub addresses: Vec<Address>,
    /// SSH keys to try, in order. Never sent to the UI.
    #[serde(skip)]
    pub keys: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct Fleet {
    pub inventory_path: Option<String>,
    pub warning: Option<String>,
    pub hosts: Vec<Host>,
}

/// Hostnames and addresses become ssh arguments, so only plain characters are accepted.
pub fn valid_addr(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && !s.starts_with('-')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '_' | '-'))
}

pub fn valid_user(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The user's home folder: `USERPROFILE` first on Windows (where OpenSSH keeps `.ssh`), `HOME` everywhere else.
fn home() -> Option<PathBuf> {
    let (first, second) = if cfg!(windows) { ("USERPROFILE", "HOME") } else { ("HOME", "USERPROFILE") };
    std::env::var_os(first).or_else(|| std::env::var_os(second)).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(path),
    }
}

/// `OVERSEER_INVENTORY`, else `config/inventory.yaml` in an ancestor of the executable or the working
/// directory (Server_Overseer sits inside Server_Manager), else the path baked in at build time.
pub fn expand(path: &str) -> PathBuf {
    expand_home(path)
}

pub fn home_dir() -> Option<PathBuf> {
    home()
}

pub fn find_inventory() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OVERSEER_INVENTORY") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(|e| e.parent()) {
        starts.push(dir.to_path_buf());
    }
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    starts.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    for start in starts {
        for dir in start.ancestors() {
            let candidate = dir.join("config").join("inventory.yaml");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn key_candidates(own: Option<&str>, default: Option<&str>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let lab = home().map(|h| h.join(".ssh").join("server_manager_ed25519"));
    let list = [own.map(expand_home), lab, default.map(expand_home)];
    for key in list.into_iter().flatten() {
        if key.is_file() && !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

/// The machine the app runs on, probed in place. Only Linux has a probe for it (the probe script reads Linux files and
/// systemd), so other systems manage remote servers only.
#[cfg(target_os = "linux")]
fn this_device() -> Host {
    let name = std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this device".to_string());
    Host {
        id: "this-device".into(),
        name,
        role: "this device".into(),
        tags: vec!["local".into()],
        user: String::new(),
        local: true,
        source: "local".into(),
        removable: false,
        port: 22,
        monitor: true,
        refresh_minutes: 0,
        key_path: String::new(),
        overridden: false,
        login_account: String::new(),
        addresses: Vec::new(),
        keys: Vec::new(),
    }
}

fn convert(raw: RawServer, default_key: Option<&str>) -> Result<Host, String> {
    let user = raw.user.unwrap_or_else(|| "root".into());
    if !valid_user(&user) {
        return Err(format!("{}: unusable ssh user", raw.id));
    }
    let mut addresses = Vec::new();
    let mut push = |addr: String, label: &str| {
        if valid_addr(&addr) && addresses.len() < MAX_ADDRESSES && !addresses.iter().any(|a: &Address| a.addr == addr) {
            addresses.push(Address { addr, label: label.into(), enabled: true });
        }
    };
    push(raw.host, "primary");
    for alt in raw.alt_hosts {
        push(alt, "alternate");
    }
    if let Some(ts) = raw.tailscale_host {
        push(ts, "tailscale");
    }
    if addresses.is_empty() {
        return Err(format!("{}: no usable address", raw.id));
    }
    Ok(Host {
        name: raw.id.clone(),
        id: raw.id,
        role: raw.role.unwrap_or_default(),
        tags: raw.tags,
        user,
        local: false,
        source: "inventory".into(),
        removable: false,
        port: 22,
        monitor: true,
        refresh_minutes: 0,
        key_path: String::new(),
        overridden: false,
        login_account: String::new(),
        addresses,
        keys: key_candidates(raw.ssh_key.as_deref(), default_key),
    })
}

pub fn load() -> Fleet {
    build(true)
}

/// The hosts as the inventory and the added servers say, without any stored overrides.
pub fn load_base() -> Fleet {
    build(false)
}

fn build(with_overrides: bool) -> Fleet {
    let mut hosts = Vec::new();
    let mut warning = None;
    let path = find_inventory();
    match &path {
        None => warning = Some("config/inventory.yaml was not found; showing this device only (set OVERSEER_INVENTORY)".to_string()),
        Some(p) => match read(p) {
            Ok((servers, problems)) => {
                hosts = servers;
                if !problems.is_empty() {
                    warning = Some(problems.join("; "));
                }
            }
            Err(e) => warning = Some(format!("could not read the inventory: {e}")),
        },
    }
    let mut notes: Vec<String> = warning.into_iter().collect();
    match crate::registry::load() {
        Ok(stored) => {
            for s in stored {
                if hosts.iter().any(|h| h.id == s.id) {
                    notes.push(format!("{}: also in the Server_Manager inventory; that entry is used", s.id));
                    continue;
                }
                hosts.push(s.into_host());
            }
        }
        Err(e) => notes.push(format!("servers added in this app could not be read: {e}")),
    }
    match if with_overrides { crate::registry::load_overrides() } else { Ok(Default::default()) } {
        Ok(map) => {
            for h in hosts.iter_mut() {
                if let Some(s) = map.get(&h.id) {
                    crate::registry::apply(h, s);
                }
            }
        }
        Err(e) => notes.push(format!("saved connection settings could not be read: {e}")),
    }
    if with_overrides {
        crate::accounts::apply(&mut hosts);
    }
    for h in hosts.iter_mut() {
        h.key_path = h.keys.first().map(|k| k.display().to_string()).unwrap_or_default();
    }
    warning = (!notes.is_empty()).then(|| notes.join("; "));
    #[cfg(target_os = "linux")]
    hosts.push(this_device());
    Fleet { inventory_path: path.map(|p| p.display().to_string()), warning, hosts }
}

fn read(path: &Path) -> Result<(Vec<Host>, Vec<String>), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let raw: RawInventory = serde_norway::from_str(&text).map_err(|e| e.to_string())?;
    let default_key = raw.defaults.ssh_key.clone();
    let mut hosts = Vec::new();
    let mut problems = Vec::new();
    for server in raw.servers {
        match convert(server, default_key.as_deref()) {
            Ok(h) => hosts.push(h),
            Err(e) => problems.push(e),
        }
    }
    Ok((hosts, problems))
}

/// A bare host for tests in other modules.
#[cfg(test)]
pub fn tests_host(id: &str, user: &str) -> Host {
    Host {
        id: id.into(),
        name: id.into(),
        role: String::new(),
        tags: vec![],
        user: user.into(),
        local: false,
        source: "inventory".into(),
        removable: false,
        port: 22,
        monitor: true,
        refresh_minutes: 0,
        key_path: String::new(),
        overridden: false,
        login_account: String::new(),
        addresses: vec![],
        keys: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_option_injection_in_addresses_and_users() {
        assert!(valid_addr("192.168.1.30"));
        assert!(valid_addr("fe80::1"));
        assert!(valid_addr("host-1.example.ts.net"));
        assert!(!valid_addr("-oProxyCommand=evil"));
        assert!(!valid_addr("a b"));
        assert!(!valid_addr("a;b"));
        assert!(!valid_addr(""));
        assert!(valid_user("alice"));
        assert!(!valid_user("-x"));
        assert!(!valid_user("a@b"));
    }

    #[test]
    fn converts_a_server_with_up_to_eight_deduplicated_addresses() {
        let raw: RawServer = serde_norway::from_str(
            "id: t\nhost: 10.0.0.1\nalt_hosts: [10.0.0.1, 10.0.0.2, 'bad host']\ntailscale_host: 100.1.1.1\nuser: alice\n",
        )
        .unwrap();
        let h = convert(raw, None).unwrap();
        let got: Vec<_> = h.addresses.iter().map(|a| (a.addr.as_str(), a.label.as_str())).collect();
        assert_eq!(got, vec![("10.0.0.1", "primary"), ("10.0.0.2", "alternate"), ("100.1.1.1", "tailscale")]);
    }

    #[test]
    fn a_server_without_a_usable_address_is_reported_not_dropped_silently() {
        let raw: RawServer = serde_norway::from_str("id: t\nhost: '-bad'\nuser: alice\n").unwrap();
        assert!(convert(raw, None).is_err());
    }

    #[test]
    fn parses_the_real_inventory_shape_ignoring_unknown_fields() {
        let text = "servers:\n  - id: a\n    host: 1.2.3.4\n    user: u\n    idrac_host: 9.9.9.9\n    notes: long text\ndefaults:\n  ssh_key: ~/.ssh/id_ed25519\n  subnet: 1.2.3.0/24\n";
        let raw: RawInventory = serde_norway::from_str(text).unwrap();
        assert_eq!(raw.servers.len(), 1);
        assert_eq!(raw.defaults.ssh_key.as_deref(), Some("~/.ssh/id_ed25519"));
    }
}
