//! Pushing the Overseer daemon to a server (and removing it) over SSH.
//!
//! The sudo password is the most sensitive thing this app ever touches, so the rules are strict:
//! * it goes to the host on stdin, to `sudo -S` only, one line, never on a command line;
//! * it is never sent together with the files being copied (those are staged first, without sudo);
//! * it is held in a zeroising buffer, never stored, never logged, and scrubbed from any output;
//! * every remote command is a constant, plus a user name that has passed `valid_user`.

use crate::inventory::{Host, valid_user};
use crate::ssh::{self, Failure, SshError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;
use zeroize::Zeroizing;

/// A sudo password. Zeroised on drop; `Debug` never shows it.
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(s: String) -> Self {
        Self(Zeroizing::new(s))
    }
    fn stdin_line(&self) -> Zeroizing<Vec<u8>> {
        let mut v = Vec::with_capacity(self.0.len() + 1);
        v.extend_from_slice(self.0.as_bytes());
        v.push(b'\n');
        Zeroizing::new(v)
    }
    /// Replace the password with asterisks wherever it appears in text we are about to show.
    pub fn redact(&self, text: &str) -> String {
        if self.0.is_empty() { text.to_string() } else { text.replace(self.0.as_str(), "********") }
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Which account the daemon runs as. There is no default: the person chooses, and a request without a choice does not
/// parse. Overseer never creates an account unless this says `create`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AccountChoice {
    /// Run as an account that already exists (the one the app signs in with, or another). Nothing about it changes.
    Existing { user: String },
    /// Create a dedicated system account and group with this name (the installer's default name is `overseer`).
    Create { name: String },
    /// An update of an install that already has an account: the host's own install record decides, nothing is chosen
    /// here. On a host with no record the installer stops and asks for a choice instead of picking one.
    Keep,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstallOptions {
    pub account: AccountChoice,
    /// Install the fleet policy if the host has none.
    pub install_policy: bool,
    /// Further people (besides the account the app signs in with, which is always allowed) who may call the daemon.
    #[serde(default)]
    pub allow_users: Vec<String>,
    /// Groups whose members may call the daemon. No group is created or changed for this.
    #[serde(default)]
    pub allow_groups: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BundleInfo {
    pub version: String,
    pub path: String,
    /// `valid`, `unsigned`, `signed, but no trusted key is pinned`, or `refused: why`.
    pub signature: String,
}

pub type Sink = Arc<dyn Fn(String) + Send + Sync>;

const STAGE_DIR: &str = "$HOME/.overseer-install";
const SUDO_CHECK: &str = "sudo -S -p '' -v";
const LIMIT_SHORT: Duration = Duration::from_secs(60);
const LIMIT_INSTALL: Duration = Duration::from_secs(900);

/// Where the installed app keeps its bundled resources (set once at start-up). A release build ships the daemon bundle
/// there, under `dist/`, so an app installed on Windows or macOS can still install the Linux daemon on a server.
static RESOURCE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_resource_dir(dir: PathBuf) {
    let _ = RESOURCE_DIR.set(dir);
}

/// The x86_64 bundle built by `deploy/build-bundle.sh`, or the one shipped inside the app. `OVERSEER_BUNDLE_DIR`
/// overrides the search.
pub fn locate_bundle() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("OVERSEER_BUNDLE_DIR") {
        let p = PathBuf::from(d);
        return if is_bundle(&p) { Ok(p) } else { Err(format!("{} is not an Overseer bundle", p.display())) };
    }
    let mut starts: Vec<PathBuf> = Vec::new();
    starts.extend(RESOURCE_DIR.get().cloned());
    if let Ok(exe) = std::env::current_exe() {
        starts.extend(exe.parent().map(Path::to_path_buf));
    }
    starts.extend(std::env::current_dir().ok());
    starts.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let mut found: Vec<PathBuf> = Vec::new();
    for start in starts {
        for dir in start.ancestors() {
            if let Ok(rd) = std::fs::read_dir(dir.join("dist")) {
                found.extend(rd.flatten().map(|e| e.path()).filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("overseer-") && n.ends_with("-x86_64-unknown-linux-musl"))
                        && is_bundle(p)
                }));
            }
        }
    }
    found.sort();
    found.pop().ok_or_else(|| "The install bundle was not found. A release build of the app carries it; a source checkout needs deploy/build-bundle.sh run first.".to_string())
}

fn is_bundle(p: &Path) -> bool {
    [
        "install.sh",
        "uninstall.sh",
        "SHA256SUMS",
        "overseer-exec",
        "overseerd",
        "overseer",
        "overseerd.service.in",
        "overseer-exec.service.in",
        "policy/fleet.policy",
    ]
    .iter()
    .all(|f| p.join(f).is_file())
}

/// The bundle to install, after its checksums and (when a release key is pinned) its signature have been checked.
/// The second value is a sentence for the install log.
pub async fn locate_verified_bundle() -> Result<(PathBuf, String), String> {
    let bundle = locate_bundle()?;
    let dir = bundle.clone();
    let sig = tokio::task::spawn_blocking(move || crate::signing::verify_bundle(&dir, &crate::signing::signers_path()))
        .await
        .map_err(|e| e.to_string())??;
    let note = match sig {
        crate::signing::Signature::Valid => "The bundle's checksums match and it is signed by your pinned release key.",
        crate::signing::Signature::Unverifiable => {
            "The bundle's checksums match. It is signed, but no release key is pinned here, so the signature was not checked."
        }
        crate::signing::Signature::Unsigned => "The bundle's checksums match. It is not signed.",
    };
    Ok((bundle, note.to_string()))
}

pub fn bundle_info() -> Result<BundleInfo, String> {
    let p = locate_bundle()?;
    let version = p
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("overseer-"))
        .and_then(|n| n.split('-').next())
        .unwrap_or("?")
        .to_string();
    let signature = match crate::signing::verify_bundle(&p, &crate::signing::signers_path()) {
        Ok(s) => s.label().to_string(),
        Err(e) => format!("refused: {e}"),
    };
    Ok(BundleInfo { version, path: p.display().to_string(), signature })
}

/// An account or group name the installer will accept: the app checks it first so a bad name never reaches a shell.
fn valid_account_name(s: &str) -> bool {
    valid_user(s) && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

/// The sudo command that installs the staged bundle. The variable parts are names that have passed `valid_account_name`.
/// `sign_in_user` (the account the app connects as) is always allowed to call the daemon, or the app could not use it.
pub fn remote_install_command(sign_in_user: &str, opts: &InstallOptions) -> Result<String, String> {
    if !valid_user(sign_in_user) {
        return Err("unusable user name".into());
    }
    let mut cmd = format!("sudo -S -p '' bash \"{STAGE_DIR}/install.sh\"");
    match &opts.account {
        AccountChoice::Keep => {}
        AccountChoice::Existing { user } => {
            if !valid_account_name(user) {
                return Err("unusable account name".into());
            }
            cmd.push_str(&format!(" --run-as {user}"));
        }
        AccountChoice::Create { name } => {
            if !valid_account_name(name) {
                return Err("unusable account name".into());
            }
            cmd.push_str(&format!(" --create-account {name}"));
        }
    }
    let mut users = vec![sign_in_user.to_string()];
    for u in &opts.allow_users {
        if !valid_account_name(u) {
            return Err(format!("unusable user name {u:?}"));
        }
        if !users.contains(u) {
            users.push(u.clone());
        }
    }
    for u in &users {
        cmd.push_str(&format!(" --allow-user {u}"));
    }
    for g in &opts.allow_groups {
        if !valid_account_name(g) {
            return Err(format!("unusable group name {g:?}"));
        }
        cmd.push_str(&format!(" --allow-group {g}"));
    }
    if opts.install_policy {
        cmd.push_str(" --install-policy");
    }
    Ok(cmd)
}

/// `remove_account` also removes the service account and group, but only if Overseer created them and nothing else uses
/// them; the host's uninstaller decides that and the app only asks. It implies `--purge` and answers the host's own
/// confirmation (`--yes`), because the person confirmed in the app first.
pub fn remote_uninstall_command(purge: bool, remove_account: bool) -> String {
    let mut cmd = String::from("sudo -S -p '' bash /usr/local/lib/overseer/uninstall.sh");
    if purge && !remove_account {
        cmd.push_str(" --purge");
    }
    if remove_account {
        cmd.push_str(" --remove-account --yes");
    }
    cmd
}

#[derive(Clone)]
pub struct Route {
    pub addr: String,
    pub port: u16,
    pub key: PathBuf,
}

/// One remote command. `stdin` is written, then closed. Output lines go to `sink` as they arrive.
async fn remote(
    host_user: &str,
    route: &Route,
    command: &str,
    stdin: Option<&[u8]>,
    secret: Option<Arc<Secret>>,
    sink: &Sink,
    limit: Duration,
) -> Result<i32, String> {
    let mut cmd = ssh::ssh_command(host_user, &route.addr, route.port, &route.key);
    cmd.arg(command).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("could not start ssh: {e}"))?;
    let readers: Vec<_> = [
        child.stdout.take().map(|s| tokio::spawn(pump(s, sink.clone(), secret.clone()))),
        child.stderr.take().map(|s| tokio::spawn(pump(s, sink.clone(), secret.clone()))),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(mut si) = child.stdin.take() {
        if let Some(bytes) = stdin {
            si.write_all(bytes).await.map_err(|e| format!("could not send to the host: {e}"))?;
        }
        let _ = si.shutdown().await;
    }
    let status =
        timeout(limit, child.wait()).await.map_err(|_| "the host did not finish in time".to_string())?.map_err(|e| e.to_string())?;
    for r in readers {
        let _ = r.await;
    }
    Ok(status.code().unwrap_or(-1))
}

async fn pump<R: tokio::io::AsyncRead + Unpin>(stream: R, sink: Sink, secret: Option<Arc<Secret>>) {
    let mut reader = BufReader::new(stream);
    loop {
        let mut buf = Vec::new();
        match (&mut reader).take(65_536).read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf).trim_end_matches(['\n', '\r']).to_string();
                sink(match &secret {
                    Some(s) => s.redact(&line),
                    None => line,
                });
            }
        }
    }
}

/// Pick an address and key that work, using the same strict ssh options as everything else.
pub async fn pick_route(host: &Host) -> Result<Route, SshError> {
    if host.keys.is_empty() {
        return Err(SshError::new(Failure::AuthFailed, "no SSH key was found for this host"));
    }
    let tests = crate::probe::test_addresses(host).await;
    let mut last = SshError::new(Failure::Unreachable, "no address answered on the SSH port");
    for t in tests.iter().filter(|t| t.reachable && t.enabled) {
        for key in &host.keys {
            match ssh::run_remote(&host.user, &t.addr, host.port, key, "exit 0", Duration::from_secs(20)).await {
                Ok(_) => return Ok(Route { addr: t.addr.clone(), port: host.port, key: key.clone() }),
                Err(e) => {
                    let next = e.kind == Failure::AuthFailed;
                    last = e;
                    if !next {
                        break;
                    }
                }
            }
        }
    }
    Err(last)
}

/// Stream the bundle to the host's staging directory. No sudo and no password are involved here.
async fn stage(user: &str, route: &Route, bundle: &Path, sink: &Sink) -> Result<(), String> {
    let prep = remote(
        user,
        route,
        &format!("rm -rf \"{STAGE_DIR}\" && mkdir -p \"{STAGE_DIR}\" && chmod 700 \"{STAGE_DIR}\""),
        None,
        None,
        sink,
        LIMIT_SHORT,
    )
    .await?;
    if prep != 0 {
        return Err("could not prepare a staging folder in the home directory on the host".into());
    }
    let mut tar = Command::new("tar")
        .env("COPYFILE_DISABLE", "1") // macOS tar: no AppleDouble `._` files in the copy
        .arg("-C")
        .arg(bundle)
        .args(["-cf", "-", "."])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not run tar: {e}"))?;
    let mut cmd = ssh::ssh_command(user, &route.addr, route.port, &route.key);
    cmd.arg(format!("tar -xf - -C \"{STAGE_DIR}\"")).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let mut ssh_child = cmd.spawn().map_err(|e| format!("could not start ssh: {e}"))?;
    let mut tar_out = tar.stdout.take().ok_or("no tar output")?;
    let mut ssh_in = ssh_child.stdin.take().ok_or("no ssh input")?;
    let copy = timeout(LIMIT_INSTALL, tokio::io::copy(&mut tar_out, &mut ssh_in))
        .await
        .map_err(|_| "copying to the host timed out".to_string())?;
    copy.map_err(|e| format!("copying to the host failed: {e}"))?;
    drop(ssh_in);
    let status = timeout(LIMIT_SHORT, ssh_child.wait())
        .await
        .map_err(|_| "the host did not finish unpacking".to_string())?
        .map_err(|e| e.to_string())?;
    let _ = tar.wait().await;
    if !status.success() {
        return Err("the host could not unpack the bundle".into());
    }
    Ok(())
}

pub async fn require_sudo(user: &str, route: &Route, secret: &Arc<Secret>, sink: &Sink) -> Result<(), String> {
    sink("Checking the sudo password. It is sent only to sudo, over SSH, and is never stored.".into());
    let line = secret.stdin_line();
    let code = remote(user, route, SUDO_CHECK, Some(&line), Some(secret.clone()), sink, LIMIT_SHORT).await?;
    if code != 0 {
        return Err("sudo did not accept that password, or this account is not allowed to use sudo. Nothing was changed.".into());
    }
    Ok(())
}

/// The whole install on an already-chosen route. Returns once the host's installer has finished.
pub async fn install_on(
    host_user: &str,
    route: &Route,
    bundle: &Path,
    opts: &InstallOptions,
    secret: Arc<Secret>,
    sink: Sink,
) -> Result<(), String> {
    let install_cmd = remote_install_command(host_user, opts)?;
    if secret.is_empty() {
        return Err("Enter the sudo password for the account the app signs in with.".into());
    }
    sink(format!("Connected to {}.", route.addr));

    let pre = ssh::run_remote(
        host_user,
        &route.addr,
        route.port,
        &route.key,
        "echo arch=$(uname -m); if command -v systemctl >/dev/null 2>&1; then echo systemd=1; else echo systemd=0; fi",
        LIMIT_SHORT,
    )
    .await
    .map_err(|e| e.message)?;
    let arch = pre.lines().find_map(|l| l.strip_prefix("arch=")).unwrap_or("").trim().to_string();
    if arch != "x86_64" {
        return Err(format!("This host is {arch:?}; the bundle is x86_64 only. Nothing was changed."));
    }
    if !pre.lines().any(|l| l.trim() == "systemd=1") {
        return Err("This host does not use systemd. Nothing was changed.".into());
    }
    sink(format!("Host checks passed ({arch}, systemd)."));

    require_sudo(host_user, route, &secret, &sink).await?;

    sink("Copying the install bundle to the host (no sudo yet)…".into());
    stage(host_user, route, bundle, &sink).await?;
    let verify = remote(
        host_user,
        route,
        &format!("cd \"{STAGE_DIR}\" && sha256sum --check --quiet SHA256SUMS && echo 'bundle checksums verified on the host'"),
        None,
        None,
        &sink,
        LIMIT_SHORT,
    )
    .await?;
    if verify != 0 {
        let _ = remote(host_user, route, &format!("rm -rf \"{STAGE_DIR}\""), None, None, &sink, LIMIT_SHORT).await;
        return Err("The copied bundle failed its checksum on the host. Nothing was installed.".into());
    }

    sink("Running the installer with sudo…".into());
    let line = secret.stdin_line();
    let code = remote(host_user, route, &install_cmd, Some(&line), Some(secret.clone()), &sink, LIMIT_INSTALL).await?;
    let _ = remote(host_user, route, &format!("rm -rf \"{STAGE_DIR}\""), None, None, &sink, LIMIT_SHORT).await;
    if code != 0 {
        return Err(format!("The installer on the host exited {code}. See the log above; it can be run again safely."));
    }
    sink("Installed.".into());
    Ok(())
}

pub async fn uninstall_on(
    host_user: &str,
    route: &Route,
    purge: bool,
    remove_account: bool,
    secret: Arc<Secret>,
    sink: Sink,
) -> Result<(), String> {
    if secret.is_empty() {
        return Err("Enter the sudo password for the account the app signs in with.".into());
    }
    require_sudo(host_user, route, &secret, &sink).await?;
    sink("Removing the daemon…".into());
    let line = secret.stdin_line();
    let code =
        remote(host_user, route, &remote_uninstall_command(purge, remove_account), Some(&line), Some(secret.clone()), &sink, LIMIT_INSTALL)
            .await?;
    // Exit 3: everything else was removed, but the account was kept because something else uses it or Overseer did not create it.
    if code == 3 {
        sink("Removed, except the service account, which was kept (the reason is in the log above).".into());
        return Ok(());
    }
    if code != 0 {
        return Err(format!("The uninstaller exited {code}. See the log above."));
    }
    sink("Removed.".into());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const PASSWORD: &str = "correct-horse-battery";

    /// A recording stand-in for `ssh`: stores each call's arguments and standard input, and answers like a host.
    const FAKE_SSH: &str = r##"#!/bin/sh
DIR="$(dirname "$0")"
N=$(ls "$DIR"/calls 2>/dev/null | grep -c argv); N=$((N+1)); mkdir -p "$DIR/calls"
printf '%s\n' "$@" > "$DIR/calls/$N.argv"
CMD="$*"
cat > "$DIR/calls/$N.stdin"
case "$CMD" in
  *"sudo -S -p '' -v"*)
    if [ "$(cat "$DIR/calls/$N.stdin")" = "$(cat "$DIR/password")" ]; then exit 0; fi
    echo "Sorry, try again." >&2; exit 1 ;;
  *"sudo -S -p '' bash"*)
    if [ -f "$DIR/exit3" ]; then case "$CMD" in *uninstall.sh*) echo "account kept: something else uses it"; exit 3 ;; esac; fi
    echo "== verifying the bundle"; echo "checksums OK"
    [ -f "$DIR/echo-password" ] && echo "debug: password was $(cat "$DIR/password")"
    echo "Installed."; exit 0 ;;
  *"sha256sum --check"*) [ -f "$DIR/bad-checksum" ] && exit 1; echo "bundle checksums verified on the host"; exit 0 ;;
  *"sh -s"*)
    if grep -q 'uname -m' "$DIR/calls/$N.stdin"; then echo "arch=$(cat "$DIR/arch" 2>/dev/null || echo x86_64)"; echo "systemd=1"; fi
    exit 0 ;;
esac
exit 0
"##;

    struct Rig {
        dir: tempfile::TempDir,
        bundle: tempfile::TempDir,
    }

    static ENV: Mutex<()> = Mutex::new(());

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("fake-ssh");
        std::fs::write(&fake, FAKE_SSH).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(dir.path().join("password"), PASSWORD).unwrap();
        let bundle = tempfile::tempdir().unwrap();
        for f in [
            "install.sh",
            "uninstall.sh",
            "SHA256SUMS",
            "overseer-exec",
            "overseerd",
            "overseer",
            "overseerd.service.in",
            "overseer-exec.service.in",
            "policy/fleet.policy",
        ] {
            let p = bundle.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        Rig { dir, bundle }
    }

    fn collect() -> (Sink, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let l2 = lines.clone();
        (Arc::new(move |s| l2.lock().unwrap().push(s)), lines)
    }

    fn route() -> Route {
        Route { addr: "203.0.113.9".into(), port: 22, key: PathBuf::from("/tmp/key") }
    }

    fn calls(r: &Rig) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for n in 1.. {
            let a = r.dir.path().join("calls").join(format!("{n}.argv"));
            let Ok(argv) = std::fs::read_to_string(&a) else { break };
            out.push((argv, std::fs::read_to_string(r.dir.path().join("calls").join(format!("{n}.stdin"))).unwrap_or_default()));
        }
        out
    }

    #[allow(clippy::await_holding_lock)] // the guard serialises tests that set a process-wide variable
    async fn run_install(r: &Rig, password: &str, opts: &InstallOptions) -> (Result<(), String>, Vec<String>) {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: serialised by ENV in this module.
        unsafe { std::env::set_var("OVERSEER_SSH", r.dir.path().join("fake-ssh")) };
        let (sink, lines) = collect();
        let res = install_on("alice", &route(), r.bundle.path(), opts, Arc::new(Secret::new(password.into())), sink).await;
        unsafe { std::env::remove_var("OVERSEER_SSH") };
        let l = lines.lock().unwrap().clone();
        (res, l)
    }

    fn opts() -> InstallOptions {
        InstallOptions {
            account: AccountChoice::Create { name: "overseer".into() },
            install_policy: true,
            allow_users: vec![],
            allow_groups: vec![],
        }
    }

    #[cfg_attr(not(unix), ignore = "drives a fake ssh written as a POSIX shell script")]
    #[tokio::test]
    async fn the_password_goes_only_to_the_two_sudo_calls_and_never_to_a_command_line_or_the_file_copy() {
        let r = rig();
        let (res, log) = run_install(&r, PASSWORD, &opts()).await;
        assert!(res.is_ok(), "{res:?} {log:?}");
        let all = calls(&r);
        assert!(!all.is_empty());
        for (argv, stdin) in &all {
            assert!(!argv.contains(PASSWORD), "the password must never be an argument: {argv}");
            let is_sudo = argv.contains("sudo -S -p ''");
            assert_eq!(stdin.contains(PASSWORD), is_sudo, "password on stdin only for sudo calls: {argv} / {stdin:?}");
            if is_sudo {
                assert_eq!(stdin, &format!("{PASSWORD}\n"), "exactly one line");
            }
        }
        assert_eq!(all.iter().filter(|(a, _)| a.contains("sudo -S")).count(), 2, "one check, one install");
        assert!(!log.iter().any(|l| l.contains(PASSWORD)));
    }

    #[cfg_attr(not(unix), ignore = "drives a fake ssh written as a POSIX shell script")]
    #[tokio::test]
    async fn the_steps_happen_in_the_safe_order() {
        let r = rig();
        let (res, _) = run_install(&r, PASSWORD, &opts()).await;
        res.unwrap();
        let order: Vec<&str> = calls(&r)
            .iter()
            .map(|(a, _)| {
                if a.contains("sudo -S -p '' -v") {
                    "sudo-check"
                } else if a.contains("sudo -S -p '' bash") {
                    "install"
                } else if a.contains("tar -xf") {
                    "extract"
                } else if a.contains("sha256sum") {
                    "verify"
                } else if a.contains("rm -rf") && a.contains("mkdir") {
                    "stage-prep"
                } else if a.contains("rm -rf") {
                    "cleanup"
                } else {
                    "preflight"
                }
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|s| Box::leak(s.to_string().into_boxed_str()) as &str)
            .collect();
        let pos = |name: &str| order.iter().position(|s| *s == name).unwrap_or_else(|| panic!("{name} missing in {order:?}"));
        assert!(
            pos("preflight") < pos("sudo-check")
                && pos("sudo-check") < pos("stage-prep")
                && pos("stage-prep") < pos("extract")
                && pos("extract") < pos("verify")
                && pos("verify") < pos("install")
                && pos("install") < pos("cleanup"),
            "{order:?}"
        );
    }

    #[cfg_attr(not(unix), ignore = "drives a fake ssh written as a POSIX shell script")]
    #[tokio::test]
    async fn a_wrong_password_stops_everything_before_any_file_is_copied() {
        let r = rig();
        let (res, _) = run_install(&r, "wrong", &opts()).await;
        assert!(res.unwrap_err().contains("did not accept that password"));
        let all = calls(&r);
        assert!(
            !all.iter().any(|(a, _)| a.contains("tar -xf") || a.contains("mkdir") || a.contains("install.sh")),
            "nothing may be copied or run after a bad password"
        );
    }

    #[cfg_attr(not(unix), ignore = "drives a fake ssh written as a POSIX shell script")]
    #[tokio::test]
    async fn a_password_echoed_back_by_the_host_is_scrubbed_from_what_the_window_shows() {
        let r = rig();
        std::fs::write(r.dir.path().join("echo-password"), "1").unwrap();
        let (res, log) = run_install(&r, PASSWORD, &opts()).await;
        res.unwrap();
        assert!(log.iter().any(|l| l.contains("debug: password was ********")), "{log:?}");
        assert!(!log.iter().any(|l| l.contains(PASSWORD)));
    }

    #[cfg_attr(not(unix), ignore = "drives a fake ssh written as a POSIX shell script")]
    #[tokio::test]
    async fn an_unsupported_host_or_a_corrupt_copy_is_refused_before_the_installer_runs() {
        let r = rig();
        std::fs::write(r.dir.path().join("arch"), "aarch64").unwrap();
        let (res, _) = run_install(&r, PASSWORD, &opts()).await;
        assert!(res.unwrap_err().contains("x86_64 only"));
        assert!(!calls(&r).iter().any(|(a, _)| a.contains("sudo")), "no sudo before the architecture is known to be supported");

        let r = rig();
        std::fs::write(r.dir.path().join("bad-checksum"), "1").unwrap();
        let (res, _) = run_install(&r, PASSWORD, &opts()).await;
        assert!(res.unwrap_err().contains("failed its checksum"));
        assert!(!calls(&r).iter().any(|(a, _)| a.contains("sudo -S -p '' bash")), "the installer must not run on a corrupt copy");
    }

    #[test]
    fn remote_commands_are_constants_plus_validated_names() {
        let base = "sudo -S -p '' bash \"$HOME/.overseer-install/install.sh\"";
        assert_eq!(
            remote_install_command("alice", &opts()).unwrap(),
            format!("{base} --create-account overseer --allow-user alice --install-policy")
        );
        let existing = InstallOptions {
            account: AccountChoice::Existing { user: "svc-build".into() },
            install_policy: false,
            allow_users: vec!["bob".into(), "alice".into()],
            allow_groups: vec!["ops".into()],
        };
        assert_eq!(
            remote_install_command("alice", &existing).unwrap(),
            format!("{base} --run-as svc-build --allow-user alice --allow-user bob --allow-group ops"),
            "the sign-in account is always allowed, once"
        );
        for bad in ["", "a b", "a;rm -rf /", "$(id)", "-x", "a'b", "a\"b", "a`b`", "1abc"] {
            let mut o = opts();
            o.account = AccountChoice::Create { name: bad.into() };
            assert!(remote_install_command("alice", &o).is_err(), "create {bad:?}");
            o.account = AccountChoice::Existing { user: bad.into() };
            assert!(remote_install_command("alice", &o).is_err(), "existing {bad:?}");
            let mut o = opts();
            o.allow_users = vec![bad.into()];
            assert!(remote_install_command("alice", &o).is_err(), "allow user {bad:?}");
            let mut o = opts();
            o.allow_groups = vec![bad.into()];
            assert!(remote_install_command("alice", &o).is_err(), "allow group {bad:?}");
        }
        assert!(remote_install_command("a b", &opts()).is_err());
        assert!(!remote_install_command("alice", &opts()).unwrap().contains("update-clean"), "no engine option exists any more");
        assert_eq!(remote_uninstall_command(false, false), "sudo -S -p '' bash /usr/local/lib/overseer/uninstall.sh");
        assert_eq!(remote_uninstall_command(true, false), "sudo -S -p '' bash /usr/local/lib/overseer/uninstall.sh --purge");
        assert_eq!(
            remote_uninstall_command(false, true),
            "sudo -S -p '' bash /usr/local/lib/overseer/uninstall.sh --remove-account --yes",
            "removing the account implies purging; the host decides whether it may"
        );
    }

    #[test]
    fn an_install_request_without_an_account_choice_does_not_parse() {
        assert!(serde_json::from_str::<InstallOptions>(r#"{"install_policy":true}"#).is_err());
        let o: InstallOptions = serde_json::from_str(r#"{"account":{"mode":"create","name":"overseer"},"install_policy":false}"#).unwrap();
        assert_eq!(o.account, AccountChoice::Create { name: "overseer".into() });
        let o: InstallOptions =
            serde_json::from_str(r#"{"account":{"mode":"existing","user":"alice"},"install_policy":false,"allow_groups":["ops"]}"#)
                .unwrap();
        assert_eq!((o.account, o.allow_groups), (AccountChoice::Existing { user: "alice".into() }, vec!["ops".to_string()]));
        assert!(serde_json::from_str::<InstallOptions>(r#"{"account":{"mode":"default"},"install_policy":false}"#).is_err());
        let o: InstallOptions = serde_json::from_str(r#"{"account":{"mode":"keep"},"install_policy":false}"#).unwrap();
        assert_eq!(
            remote_install_command("alice", &o).unwrap(),
            "sudo -S -p '' bash \"$HOME/.overseer-install/install.sh\" --allow-user alice"
        );
    }

    #[cfg_attr(not(unix), ignore = "drives a fake ssh written as a POSIX shell script")]
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // serialises tests that set a process-wide variable
    async fn uninstall_checks_sudo_first_and_sends_the_password_only_to_sudo() {
        let r = rig();
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("OVERSEER_SSH", r.dir.path().join("fake-ssh")) };
        let (sink, _) = collect();
        let bad = uninstall_on("alice", &route(), false, false, Arc::new(Secret::new("nope".into())), sink.clone()).await;
        assert!(bad.is_err());
        assert!(!calls(&r).iter().any(|(a, _)| a.contains("uninstall.sh")), "no uninstall after a wrong password");
        uninstall_on("alice", &route(), true, false, Arc::new(Secret::new(PASSWORD.into())), sink).await.unwrap();
        unsafe { std::env::remove_var("OVERSEER_SSH") };
        assert!(calls(&r).iter().any(|(a, s)| a.contains("uninstall.sh") && a.contains("--purge") && s == &format!("{PASSWORD}\n")));
        assert!(!calls(&r).iter().any(|(a, _)| a.contains(PASSWORD)));
    }

    #[cfg_attr(not(unix), ignore = "drives a fake ssh written as a POSIX shell script")]
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // serialises tests that set a process-wide variable
    async fn a_kept_account_is_reported_not_treated_as_a_failure() {
        let r = rig();
        std::fs::write(r.dir.path().join("exit3"), "1").unwrap();
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { std::env::set_var("OVERSEER_SSH", r.dir.path().join("fake-ssh")) };
        let (sink, lines) = collect();
        let res = uninstall_on("alice", &route(), true, true, Arc::new(Secret::new(PASSWORD.into())), sink).await;
        unsafe { std::env::remove_var("OVERSEER_SSH") };
        res.unwrap();
        let log = lines.lock().unwrap().join("\n");
        assert!(log.contains("except the service account, which was kept"), "{log}");
        assert!(calls(&r).iter().any(|(a, _)| a.contains("--remove-account --yes")));
    }

    #[test]
    fn the_secret_never_prints_itself_and_redacts_exactly() {
        let s = Secret::new("hunter2".into());
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert_eq!(s.redact("x hunter2 y hunter2"), "x ******** y ********");
        assert_eq!(Secret::new(String::new()).redact("abc"), "abc");
    }

    #[test]
    fn a_directory_is_only_a_bundle_if_it_has_everything() {
        let r = rig();
        assert!(is_bundle(r.bundle.path()));
        std::fs::remove_file(r.bundle.path().join("overseerd.service.in")).unwrap();
        assert!(!is_bundle(r.bundle.path()));
    }
}
