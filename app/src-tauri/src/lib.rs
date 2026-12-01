//! Server Overseer GUI v0: a read-only fleet view. No command here changes any machine.

mod accounts;
mod bulkstate;
mod connect;
mod daemon;
mod discover;
mod hostkey;
mod installer;
mod inventory;
mod probe;
mod registry;
mod rules;
mod ssh;
mod unit;
mod web;

use daemon::{CallFailure, Daemons};
use installer::{BundleInfo, InstallOptions, Secret};
use inventory::Fleet;
use overseer_proto::{Operation, Protection, Reply};
use probe::HostStatus;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};

/// Past bulk runs, newest first (a run saved as running is reported as interrupted).
#[tauri::command]
fn history_load() -> Result<Vec<serde_json::Value>, String> {
    bulkstate::history_load()
}

/// Add or replace one bulk run record. The window saves a run as it progresses.
#[tauri::command]
fn history_save(run: serde_json::Value) -> Result<(), String> {
    bulkstate::history_save(run)
}

#[tauri::command]
fn history_clear() -> Result<(), String> {
    bulkstate::history_clear()
}

/// Which servers are left out of bulk actions, and the limits chosen for each kind of run.
#[tauri::command]
fn bulk_prefs() -> Result<bulkstate::Prefs, String> {
    bulkstate::prefs_load()
}

#[tauri::command]
fn bulk_set_excluded(id: String, excluded: bool) -> Result<bulkstate::Prefs, String> {
    bulkstate::set_excluded(&id, excluded)
}

#[tauri::command]
fn bulk_set_limits(kind: String, limits: bulkstate::Limits) -> Result<bulkstate::Prefs, String> {
    bulkstate::set_limits(&kind, limits)
}

/// Copy the app's own settings (not passwords) to a private backup folder and say where it is.
#[tauri::command]
fn settings_backup() -> Result<String, String> {
    bulkstate::backup()
}

/// The host list from Server_Manager's inventory, plus this device.
#[tauri::command]
fn list_hosts() -> Fleet {
    inventory::load()
}

/// Probe one host from the current inventory. The id must match an inventory entry, so the UI can never
/// make the backend contact an address that is not listed there.
#[tauri::command]
async fn probe_host(id: String) -> Result<HostStatus, String> {
    let fleet = inventory::load();
    let host = fleet.hosts.into_iter().find(|h| h.id == id).ok_or_else(|| format!("unknown host {id:?}"))?;
    Ok(probe::probe_host(&host).await)
}

/// Send one typed operation to a host's Overseer daemon. `op` is validated as an `Operation` on arrival, and
/// `id` must be an inventory host, so the UI cannot send a command string or reach an unlisted address.
#[tauri::command]
async fn daemon_call(state: tauri::State<'_, Daemons>, id: String, op: Operation) -> Result<Reply, CallFailure> {
    state.call(&id, op).await
}

/// Which of these units the executor will refuse to control (blocked) or wants a warning for (warn). It is the
/// same table the executor enforces, so the window never offers a button the daemon would refuse.
#[tauri::command]
fn service_protection(units: Vec<String>) -> HashMap<String, Protection> {
    units.into_iter().take(5000).filter_map(|u| overseer_proto::protection(&u).map(|p| (u, p))).collect()
}

/// Private keys in ~/.ssh that have a matching .pub file, for the "add a server" form.
#[tauri::command]
fn list_ssh_keys() -> Vec<connect::SshKey> {
    connect::ssh_keys()
}

/// Add a server in this app. It is stored in the app's own file; Server_Manager's inventory is never written.
#[tauri::command]
fn registry_add(host: registry::StoredHost) -> Result<(), String> {
    let taken: Vec<String> = inventory::load().hosts.into_iter().map(|h| h.id).collect();
    registry::add(host, &taken)
}

/// Forget a server that was added in this app. It does not uninstall anything on the server.
#[tauri::command]
async fn registry_remove(state: tauri::State<'_, Daemons>, id: String) -> Result<bool, String> {
    let removed = registry::remove(&id)?;
    state.forget(&id).await;
    Ok(removed)
}

#[tauri::command]
async fn scan_host_keys(addr: String, port: u16) -> Result<hostkey::Scan, String> {
    hostkey::scan(&addr, port).await
}

/// Trust the key with this fingerprint (re-checked against what the server offers right now).
#[tauri::command]
async fn pin_host_key(addr: String, port: u16, fingerprint: String) -> Result<(), String> {
    hostkey::pin(&addr, port, &fingerprint).await
}

/// Save a host's connection settings. Only what differs from the inventory (or the stored server) is kept, and
/// Server_Manager's inventory file is never written.
#[tauri::command]
async fn connection_save(state: tauri::State<'_, Daemons>, id: String, input: registry::ConnectionInput) -> Result<(), String> {
    let base = inventory::load_base().hosts.into_iter().find(|h| h.id == id && !h.local).ok_or_else(|| format!("unknown host {id:?}"))?;
    registry::set_settings(&id, registry::settings_diff(&base, &input))?;
    state.forget(&id).await;
    Ok(())
}

/// Drop every saved override for a host: it follows the inventory (or its stored values) again.
#[tauri::command]
async fn connection_reset(state: tauri::State<'_, Daemons>, id: String) -> Result<(), String> {
    registry::clear_settings(&id)?;
    state.forget(&id).await;
    Ok(())
}

/// Test every address of a host: reachability, host-key state and the SSH login. Read-only.
#[tauri::command]
async fn connection_test(id: String) -> Result<connect::ConnectionReport, String> {
    let host = inventory::load().hosts.into_iter().find(|h| h.id == id && !h.local).ok_or_else(|| format!("unknown host {id:?}"))?;
    Ok(connect::test(&host).await)
}

/// The exact script run on a host for status checks, so the person can read it.
#[tauri::command]
fn probe_script() -> &'static str {
    probe::SCRIPT
}

#[tauri::command]
fn bundle_info() -> Result<BundleInfo, String> {
    installer::bundle_info()
}

#[derive(Serialize, Clone)]
struct Progress {
    host: String,
    line: String,
}

fn sink_for(app: AppHandle, host: String) -> installer::Sink {
    Arc::new(move |line| {
        let _ = app.emit("install-progress", Progress { host: host.clone(), line });
    })
}

fn remote_host(id: &str) -> Result<inventory::Host, String> {
    let host = inventory::load().hosts.into_iter().find(|h| h.id == id).ok_or_else(|| format!("unknown host {id:?}"))?;
    if host.local {
        return Err("This is the device the app runs on. Install it here from a terminal with the bundle's install.sh; the app only installs over SSH.".into());
    }
    Ok(host)
}

/// Push the daemon to a server over SSH. The sudo password is used once, in memory, and never stored.
#[tauri::command]
async fn install_daemon(
    app: AppHandle,
    state: tauri::State<'_, Daemons>,
    id: String,
    opts: InstallOptions,
    sudo_password: String,
) -> Result<(), String> {
    let secret = Arc::new(Secret::new(sudo_password));
    let host = remote_host(&id)?;
    let bundle = installer::locate_bundle()?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let result = installer::install_on(&host.user, &route, &bundle, opts, secret, sink_for(app, id.clone())).await;
    state.forget(&id).await;
    result
}

/// Run keyring work off the UI thread: the Secret Service may have to wait for the person to unlock it.
async fn with_vault<T: Send + 'static>(f: impl FnOnce(&accounts::Vault) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let vault = accounts::Vault::system()?;
        f(&vault)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Saved accounts and which server uses which. No password is ever included, and the keyring is not read.
#[tauri::command]
fn accounts_book() -> Result<accounts::Book, String> {
    accounts::book(accounts::Vault::system().map(|_| ()))
}

/// Create or change an account. A password in `input` goes straight to the system keyring.
#[tauri::command]
async fn account_save(state: tauri::State<'_, Daemons>, input: accounts::AccountInput) -> Result<String, String> {
    let id = with_vault(move |v| accounts::save_account(v, input)).await?;
    // A changed user name changes the SSH user of every server that uses the account.
    state.forget_all().await;
    Ok(id)
}

#[tauri::command]
async fn account_delete(state: tauri::State<'_, Daemons>, id: String) -> Result<(), String> {
    with_vault(move |v| accounts::delete_account(v, &id)).await?;
    state.forget_all().await;
    Ok(())
}

/// Choose the accounts one server uses for SSH sign-in (its user name) and for sudo (its password).
#[tauri::command]
async fn account_assign(state: tauri::State<'_, Daemons>, host: String, ssh: Option<String>, sudo: Option<String>) -> Result<(), String> {
    if !inventory::load().hosts.iter().any(|h| h.id == host && !h.local) {
        return Err(format!("unknown host {host:?}"));
    }
    accounts::assign(&host, ssh, sudo)?;
    state.forget(&host).await;
    Ok(())
}

/// Check that the saved sudo password for a server works, without changing anything there.
#[tauri::command]
async fn sudo_check(id: String) -> Result<(), String> {
    let host = remote_host(&id)?;
    let secret = std::sync::Arc::new(
        with_vault({
            let id = id.clone();
            let user = host.user.clone();
            move |v| accounts::sudo_secret(v, &id, &user)
        })
        .await?,
    );
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let quiet: installer::Sink = Arc::new(|_| {});
    installer::require_sudo(&host.user, &route, &secret, &quiet).await
}

/// Install or update the daemon with the saved sudo password. The password goes from the keyring to `sudo` in
/// this process and is never returned to the window.
#[tauri::command]
async fn install_daemon_saved(app: AppHandle, state: tauri::State<'_, Daemons>, id: String, opts: InstallOptions) -> Result<(), String> {
    let host = remote_host(&id)?;
    let secret = Arc::new(
        with_vault({
            let id = id.clone();
            let user = host.user.clone();
            move |v| accounts::sudo_secret(v, &id, &user)
        })
        .await?,
    );
    let bundle = installer::locate_bundle()?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let result = installer::install_on(&host.user, &route, &bundle, opts, secret, sink_for(app, id.clone())).await;
    state.forget(&id).await;
    result
}

#[tauri::command]
async fn uninstall_daemon(
    app: AppHandle,
    state: tauri::State<'_, Daemons>,
    id: String,
    purge: bool,
    sudo_password: String,
) -> Result<(), String> {
    let secret = Arc::new(Secret::new(sudo_password));
    let host = remote_host(&id)?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let result = installer::uninstall_on(&host.user, &route, purge, secret, sink_for(app, id.clone())).await;
    state.forget(&id).await;
    result
}

/// Look for servers: Tailscale peers, and open SSH ports on this machine's own private subnets. Read-only; it
/// connects to port 22 and reads the banner, nothing else, and never touches a public address.
#[tauri::command]
async fn discover_servers(known_extra: Vec<String>) -> discover::Discovery {
    let mut known: std::collections::HashSet<String> =
        inventory::load().hosts.into_iter().flat_map(|h| h.addresses.into_iter().map(|a| a.addr)).collect();
    // Addresses the servers reported for themselves, so a server is not offered again under another address.
    known.extend(known_extra.into_iter().take(500));
    let names: std::collections::HashSet<String> = inventory::load().hosts.into_iter().map(|h| h.id).collect();
    discover::discover(known, names).await
}

/// The account the app runs as: a sensible default for the SSH user.
#[tauri::command]
fn local_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("LOGNAME")).unwrap_or_default()
}

/// Try the person's own SSH keys on a host and report the first that signs in. Nothing is saved.
#[tauri::command]
async fn connection_find_key(id: String) -> Result<Option<connect::SshKey>, String> {
    let host = inventory::load().hosts.into_iter().find(|h| h.id == id && !h.local).ok_or_else(|| format!("unknown host {id:?}"))?;
    connect::find_working_key(&host).await
}

/// Find out which listening ports are web pages. Only addresses that belong to this host are probed.
#[tauri::command]
async fn web_probe(id: String, targets: Vec<web::WebTarget>) -> Result<Vec<web::WebResult>, String> {
    let host = inventory::load().hosts.into_iter().find(|h| h.id == id && !h.local).ok_or_else(|| format!("unknown host {id:?}"))?;
    if let Some(bad) = targets.iter().find(|t| !host.addresses.iter().any(|a| a.addr == t.addr)) {
        return Err(format!("{} is not an address of {id}", bad.addr));
    }
    Ok(web::probe_all(targets).await)
}

/// Every host's saved busy rules (hosts with none use the defaults the window shows).
#[tauri::command]
fn rules_all() -> Result<std::collections::BTreeMap<String, rules::Rules>, String> {
    rules::all()
}

/// Save one host's busy rules. They only change what the window warns about or blocks.
#[tauri::command]
fn rules_save(id: String, rules: rules::Rules) -> Result<(), String> {
    if !inventory::load().hosts.iter().any(|h| h.id == id) {
        return Err(format!("unknown host {id:?}"));
    }
    rules::save(&id, rules)
}

/// Forget one host's rules so it uses the defaults again.
#[tauri::command]
fn rules_reset(id: String) -> Result<(), String> {
    rules::reset(&id)
}

/// What a service or timer is, read over plain SSH (`systemctl cat`). Needs no daemon, changes nothing.
#[tauri::command]
async fn unit_cat(id: String, unit: String) -> Result<String, String> {
    let host = inventory::load().hosts.into_iter().find(|h| h.id == id).ok_or_else(|| format!("unknown host {id:?}"))?;
    unit::cat(&host, &unit).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(Daemons::default())
        .invoke_handler(tauri::generate_handler![
            list_hosts,
            history_load,
            history_save,
            history_clear,
            bulk_prefs,
            bulk_set_excluded,
            bulk_set_limits,
            settings_backup,
            probe_host,
            daemon_call,
            service_protection,
            list_ssh_keys,
            registry_add,
            registry_remove,
            scan_host_keys,
            pin_host_key,
            connection_save,
            connection_reset,
            connection_test,
            probe_script,
            discover_servers,
            local_user,
            connection_find_key,
            web_probe,
            unit_cat,
            rules_all,
            rules_save,
            rules_reset,
            bundle_info,
            install_daemon,
            uninstall_daemon,
            accounts_book,
            account_save,
            account_delete,
            account_assign,
            sudo_check,
            install_daemon_saved
        ])
        .run(tauri::generate_context!())
        .expect("error while running Server Overseer");
}
