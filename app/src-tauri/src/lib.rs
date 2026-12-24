//! Server Overseer GUI v0: a read-only fleet view. No command here changes any machine.

mod accounts;
mod app_update;
mod bulkstate;
mod connect;
mod daemon;
mod discover;
mod hostkey;
mod installer;
mod inventory;
mod nettest;
mod probe;
mod registry;
mod rules;
mod schedule;
mod signing;
mod ssh;
mod store;
mod unit;
mod web;

use daemon::{CallFailure, Daemons};
use installer::{BundleInfo, InstallOptions, Secret};
use inventory::Fleet;
use overseer_proto::approvals::{self as approvals, Book, Class, Mode, Request};
use overseer_proto::{Operation, Protection, Reply};
use probe::HostStatus;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

/// Run blocking work (SQLite, files) off the thread that serves the window. Tauri runs a plain `fn` command on the main
/// thread, so a command that waits on the database lock or copies a file would freeze the window while it waited.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// Past bulk runs, newest first (a run saved as running is reported as interrupted).
#[tauri::command]
async fn history_load() -> Result<Vec<serde_json::Value>, String> {
    blocking(bulkstate::history_load).await
}

/// Add or replace one bulk run record. The window saves a run as it progresses.
#[tauri::command]
async fn history_save(run: serde_json::Value) -> Result<(), String> {
    blocking(move || bulkstate::history_save(run)).await
}

#[tauri::command]
async fn history_clear() -> Result<(), String> {
    blocking(bulkstate::history_clear).await
}

/// Which servers are left out of bulk actions, and the limits chosen for each kind of run.
#[tauri::command]
async fn bulk_prefs() -> Result<bulkstate::Prefs, String> {
    blocking(bulkstate::prefs_load).await
}

#[tauri::command]
async fn bulk_set_excluded(id: String, excluded: bool) -> Result<bulkstate::Prefs, String> {
    blocking(move || bulkstate::set_excluded(&id, excluded)).await
}

#[tauri::command]
async fn bulk_set_limits(kind: String, limits: bulkstate::Limits) -> Result<bulkstate::Prefs, String> {
    blocking(move || bulkstate::set_limits(&kind, limits)).await
}

/// Copy the app's own settings (not passwords) to a private backup folder and say where it is.
#[tauri::command]
async fn settings_backup() -> Result<String, String> {
    blocking(bulkstate::backup).await
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn approvals_store() -> approvals::Store {
    approvals::Store::new(approvals::default_path())
}

/// What AI agents have asked for, the per-host modes, and the recent past. Requests that ran out of time are marked.
#[tauri::command]
fn approvals_get() -> Result<Book, String> {
    approvals_store().load(now_secs())
}

/// Approve (and run now) or deny a waiting agent request. Only this button, or `overseer approvals`, can approve:
/// the MCP server has no way to. The approved operation is the exact typed one the agent filed.
#[tauri::command]
async fn approval_decide(state: tauri::State<'_, Daemons>, id: String, approve: bool) -> Result<Request, String> {
    let store = approvals_store();
    let req = store.decide(&id, approve, "app", now_secs())?;
    if !approve {
        return Ok(req);
    }
    if !inventory::load().hosts.iter().any(|h| h.id == req.host && !h.local) {
        store.record_result(&req.id, Err("that server is no longer in the list".into()))?;
        return store.get(&req.id, now_secs())?.ok_or_else(|| "the request disappeared".into());
    }
    let outcome = match state.call(&req.host, req.op.clone()).await {
        Ok(reply) => Ok(serde_json::to_value(&reply).ok().and_then(|v| v.get("job_id").and_then(|j| j.as_str().map(str::to_string)))),
        Err(f) => Err(match f {
            CallFailure::Remote { message, .. } | CallFailure::Protocol { message } => message,
            CallFailure::NotInstalled { message }
            | CallFailure::NotInGroup { message }
            | CallFailure::DaemonStopped { message }
            | CallFailure::Unreachable { message } => message,
        }),
    };
    store.record_result(&req.id, outcome)?;
    store.get(&req.id, now_secs())?.ok_or_else(|| "the request disappeared".into())
}

/// Whether a class of agent request waits for a person (`ask`) or runs at once (`auto`) on a host.
#[tauri::command]
fn approval_set_mode(host: String, class: String, mode: String) -> Result<Book, String> {
    let class = match class.as_str() {
        "apply" => Class::Apply,
        "restart" => Class::Restart,
        "service" => Class::Service,
        // Critical and access have no mode: they always wait for a person.
        _ => return Err("unknown class".into()),
    };
    let mode = match mode.as_str() {
        "ask" => Mode::Ask,
        "auto" => Mode::Auto,
        _ => return Err("unknown mode".into()),
    };
    if !inventory::load().hosts.iter().any(|h| h.id == host && !h.local) {
        return Err("unknown server".into());
    }
    let store = approvals_store();
    store.set_mode(&host, class, mode)?;
    store.load(now_secs())
}

#[derive(Serialize)]
struct McpInfo {
    /// The hosts file the MCP server reads (paths and addresses only; no secrets).
    hosts_file: String,
    hosts: usize,
    /// The `overseer` program to run, as an absolute path when the bundle is built.
    command: String,
}

/// Write the hosts file `overseer mcp` reads, from the servers this app already knows: id, first enabled address,
/// SSH user, port and the path of the private key. The key itself is never read.
#[tauri::command]
fn mcp_write_hosts() -> Result<McpInfo, String> {
    let hosts: Vec<serde_json::Value> = inventory::load()
        .hosts
        .into_iter()
        .filter(|h| !h.local)
        .filter_map(|h| {
            let addr = h.addresses.iter().find(|a| a.enabled)?.addr.clone();
            let key = h.keys.first()?.display().to_string();
            Some(serde_json::json!({ "id": h.id, "addr": addr, "port": h.port, "user": h.user, "key": key }))
        })
        .collect();
    let dir = registry::config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    overseer_proto::fsperm::private_dir(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("mcp.json");
    let tmp = dir.join("mcp.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&serde_json::json!({ "hosts": hosts })).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    overseer_proto::fsperm::private_file(&tmp).map_err(|e| e.to_string())?;
    overseer_proto::fsperm::replace_file(&tmp, &path).map_err(|e| e.to_string())?;
    let command = installer::locate_bundle().map(|b| b.join("overseer").display().to_string()).unwrap_or_else(|_| "overseer".into());
    Ok(McpInfo { hosts_file: path.display().to_string(), hosts: hosts.len(), command })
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
    let status = probe::probe_host(&host).await;
    // Recording what was seen is a database write; a failure to record never fails the probe.
    let status = blocking(move || {
        store::observe::probe(&host.id, &status);
        Ok(status)
    })
    .await?;
    Ok(status)
}

/// Send one typed operation to a host's Overseer daemon. `op` is validated as an `Operation` on arrival, and
/// `id` must be an inventory host, so the UI cannot send a command string or reach an unlisted address.
#[tauri::command]
async fn daemon_call(state: tauri::State<'_, Daemons>, id: String, op: Operation) -> Result<Reply, CallFailure> {
    let reply = state.call(&id, op).await?;
    // Recorded off the async workers and awaited, so the window reads it back after the call returns; a failure to record
    // never fails the call.
    let seen = reply.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || store::observe::reply(&id, &seen)).await;
    Ok(reply)
}

// ---- the app's database: what this computer has seen of each server, and control over what it keeps ----------

/// Where the database is, how large, and how much of each kind it holds.
#[tauri::command]
async fn store_info() -> Result<store::Info, String> {
    blocking(|| store::with(|db| db.info())).await
}

/// Empty one kind of stored history: `runs`, `nettests`, `samples` or `versions`.
#[tauri::command]
async fn store_clear(category: String) -> Result<store::Info, String> {
    blocking(move || {
        store::with(|db| {
            db.clear(&category)?;
            db.info()
        })
    })
    .await
}

/// Forget one server's trend and configuration versions (nothing on the server changes).
#[tauri::command]
async fn store_forget_host(id: String) -> Result<store::Info, String> {
    blocking(move || {
        store::with(|db| {
            db.forget_host(&id)?;
            db.info()
        })
    })
    .await
}

/// One server's configuration versions as this app saw them, newest first, each with the one before it.
#[tauri::command]
async fn config_versions(id: String, kind: Option<String>, limit: Option<u32>) -> Result<Vec<store::Version>, String> {
    if let Some(k) = &kind
        && !store::KINDS.contains(&k.as_str())
    {
        return Err(format!("unknown kind of configuration {k:?}"));
    }
    blocking(move || store::with(|db| db.versions(&id, kind.as_deref(), limit.unwrap_or(50) as usize))).await
}

/// What changed on any server since `since` (epoch seconds), newest first.
#[tauri::command]
async fn fleet_changes(since: i64, limit: Option<u32>) -> Result<Vec<store::Version>, String> {
    blocking(move || store::with(|db| db.changes_since(since, limit.unwrap_or(100) as usize))).await
}

/// A server's disk, memory and load trend, oldest first.
#[tauri::command]
async fn trend_samples(id: String, limit: Option<u32>) -> Result<Vec<store::Sample>, String> {
    blocking(move || store::with(|db| db.samples(&id, limit.unwrap_or(300) as usize))).await
}

/// Bring in trend samples the window kept in its own storage before the database existed.
#[tauri::command]
async fn trend_import(id: String, samples: Vec<store::Sample>) -> Result<usize, String> {
    blocking(move || store::with(|db| db.import_samples(&id, &samples))).await
}

/// Which of these units the executor will refuse to control (blocked or guarded) or wants a warning for (warn). It is the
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
    let (bundle, note) = installer::locate_verified_bundle().await?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let sink = sink_for(app, id.clone());
    sink(note);
    let result = installer::install_on(&host.user, &route, &bundle, &opts, secret, sink).await;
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

/// The saved sudo password for a server, read from the keyring off the UI thread. It stays in this process.
async fn saved_secret(host: &inventory::Host) -> Result<Arc<Secret>, String> {
    let id = host.id.clone();
    let user = host.user.clone();
    Ok(Arc::new(with_vault(move |v| accounts::sudo_secret(v, &id, &user)).await?))
}

/// Check that the saved sudo password for a server works, without changing anything there.
#[tauri::command]
async fn sudo_check(id: String) -> Result<(), String> {
    let host = remote_host(&id)?;
    let secret = saved_secret(&host).await?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let quiet: installer::Sink = Arc::new(|_| {});
    installer::require_sudo(&host.user, &route, &secret, &quiet).await
}

/// Install or update the daemon with the saved sudo password. The password goes from the keyring to `sudo` in
/// this process and is never returned to the window.
#[tauri::command]
async fn install_daemon_saved(app: AppHandle, state: tauri::State<'_, Daemons>, id: String, opts: InstallOptions) -> Result<(), String> {
    let host = remote_host(&id)?;
    let secret = saved_secret(&host).await?;
    let (bundle, note) = installer::locate_verified_bundle().await?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let sink = sink_for(app, id.clone());
    sink(note);
    let result = installer::install_on(&host.user, &route, &bundle, &opts, secret, sink).await;
    state.forget(&id).await;
    result
}

#[tauri::command]
async fn uninstall_daemon(
    app: AppHandle,
    state: tauri::State<'_, Daemons>,
    id: String,
    purge: bool,
    remove_account: bool,
    sudo_password: String,
) -> Result<(), String> {
    let secret = Arc::new(Secret::new(sudo_password));
    let host = remote_host(&id)?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let result = installer::uninstall_on(&host.user, &route, purge, remove_account, secret, sink_for(app, id.clone())).await;
    state.forget(&id).await;
    result
}

/// Remove the daemon with the saved sudo password, as `uninstall_daemon` does with a typed one.
#[tauri::command]
async fn uninstall_daemon_saved(
    app: AppHandle,
    state: tauri::State<'_, Daemons>,
    id: String,
    purge: bool,
    remove_account: bool,
) -> Result<(), String> {
    let host = remote_host(&id)?;
    let secret = saved_secret(&host).await?;
    let route = installer::pick_route(&host).await.map_err(|e| e.message)?;
    let result = installer::uninstall_on(&host.user, &route, purge, remove_account, secret, sink_for(app, id.clone())).await;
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

/// Network tests. Each runs one at a time and is bounded; see `docs/NET_TESTS.md`.
/// This device to one server: latency, which ports answer (and why not), and the SSH throughput when asked.
#[tauri::command]
async fn nettest_app(id: String, ports: Vec<u16>, speed: bool) -> Result<nettest::AppReport, String> {
    nettest::app_test(&id, &ports, speed).await
}

/// Server to server: a reachability matrix between the chosen servers (connect only).
#[tauri::command]
async fn nettest_matrix(request: nettest::MatrixRequest) -> Result<nettest::MatrixReport, String> {
    nettest::matrix(request).await
}

/// Server to server speed with `iperf3`, where it is already installed. Opens a one-shot listener on the receiver.
#[tauri::command]
async fn nettest_iperf(request: nettest::IperfRequest) -> Result<nettest::IperfReport, String> {
    nettest::iperf(request).await
}

/// The last results of the network tests, oldest first.
#[tauri::command]
async fn nettest_history() -> Result<Vec<nettest::Record>, String> {
    blocking(nettest::history).await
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

/// Preview a draft schedule with this computer's time zone data (system first, bundled copy as the fallback). Used
/// when the connected daemon is older than the preview operation; the answer says `computed_by: local`. Reads nothing
/// from any host, saves nothing, runs nothing.
#[tauri::command]
fn schedule_preview_local(
    schedule: overseer_proto::schedule::Schedule,
    count: u8,
    from: Option<i64>,
) -> Result<overseer_proto::schedule::preview::SchedulePreview, String> {
    schedule::preview_local_here(schedule, count, from)
}

// ---- updates for this app --------------------------------------------------------------------------------
// The window can only ask these; the updater plugin itself has no permission in the window's capability.

#[tauri::command]
fn app_update_state(updates: tauri::State<'_, app_update::AppUpdates>) -> app_update::AppUpdateState {
    updates.state()
}

#[tauri::command]
async fn app_update_check(app: AppHandle, updates: tauri::State<'_, app_update::AppUpdates>) -> Result<app_update::AppUpdateState, String> {
    Ok(updates.check(&app, true).await)
}

#[tauri::command]
async fn app_update_download(
    app: AppHandle,
    updates: tauri::State<'_, app_update::AppUpdates>,
) -> Result<app_update::AppUpdateState, String> {
    updates.download(&app).await
}

#[tauri::command]
async fn app_update_install(app: AppHandle, updates: tauri::State<'_, app_update::AppUpdates>) -> Result<(), String> {
    updates.install_and_restart(&app).await
}

#[tauri::command]
fn app_update_skip(app: AppHandle, updates: tauri::State<'_, app_update::AppUpdates>, version: String) -> app_update::AppUpdateState {
    updates.skip(&app, &version)
}

#[tauri::command]
fn app_update_auto(app: AppHandle, updates: tauri::State<'_, app_update::AppUpdates>, on: bool) -> app_update::AppUpdateState {
    updates.set_auto_check(&app, on)
}

#[tauri::command]
fn app_update_dismiss(app: AppHandle, updates: tauri::State<'_, app_update::AppUpdates>) -> app_update::AppUpdateState {
    updates.dismiss_just_updated(&app)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    // The updater plugin needs a public key in the configuration. Builds made without one (every local and CI build)
    // simply have no updater; the release workflow adds it through `tauri.updater.conf.json`.
    let updater_configured = context.config().plugins.0.contains_key("updater");
    let mut builder = tauri::Builder::default();
    if updater_configured {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    builder
        .setup(move |app| {
            if let Ok(dir) = app.path().resource_dir() {
                installer::set_resource_dir(dir);
            }
            let updates = app_update::AppUpdates::load(updater_configured);
            updates.spawn(app.handle().clone());
            app.manage(updates);
            Ok(())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(Daemons::default())
        .invoke_handler(tauri::generate_handler![
            store_info,
            store_clear,
            store_forget_host,
            config_versions,
            fleet_changes,
            trend_samples,
            trend_import,
            list_hosts,
            approvals_get,
            approval_decide,
            approval_set_mode,
            mcp_write_hosts,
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
            nettest_app,
            nettest_matrix,
            nettest_iperf,
            nettest_history,
            unit_cat,
            schedule_preview_local,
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
            install_daemon_saved,
            uninstall_daemon_saved,
            app_update_state,
            app_update_check,
            app_update_download,
            app_update_install,
            app_update_skip,
            app_update_auto,
            app_update_dismiss
        ])
        .run(context)
        .expect("error while running Server Overseer");
}

#[cfg(test)]
mod protection_tests {
    use super::service_protection;
    use overseer_proto::ProtectionLevel;

    /// The daemonless probe list reads the same table the executor enforces (`overseer_proto::protection`), so what it
    /// shows as protected, careful or free cannot differ from the daemon's answer.
    #[test]
    fn the_probe_list_reads_the_shared_table() {
        let got = service_protection(vec!["ssh.service".into(), "docker.service".into(), "cups.service".into(), "ufw.service".into()]);
        // ssh is guarded (a restart is allowed with a safety timer), never plainly blocked; the probe list offers it nothing either way.
        assert_eq!(got.get("ssh.service").map(|p| p.level), Some(ProtectionLevel::Guarded));
        assert_eq!(got.get("ufw.service").map(|p| p.level), Some(ProtectionLevel::Blocked));
        assert_eq!(got.get("docker.service").map(|p| p.level), Some(ProtectionLevel::Warn));
        assert!(!got.contains_key("cups.service"), "an ordinary unit has no note");
        assert!(got["ssh.service"].text.contains("lock you out"));
    }
}
