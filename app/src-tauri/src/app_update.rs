//! Updates for the Server Overseer desktop app itself. (The daemon on each server is updated by the app's own
//! install flow, which already compares each server's daemon with the bundle this app carries.)
//!
//! Rust owns the whole flow and the window only presents it: where this copy was installed from (and so whether it
//! can replace itself), the check against the release manifest, the download with progress, the signature check,
//! install and restart, and the "skip this version" memory. Every change is published to the window as an
//! `app-update` event carrying one [`AppUpdateState`], so the interface never infers anything.
//!
//! Trust model: a release is signed with a minisign key whose public half is compiled into the app
//! (`plugins.updater.pubkey`). The updater refuses any package that does not verify, and `requireSignedVersion` ties
//! each signature to the version it was made for, so the (unsigned) manifest cannot push an older, validly signed
//! build. Nothing is downloaded or installed without a person pressing a button; the background check only looks.
//! The window gets no updater permission: it can only ask this module, through the commands in `lib.rs`.
//!
//! A build without an updater key (every local and CI build) has no `plugins.updater` section; then the plugin is
//! not registered and this module reports "updates are not set up in this build".

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const RELEASES_URL: &str = "https://github.com/ImYourBoyRoy/Server_Overseer/releases";
const EVENT: &str = "app-update";

/// First automatic check, after startup has settled.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(45);
/// How often the background loop looks at the clock (cheap; the real cadence is below).
const TICK: Duration = Duration::from_secs(30 * 60);
/// A successful automatic check is repeated after this long.
const CHECK_EVERY_SECS: i64 = 12 * 60 * 60;
/// A failed one (offline, GitHub down) is retried sooner.
const RETRY_AFTER_FAILURE_SECS: i64 = 60 * 60;
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
/// A download that has neither finished nor failed by now is stuck.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const MAX_NOTES_CHARS: usize = 6000;

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Where this copy came from, and whether it can replace itself
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    /// Linux AppImage: the file is replaced in place.
    AppImage,
    /// macOS `.app` in a normal location: the bundle is replaced in place.
    MacApp,
    /// Windows installer build: the new installer runs for the current user.
    WindowsInstall,
    /// Linux `.deb` / `.rpm` under /usr or /opt: the package manager owns the files.
    LinuxPackage,
    /// macOS app opened from a disk image or a quarantined temporary location.
    MacTransient,
    /// A debug build from a source checkout.
    Development,
    /// A bare binary or source install with no release bundle to swap.
    Other,
}

impl InstallKind {
    pub fn can_self_update(self) -> bool {
        matches!(self, Self::AppImage | Self::MacApp | Self::WindowsInstall)
    }
}

/// Decides the install kind from facts about the running process. Pure, so it is unit-tested for every platform
/// from any platform.
pub fn classify(os: &str, exe: &Path, appimage: bool, debug: bool) -> InstallKind {
    if debug {
        return InstallKind::Development;
    }
    let path = exe.to_string_lossy();
    match os {
        "linux" => {
            if appimage {
                InstallKind::AppImage
            } else if exe.starts_with("/usr") || exe.starts_with("/opt") {
                InstallKind::LinuxPackage
            } else {
                InstallKind::Other
            }
        }
        "macos" => {
            if path.starts_with("/Volumes/") || path.contains("/AppTranslocation/") {
                InstallKind::MacTransient
            } else if path.contains(".app/Contents/MacOS") {
                InstallKind::MacApp
            } else {
                InstallKind::Other
            }
        }
        "windows" => InstallKind::WindowsInstall,
        _ => InstallKind::Other,
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct InstallInfo {
    pub kind: InstallKind,
    pub self_update: bool,
    /// Plain-language explanation shown next to the update controls.
    pub detail: String,
}

pub fn install_info(kind: InstallKind) -> InstallInfo {
    let detail = match kind {
        InstallKind::AppImage => "Updates replace this AppImage file in place.",
        InstallKind::MacApp => "Updates replace Server Overseer.app in place.",
        InstallKind::WindowsInstall => "The installer runs for your user account, then Server Overseer reopens.",
        InstallKind::LinuxPackage => {
            "This copy was installed from a .deb or .rpm package, so your package manager owns its files. Download the newer package from the release page and install it over this one."
        }
        InstallKind::MacTransient => {
            "Server Overseer is running from a disk image or a temporary location. Move it to the Applications folder and open it from there to turn on updates."
        }
        InstallKind::Development => "This is a development build, so update checks are off.",
        InstallKind::Other => {
            "This copy was not installed from a release bundle, so it cannot replace itself. Install a release, or rebuild from source."
        }
    };
    InstallInfo { kind, self_update: kind.can_self_update(), detail: detail.to_string() }
}

/// Like [`install_info`], but knowing which package the release offers for this copy. The updater picks
/// `<os>-<arch>-deb` / `-rpm` entries from the manifest for package installs; when the release has one, the app can
/// install it itself (after the system's administrator prompt). Otherwise a package install is updated by hand.
pub fn install_info_for(kind: InstallKind, package_url: Option<&str>) -> InstallInfo {
    let is_package = |u: &str| {
        let u = u.split(['?', '#']).next().unwrap_or(u).to_ascii_lowercase();
        u.ends_with(".deb") || u.ends_with(".rpm")
    };
    match (kind, package_url) {
        (InstallKind::LinuxPackage, Some(url)) if is_package(url) => InstallInfo {
            kind,
            self_update: true,
            detail: "Installing the update asks for administrator approval, then your package manager replaces this copy.".to_string(),
        },
        _ => install_info(kind),
    }
}

fn detect_kind() -> InstallKind {
    let exe = std::env::current_exe().unwrap_or_default();
    classify(std::env::consts::OS, &exe, std::env::var_os("APPIMAGE").is_some(), cfg!(debug_assertions))
}

// ---------------------------------------------------------------------------
// State published to the window
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Phase {
    /// Nothing checked yet this session.
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading {
        received: u64,
        total: Option<u64>,
        percent: Option<u8>,
    },
    /// Downloaded and verified; waiting for the user to restart into it.
    Ready,
    Installing,
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    /// Release notes as plain text (never HTML).
    pub notes: String,
    /// Unix seconds of publication, when the manifest has one.
    pub published: Option<i64>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppUpdateState {
    /// False in a build made without an updater key: nothing below can be used.
    pub configured: bool,
    pub current_version: String,
    pub install: InstallInfo,
    pub phase: Phase,
    pub release: Option<ReleaseInfo>,
    /// Unix seconds of the last successful check.
    pub last_checked: Option<i64>,
    /// The offered version is the one the person chose to skip.
    pub skipped: bool,
    /// The background check is on.
    pub auto_check: bool,
    /// Set for one session after an update: the version we came from.
    pub just_updated: Option<String>,
    pub releases_url: String,
}

// ---------------------------------------------------------------------------
// Small pure helpers
// ---------------------------------------------------------------------------

pub fn progress_percent(received: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|t| *t > 0)?;
    Some(((received.min(total) as f64 / total as f64) * 100.0).floor() as u8)
}

/// Release notes arrive from the network: keep text only, drop control characters, collapse long runs of blank
/// lines and cap the length.
pub fn clean_notes(raw: &str) -> String {
    let mut out = String::new();
    let mut blank_run = 0;
    for line in raw.replace("\r\n", "\n").lines() {
        let line: String = line.chars().filter(|c| !c.is_control() || *c == '\t').collect();
        let line = line.trim_end();
        if line.is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                continue;
            }
        } else {
            blank_run = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    let trimmed = out.trim();
    if trimmed.chars().count() <= MAX_NOTES_CHARS {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(MAX_NOTES_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// Whether the background loop should check now.
pub fn check_due(last_attempt: Option<i64>, last_failed: bool, now: i64) -> bool {
    let Some(at) = last_attempt else { return true };
    let wait = if last_failed { RETRY_AFTER_FAILURE_SECS } else { CHECK_EVERY_SECS };
    now - at >= wait
}

/// Turns the updater's errors into something a person can act on.
pub fn friendly_error(e: &tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error as E;
    match e {
        E::Reqwest(_) | E::Network(_) => "Could not reach GitHub. Check your internet connection and try again.".to_string(),
        E::ReleaseNotFound | E::TargetNotFound(_) | E::TargetsNotFound(_) => {
            "The release server has no build of Server Overseer for this system yet.".to_string()
        }
        E::Minisign(_) | E::Base64(_) | E::SignatureUtf8(_) => "The downloaded update failed its signature check and was not installed.".to_string(),
        E::SignedVersionMismatch { .. } | E::MissingSignedVersion => {
            "The update's signature does not match the version it announced, so it was not installed.".to_string()
        }
        E::AuthenticationFailed => "Administrator approval was cancelled, so nothing was installed.".to_string(),
        E::DebInstallFailed | E::PackageInstallFailed => "Your package manager could not install the update.".to_string(),
        E::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
            "Server Overseer cannot replace itself here (permission denied). Move it to a folder you own, or install the new version manually.".to_string()
        }
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Small persisted memory: the skipped version and the automatic-check choice
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct Memory {
    skipped_version: Option<String>,
    check_automatically: bool,
}

impl Default for Memory {
    fn default() -> Self {
        Self { skipped_version: None, check_automatically: true }
    }
}

fn load_memory(path: Option<&Path>) -> Memory {
    path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Writes a small private state file next to the app's other settings, through a temporary file so a crash never
/// leaves half of one.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        let _ = overseer_proto::fsperm::private_dir(dir);
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    overseer_proto::fsperm::private_file(&tmp)?;
    overseer_proto::fsperm::replace_file(&tmp, path)
}

fn save_memory(path: Option<&Path>, memory: &Memory) {
    let (Some(path), Ok(json)) = (path, serde_json::to_string_pretty(memory)) else { return };
    let _ = write_private(path, &json);
}

// ---------------------------------------------------------------------------
// "Just updated" marker: written right before installing, read once after the restart
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    from: String,
    to: String,
}

fn write_marker(path: Option<&Path>, from: &str, to: &str) {
    let (Some(path), Ok(json)) = (path, serde_json::to_string(&Marker { from: from.into(), to: to.into() })) else { return };
    let _ = write_private(path, &json);
}

/// Reads and removes the marker. Returns the previous version only when we really are the new one (a failed install
/// leaves the old version running and the marker is just discarded).
fn take_marker(path: Option<&Path>, current: &str) -> Option<String> {
    let path = path?;
    let marker: Marker = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let _ = std::fs::remove_file(path);
    (marker.to == current && marker.from != current).then_some(marker.from)
}

// ---------------------------------------------------------------------------
// The manager
// ---------------------------------------------------------------------------

struct Inner {
    configured: bool,
    kind: InstallKind,
    install: InstallInfo,
    phase: Phase,
    release: Option<ReleaseInfo>,
    last_checked: Option<i64>,
    last_attempt: Option<i64>,
    last_failed: bool,
    just_updated: Option<String>,
    memory: Memory,
    /// The pending update and its verified package, held between "Download" and "Restart".
    update: Option<Update>,
    package: Option<Arc<Vec<u8>>>,
}

#[derive(Clone)]
pub struct AppUpdates {
    inner: Arc<Mutex<Inner>>,
    /// One step at a time (check, download, install).
    step: Arc<tokio::sync::Mutex<()>>,
    memory_path: Option<PathBuf>,
    marker_path: Option<PathBuf>,
}

impl AppUpdates {
    pub fn load(configured: bool) -> Self {
        let dir = crate::registry::config_dir();
        Self::with_kind(Some(dir), detect_kind(), configured)
    }

    fn with_kind(config_dir: Option<PathBuf>, kind: InstallKind, configured: bool) -> Self {
        let memory_path = config_dir.as_ref().map(|d| d.join("app-update.json"));
        let marker_path = config_dir.as_ref().map(|d| d.join("update-marker.json"));
        let just_updated = take_marker(marker_path.as_deref(), env!("CARGO_PKG_VERSION"));
        Self {
            inner: Arc::new(Mutex::new(Inner {
                configured,
                kind,
                install: install_info(kind),
                phase: Phase::Idle,
                release: None,
                last_checked: None,
                last_attempt: None,
                last_failed: false,
                just_updated,
                memory: load_memory(memory_path.as_deref()),
                update: None,
                package: None,
            })),
            step: Arc::new(tokio::sync::Mutex::new(())),
            memory_path,
            marker_path,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn state(&self) -> AppUpdateState {
        let g = self.lock();
        AppUpdateState {
            configured: g.configured,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            install: g.install.clone(),
            phase: g.phase.clone(),
            skipped: g.release.as_ref().is_some_and(|r| g.memory.skipped_version.as_deref() == Some(r.version.as_str())),
            release: g.release.clone(),
            last_checked: g.last_checked,
            auto_check: g.memory.check_automatically,
            just_updated: g.just_updated.clone(),
            releases_url: RELEASES_URL.to_string(),
        }
    }

    fn publish(&self, app: &AppHandle) {
        let _ = app.emit(EVENT, self.state());
    }

    fn set_phase(&self, app: &AppHandle, phase: Phase) {
        self.lock().phase = phase;
        self.publish(app);
    }

    fn not_configured() -> String {
        "Updates are not set up in this build (it was made without an update key).".to_string()
    }

    // ----- check -----

    /// Looks for a newer release. `manual` is the person pressing "Check now": it reports failures and shows a
    /// skipped version again. Automatic checks stay quiet unless something new turns up.
    pub async fn check(&self, app: &AppHandle, manual: bool) -> AppUpdateState {
        let Ok(_step) = self.step.try_lock() else { return self.state() };
        let (configured, development, holding) = {
            let g = self.lock();
            (
                g.configured,
                g.install.kind == InstallKind::Development && !debug_endpoint_override(),
                // A downloaded package is kept until it is installed or the app quits.
                matches!(g.phase, Phase::Downloading { .. } | Phase::Ready | Phase::Installing),
            )
        };
        if !configured || development {
            if manual {
                let message = if configured { "Update checks are off in development builds.".to_string() } else { Self::not_configured() };
                self.set_phase(app, Phase::Failed { message });
            }
            return self.state();
        }
        if holding {
            return self.state();
        }
        if manual {
            self.set_phase(app, Phase::Checking);
        }

        let now = now_secs();
        let result = match build_updater(app) {
            Ok(updater) => match tokio::time::timeout(CHECK_TIMEOUT, updater.check()).await {
                Ok(r) => r.map_err(|e| friendly_error(&e)),
                Err(_) => Err("The update server did not answer in time.".to_string()),
            },
            Err(e) => Err(e),
        };

        match result {
            Ok(found) => {
                {
                    let mut g = self.lock();
                    g.last_attempt = Some(now);
                    g.last_checked = Some(now);
                    g.last_failed = false;
                    match found {
                        Some(update) => {
                            g.install = install_info_for(g.kind, Some(update.download_url.as_str()));
                            g.release = Some(release_info(&update));
                            g.update = Some(update);
                            g.phase = Phase::Available;
                        }
                        None => {
                            g.release = None;
                            g.update = None;
                            g.install = install_info(g.kind);
                            g.phase = Phase::UpToDate;
                        }
                    }
                }
                self.publish(app);
            }
            Err(message) => {
                {
                    let mut g = self.lock();
                    g.last_attempt = Some(now);
                    g.last_failed = true;
                    if manual {
                        g.phase = Phase::Failed { message };
                    }
                }
                if manual {
                    self.publish(app);
                }
            }
        }
        self.state()
    }

    // ----- download -----

    /// Downloads the offered package and verifies its signature. Needs a release the app can install itself.
    pub async fn download(&self, app: &AppHandle) -> Result<AppUpdateState, String> {
        let _step = self.step.try_lock().map_err(|_| "Another update step is already running.".to_string())?;
        let update = {
            let g = self.lock();
            if !g.install.self_update {
                return Err(g.install.detail.clone());
            }
            if !matches!(g.phase, Phase::Available | Phase::Failed { .. }) {
                return Err("There is no update to download.".to_string());
            }
            g.update.clone().ok_or_else(|| "There is no update to download. Check for updates first.".to_string())?
        };

        self.set_phase(app, Phase::Downloading { received: 0, total: None, percent: Some(0) });

        let this = self.clone();
        let progress_app = app.clone();
        let mut received: u64 = 0;
        let mut last_percent: Option<u8> = None;
        let download = update.download(
            move |chunk, total| {
                received += chunk as u64;
                let percent = progress_percent(received, total);
                // Publish on whole-percent changes (or every 256 KiB when the size is unknown).
                if percent != last_percent || (percent.is_none() && received % (256 * 1024) < chunk as u64) {
                    last_percent = percent;
                    this.lock().phase = Phase::Downloading { received, total, percent };
                    let _ = progress_app.emit(EVENT, this.state());
                }
            },
            || {},
        );

        match tokio::time::timeout(DOWNLOAD_TIMEOUT, download).await {
            Ok(Ok(bytes)) => {
                {
                    let mut g = self.lock();
                    g.package = Some(Arc::new(bytes));
                    g.phase = Phase::Ready;
                }
                self.publish(app);
                Ok(self.state())
            }
            outcome => {
                let message = match outcome {
                    Ok(Err(e)) => friendly_error(&e),
                    _ => "The download took too long and was stopped.".to_string(),
                };
                self.set_phase(app, Phase::Failed { message: message.clone() });
                Err(message)
            }
        }
    }

    // ----- install -----

    /// Installs the downloaded package and restarts into it. On Windows the installer takes over and the process
    /// exits; elsewhere the app relaunches itself. Does not return on success.
    pub async fn install_and_restart(&self, app: &AppHandle) -> Result<(), String> {
        let _step = self.step.try_lock().map_err(|_| "Another update step is already running.".to_string())?;
        let (update, package) = {
            let g = self.lock();
            if g.phase != Phase::Ready {
                return Err("The update has not been downloaded yet.".to_string());
            }
            match (g.update.clone(), g.package.clone()) {
                (Some(u), Some(p)) => (u, p),
                _ => return Err("The downloaded update is no longer available. Download it again.".to_string()),
            }
        };

        self.set_phase(app, Phase::Installing);
        write_marker(self.marker_path.as_deref(), env!("CARGO_PKG_VERSION"), &update.version);

        let installing = update.clone();
        let outcome = tokio::task::spawn_blocking(move || installing.install(package.as_slice())).await;
        match outcome {
            Ok(Ok(())) => app.restart(),
            other => {
                if let Some(p) = &self.marker_path {
                    let _ = std::fs::remove_file(p);
                }
                let message = match other {
                    Ok(Err(e)) => friendly_error(&e),
                    _ => "The installer stopped unexpectedly.".to_string(),
                };
                // The verified package is still in memory: the person can retry.
                self.lock().phase = Phase::Failed { message: message.clone() };
                self.publish(app);
                Err(message)
            }
        }
    }

    // ----- small actions -----

    /// Stops offering this version. The next release is offered again.
    pub fn skip(&self, app: &AppHandle, version: &str) -> AppUpdateState {
        let memory = {
            let mut g = self.lock();
            g.memory.skipped_version = Some(version.to_string());
            g.memory.clone()
        };
        save_memory(self.memory_path.as_deref(), &memory);
        self.publish(app);
        self.state()
    }

    /// Turns the background check on or off.
    pub fn set_auto_check(&self, app: &AppHandle, on: bool) -> AppUpdateState {
        let memory = {
            let mut g = self.lock();
            g.memory.check_automatically = on;
            g.memory.clone()
        };
        save_memory(self.memory_path.as_deref(), &memory);
        self.publish(app);
        self.state()
    }

    /// Clears the one-session "updated from" banner.
    pub fn dismiss_just_updated(&self, app: &AppHandle) -> AppUpdateState {
        self.lock().just_updated = None;
        self.publish(app);
        self.state()
    }

    /// Whether a background check should run now.
    fn due(&self) -> bool {
        let g = self.lock();
        let busy = matches!(g.phase, Phase::Checking | Phase::Downloading { .. } | Phase::Installing | Phase::Ready)
            || (g.install.kind == InstallKind::Development && !debug_endpoint_override());
        g.configured && g.memory.check_automatically && !busy && check_due(g.last_attempt, g.last_failed, now_secs())
    }

    /// Background loop: a first check shortly after launch, then about twice a day, while "Check automatically" is on.
    /// It only looks; a download or install always waits for a person.
    pub fn spawn(&self, app: AppHandle) {
        let this = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(FIRST_CHECK_DELAY).await;
            loop {
                if this.due() {
                    this.check(&app, false).await;
                }
                tokio::time::sleep(TICK).await;
            }
        });
    }
}

/// What the window shows about an offered update. Notes come from the network, so they are cleaned.
fn release_info(update: &Update) -> ReleaseInfo {
    ReleaseInfo {
        url: format!("{RELEASES_URL}/tag/v{}", update.version),
        notes: clean_notes(update.body.as_deref().unwrap_or("")),
        published: update.date.map(|d| d.unix_timestamp()),
        version: update.version.clone(),
    }
}

/// Debug builds may point the check at a local manifest (`OVERSEER_UPDATE_URL`) to rehearse the flow. Release builds
/// ignore it and only ever use the endpoint compiled into tauri.conf.json.
#[cfg(debug_assertions)]
fn debug_endpoint_override() -> bool {
    std::env::var("OVERSEER_UPDATE_URL").is_ok_and(|v| !v.trim().is_empty())
}

#[cfg(not(debug_assertions))]
fn debug_endpoint_override() -> bool {
    false
}

fn build_updater<R: tauri::Runtime>(app: &AppHandle<R>) -> Result<tauri_plugin_updater::Updater, String> {
    #[allow(unused_mut)]
    let mut builder = app.updater_builder();
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("OVERSEER_UPDATE_URL")
        && !url.trim().is_empty()
    {
        let parsed = url.trim().parse().map_err(|e| format!("OVERSEER_UPDATE_URL is not a URL: {e}"))?;
        builder = builder.endpoints(vec![parsed]).map_err(|e| friendly_error(&e))?;
    }
    builder.build().map_err(|e| friendly_error(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn classifies_every_platform() {
        assert_eq!(classify("linux", &p("/tmp/.mount_x/usr/bin/server-overseer"), true, false), InstallKind::AppImage);
        assert_eq!(classify("linux", &p("/usr/bin/server-overseer"), false, false), InstallKind::LinuxPackage);
        assert_eq!(classify("linux", &p("/opt/Server Overseer/server-overseer"), false, false), InstallKind::LinuxPackage);
        assert_eq!(classify("linux", &p("/srv/tools/server-overseer"), false, false), InstallKind::Other);
        assert_eq!(
            classify("macos", &p("/Applications/Server Overseer.app/Contents/MacOS/server-overseer"), false, false),
            InstallKind::MacApp
        );
        assert_eq!(
            classify("macos", &p("/Volumes/Server Overseer/Server Overseer.app/Contents/MacOS/x"), false, false),
            InstallKind::MacTransient
        );
        assert_eq!(
            classify("macos", &p("/private/var/folders/AppTranslocation/ABC/d/S.app/Contents/MacOS/x"), false, false),
            InstallKind::MacTransient
        );
        assert_eq!(
            classify("windows", &p(r"C:\Users\u\AppData\Local\Server Overseer\server-overseer.exe"), false, false),
            InstallKind::WindowsInstall
        );
        assert_eq!(classify("freebsd", &p("/usr/local/bin/x"), false, false), InstallKind::Other);
    }

    #[test]
    fn debug_builds_never_self_update() {
        assert_eq!(classify("linux", &p("/usr/bin/x"), true, true), InstallKind::Development);
        assert!(!InstallKind::Development.can_self_update());
    }

    #[test]
    fn only_replaceable_installs_can_self_update() {
        for (kind, expected) in [
            (InstallKind::AppImage, true),
            (InstallKind::MacApp, true),
            (InstallKind::WindowsInstall, true),
            (InstallKind::LinuxPackage, false),
            (InstallKind::MacTransient, false),
            (InstallKind::Development, false),
            (InstallKind::Other, false),
        ] {
            assert_eq!(kind.can_self_update(), expected, "{kind:?}");
            assert_eq!(install_info(kind).self_update, expected, "{kind:?}");
        }
    }

    #[test]
    fn a_package_install_updates_itself_only_when_the_release_has_a_package() {
        let deb = install_info_for(InstallKind::LinuxPackage, Some("https://example.invalid/a/server-overseer_0.3.0_amd64.deb?x=1"));
        assert!(deb.self_update);
        let rpm = install_info_for(InstallKind::LinuxPackage, Some("https://example.invalid/a/server-overseer-0.3.0.x86_64.RPM"));
        assert!(rpm.self_update);
        let generic = install_info_for(InstallKind::LinuxPackage, Some("https://example.invalid/a/server-overseer.AppImage"));
        assert!(!generic.self_update);
        assert!(!install_info_for(InstallKind::LinuxPackage, None).self_update);
        // The package rule never makes another kind self-updating.
        assert!(!install_info_for(InstallKind::Other, Some("https://example.invalid/a.deb")).self_update);
    }

    #[test]
    fn progress_is_clamped_and_needs_a_known_size() {
        assert_eq!(progress_percent(0, Some(200)), Some(0));
        assert_eq!(progress_percent(100, Some(200)), Some(50));
        assert_eq!(progress_percent(999, Some(200)), Some(100));
        assert_eq!(progress_percent(10, None), None);
        assert_eq!(progress_percent(10, Some(0)), None);
    }

    #[test]
    fn notes_are_plain_text_and_capped() {
        assert_eq!(clean_notes("a\r\n\r\n\r\n\r\nb\u{0007}\n"), "a\n\nb");
        let long = "x".repeat(MAX_NOTES_CHARS + 50);
        let cleaned = clean_notes(&long);
        assert!(cleaned.ends_with('…'));
        assert_eq!(cleaned.chars().count(), MAX_NOTES_CHARS + 1);
    }

    #[test]
    fn automatic_checks_back_off_by_outcome() {
        let now = 1_000_000;
        assert!(check_due(None, false, now));
        assert!(!check_due(Some(now - 60), false, now));
        assert!(check_due(Some(now - CHECK_EVERY_SECS), false, now));
        assert!(!check_due(Some(now - 60), true, now));
        assert!(check_due(Some(now - RETRY_AFTER_FAILURE_SECS), true, now));
    }

    #[test]
    fn the_remembered_choices_default_to_checking_and_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app-update.json");
        assert_eq!(load_memory(Some(&path)), Memory::default());
        assert!(Memory::default().check_automatically);
        let m = Memory { skipped_version: Some("0.3.0".into()), check_automatically: false };
        save_memory(Some(&path), &m);
        assert_eq!(load_memory(Some(&path)), m);
        // A damaged file falls back to the defaults instead of failing.
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load_memory(Some(&path)), Memory::default());
        #[cfg(unix)]
        {
            save_memory(Some(&path), &m);
            assert_eq!(overseer_proto::fsperm::mode_bits(&path), Some(0o600));
        }
    }

    #[test]
    fn the_just_updated_marker_is_used_once_and_only_by_the_new_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-marker.json");
        write_marker(Some(&path), "0.2.0", "0.3.0");
        // Still running the old version (the install failed): discard it.
        assert_eq!(take_marker(Some(&path), "0.2.0"), None);
        assert!(!path.exists());
        write_marker(Some(&path), "0.2.0", "0.3.0");
        assert_eq!(take_marker(Some(&path), "0.3.0"), Some("0.2.0".to_string()));
        assert_eq!(take_marker(Some(&path), "0.3.0"), None, "read once");
    }

    #[test]
    fn state_reports_skipped_and_unconfigured() {
        let dir = tempfile::tempdir().unwrap();
        let updates = AppUpdates::with_kind(Some(dir.path().to_path_buf()), InstallKind::AppImage, false);
        let s = updates.state();
        assert!(!s.configured);
        assert!(s.auto_check);
        assert_eq!(s.phase, Phase::Idle);
        assert_eq!(s.current_version, env!("CARGO_PKG_VERSION"));
        assert!(!updates.due(), "an unconfigured build never checks in the background");
        {
            let mut g = updates.lock();
            g.configured = true;
            g.release = Some(ReleaseInfo { version: "9.9.9".into(), notes: String::new(), published: None, url: String::new() });
            g.memory.skipped_version = Some("9.9.9".into());
        }
        assert!(updates.state().skipped);
        assert!(updates.due());
        updates.lock().memory.check_automatically = false;
        assert!(!updates.due(), "the person turned the background check off");
    }

    /// A throwaway public key made for this test (its private half was never kept). Only its shape matters here.
    const THROWAWAY_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEE4NjE5MjgyMzRDOUE3QkEKUldTNnA4azBncEpocUJXcWNUNHZ5Z2M5NDZHSXArcU9jNGJyY202emc4Qy8vWjBXRWxhK3ZrNSsK";

    /// The release configuration file the workflow merges into a signed build must be accepted by the real updater plugin:
    /// right field names, a parsable endpoint, a well-formed key. Run on the mock runtime, so no window opens.
    #[test]
    fn the_release_updater_config_is_accepted_by_the_plugin() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.updater.conf.json")).unwrap();
        let mut conf: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(conf["bundle"]["createUpdaterArtifacts"], true);
        let updater = &mut conf["plugins"]["updater"];
        assert_eq!(updater["requireSignedVersion"], true, "an older signed build must never be accepted as an update");
        assert!(
            updater["endpoints"][0].as_str().unwrap().starts_with("https://github.com/"),
            "updates come over https from the project's releases"
        );
        updater["pubkey"] = THROWAWAY_PUBKEY.into();

        let mut context = mock_context(noop_assets());
        context.config_mut().plugins.0.insert("updater".to_string(), updater.clone());
        let app = mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .expect("the plugin accepts the release updater config");
        build_updater(app.handle()).expect("an updater can be built from it");

        // The same file without a key is refused by the plugin, which is why the plugin is registered only for a build that has one.
        let mut keyless = updater.clone();
        keyless.as_object_mut().unwrap().remove("pubkey");
        let mut context = mock_context(noop_assets());
        context.config_mut().plugins.0.insert("updater".to_string(), keyless);
        assert!(
            mock_builder().plugin(tauri_plugin_updater::Builder::new().build()).build(context).is_err(),
            "a keyless updater config must not start"
        );
    }

    #[test]
    fn a_build_without_the_key_has_no_updater_section() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tauri.conf.json")).unwrap();
        let conf: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(conf["plugins"]["updater"].is_null(), "the key lives only in tauri.updater.conf.json, merged by the release workflow");
        assert!(conf["bundle"]["createUpdaterArtifacts"].is_null());
    }

    /// `payload.bin` ("overseer test package") signed by the throwaway key above; made once with `cargo tauri signer sign`.
    const TEST_PAYLOAD: &[u8] = b"overseer test package";
    const TEST_PAYLOAD_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTNnA4azBncEpocUxESGJXRms0Rk8zcFBMT0RJbVF1STl1aXBFVUVjdGJiZytORUw0cDdiNFVuQ0ZjVU5tdEtrK1k4cUpMVjZ3VzYwNDZad2RqSFlQb094RkJoUkhEdlE0PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MTI4NTgyCWZpbGU6cGF5bG9hZC5iaW4KYnRCY2U2UURFNm9nSWh6Mld0czhyZGwvK1V1elROQ3IwWHZZSHdXZExTeVkxdGhDS3hjVEV0bnlyOXd4cUVEK2s5QXVNUHl3RWVaYjl4blZmb2JHQ1E9PQo=";

    /// Serves a manifest at `/latest.json` and `body` at `/pkg` on a local port, for `requests` requests, then stops.
    fn serve(version: &str, body: &'static [u8], requests: usize) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let manifest = serde_json::json!({
            "version": version,
            "notes": "Test notes.",
            "pub_date": "2026-12-24T00:00:00Z",
            "platforms": { "test-target": { "url": format!("{base}/pkg"), "signature": TEST_PAYLOAD_SIGNATURE } }
        })
        .to_string();
        std::thread::spawn(move || {
            for _ in 0..requests {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let first = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                let payload: &[u8] = if first.contains("/latest.json") { manifest.as_bytes() } else { body };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(payload);
            }
        });
        base
    }

    fn test_updater(base: &str) -> tauri_plugin_updater::Updater {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let mut context = mock_context(noop_assets());
        let conf = serde_json::json!({ "pubkey": THROWAWAY_PUBKEY, "endpoints": ["https://example.invalid/latest.json"] });
        context.config_mut().plugins.0.insert("updater".to_string(), conf);
        let app = mock_builder().plugin(tauri_plugin_updater::Builder::new().build()).build(context).unwrap();
        app.updater_builder()
            .endpoints(vec![format!("{base}/latest.json").parse().unwrap()])
            .unwrap()
            .target("test-target")
            .build()
            .unwrap()
    }

    /// The real check, download and signature verification against a local manifest (the install step replaces the running
    /// program and is not run here). A package that does not match its signature is refused; so is no update when current.
    #[tokio::test]
    async fn a_signed_update_is_found_downloaded_and_verified_and_a_tampered_one_refused() {
        // 1. A newer release, honestly signed: found, and downloaded intact.
        let base = serve("99.0.0", TEST_PAYLOAD, 2);
        let found = test_updater(&base).check().await.unwrap().expect("a newer release is offered");
        assert_eq!(found.version, "99.0.0");
        assert_eq!(release_info(&found).notes, "Test notes.");
        let bytes = found.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, TEST_PAYLOAD);

        // 2. The same manifest, but the file served is not what was signed: the download is refused, and in plain words.
        let base = serve("99.0.0", b"overseer test package, tampered", 2);
        let found = test_updater(&base).check().await.unwrap().unwrap();
        let err = found.download(|_, _| {}, || {}).await.expect_err("a package that fails its signature must be refused");
        assert!(friendly_error(&err).contains("signature check"), "{err}");

        // 3. A release that is not newer than this copy is not offered.
        let base = serve("0.0.1", TEST_PAYLOAD, 1);
        assert!(test_updater(&base).check().await.unwrap().is_none());
    }
}
