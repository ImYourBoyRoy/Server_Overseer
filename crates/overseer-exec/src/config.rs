use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    /// The executor's own socket.
    pub socket: PathBuf,
    /// Job records and logs. Root only.
    pub state_dir: PathBuf,
    pub apt_get: PathBuf,
    pub systemctl: PathBuf,
    pub dpkg: PathBuf,
    /// `journalctl`, which the unit journal read runs with fixed arguments.
    pub journalctl: PathBuf,
    /// `apt-mark`, which holds and releases the applications a device locks.
    pub apt_mark: PathBuf,
    /// The fleet policy file whose managed block holds this device's update settings.
    pub policy_file: PathBuf,
    /// Read-only tools for the busy check, and the ones the typed tasks use.
    pub ps: PathBuf,
    pub who: PathBuf,
    pub virsh: PathBuf,
    pub docker: PathBuf,
    pub sh: PathBuf,
    /// Hooks a person installed (root-owned executables). The protocol can name one, never create one.
    pub hooks_dir: PathBuf,
    /// The only uid a hook (and its directory) may belong to.
    pub hook_uid: u32,
    /// Changes at every boot; how the executor knows a reboot really happened.
    pub boot_id_path: PathBuf,
    /// This machine's own host name; a shutdown request must name it.
    pub hostname_path: PathBuf,
    /// Seconds in a "minute" of a task's time limit (60 in production; tests shrink it).
    pub minute_secs: u64,
    /// How often a wait-until-idle task looks again, and how often a VM shutdown checks.
    pub poll: Duration,
    /// `/proc`, read (never through a command) to find which unit listens on a reserved port.
    pub proc_dir: PathBuf,
    /// `/proc/uptime`, to turn a unit's monotonic start time into a wall-clock time.
    pub uptime_path: PathBuf,
    /// Where the load average is read (tests point this at nothing so a busy build machine cannot flip a result).
    pub loadavg_path: PathBuf,
    /// `sshd`, which a guarded restart of the ssh units runs as `sshd -t` (a configuration check that changes nothing) first.
    pub sshd: PathBuf,
    /// Seconds the transient rescue timer of a guarded restart waits before it starts the unit again (90 in production).
    pub guard_rescue_secs: u64,
    /// Where administrator unit overrides live (`<unit>.d/overseer.conf` goes under it).
    pub unit_dir: PathBuf,
    /// Only these uids may connect (overseerd's user, and root).
    pub allowed_uids: Vec<u32>,
    /// Group that may traverse to the socket (informational; the uid check is the real guard).
    pub socket_gid: Option<u32>,
    /// The installer's record of which account Overseer runs as (and whether it created it); read for the status only.
    pub account_record: PathBuf,
    /// What changing the daemon's account needs.
    pub account: AccountConfig,
    /// After SIGINT, how long a job gets before SIGTERM. Nothing is ever SIGKILLed.
    pub grace: Duration,
    /// Limit for the read-only engine calls (plan, verdict, version).
    pub probe_timeout: Duration,
    /// Where the time-zone data is read from for schedule previews (a fixed path, never an environment variable).
    /// A directory that is missing or empty makes the bundled copy answer.
    pub zoneinfo_dir: PathBuf,
    /// This machine's own zone name for a schedule's `host` zone; `None` asks the system (`/etc/localtime`).
    pub host_zone: Option<String>,
    /// Time limits of an update-settings change (see [`SettingsLimits`]).
    pub settings_limits: SettingsLimits,
}

/// How long a change of the update settings may take. The daemon gives the whole request `exec_timeout` (600 s by
/// default) and then reports a failure while the executor would still be working, so the executor must finish, undo
/// included, well inside it. A package mark that overruns is asked to stop (SIGINT, then SIGTERM, 10 s each; never
/// SIGKILL), so it may exceed its slice by up to [`crate::run::CAPTURE_GRACE`] twice.
///
/// Production worst case: planning 120 s + marks 270 s + 20 s overrun + undo 120 s + 20 s overrun = 550 s, which leaves
/// 50 s of the 600 s for reading and writing the file. A change that uses the marks budget up is refused and its
/// finished marks are undone; whatever the undo budget could not put back is named in the error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsLimits {
    /// Reading the machine to work out the change (nothing has been touched yet).
    pub plan: Duration,
    /// One `apt-mark` call.
    pub mark: Duration,
    /// All `apt-mark` calls of the change together: three full-length marks, so any number of quick ones fit.
    pub marks_total: Duration,
    /// All the calls that put marks back after a failure, a separate reserve so a spent forward budget can still undo.
    pub undo_total: Duration,
}

impl SettingsLimits {
    pub const fn production() -> Self {
        Self {
            plan: Duration::from_secs(120),
            mark: Duration::from_secs(90),
            marks_total: Duration::from_secs(270),
            undo_total: Duration::from_secs(120),
        }
    }
}

/// The tools and places the account change uses. A person asks for a new account by name; these are the only programs it runs.
#[derive(Clone, Debug)]
pub struct AccountConfig {
    pub useradd: PathBuf,
    pub groupadd: PathBuf,
    pub groupdel: PathBuf,
    pub systemd_run: PathBuf,
    /// Where the installer keeps `overseerd.service.in` and `overseer-exec.service.in`.
    pub template_dir: PathBuf,
    /// The daemon's socket: it must exist again after a switch for the change to count as working.
    pub daemon_socket: PathBuf,
    /// How long after the reply the services restart.
    pub restart_delay: Duration,
    /// How long the new daemon has to come back before the change is undone.
    pub verify_within: Duration,
    /// How often that is checked.
    pub verify_poll: Duration,
}

impl AccountConfig {
    pub fn production() -> Self {
        Self {
            useradd: PathBuf::from("/usr/sbin/useradd"),
            groupadd: PathBuf::from("/usr/sbin/groupadd"),
            groupdel: PathBuf::from("/usr/sbin/groupdel"),
            systemd_run: PathBuf::from("/usr/bin/systemd-run"),
            template_dir: PathBuf::from("/usr/local/lib/overseer"),
            daemon_socket: PathBuf::from("/run/overseerd/overseerd.sock"),
            restart_delay: Duration::from_secs(3),
            verify_within: Duration::from_secs(90),
            verify_poll: Duration::from_secs(2),
        }
    }
}

impl Config {
    pub fn production(allowed_uids: Vec<u32>, socket_gid: Option<u32>) -> Self {
        Self {
            socket: PathBuf::from("/run/overseer/exec.sock"),
            state_dir: PathBuf::from("/var/lib/overseer"),
            apt_get: PathBuf::from("/usr/bin/apt-get"),
            systemctl: PathBuf::from("/usr/bin/systemctl"),
            dpkg: PathBuf::from("/usr/bin/dpkg"),
            journalctl: PathBuf::from("/usr/bin/journalctl"),
            apt_mark: PathBuf::from("/usr/bin/apt-mark"),
            policy_file: PathBuf::from(overseer_engine::policy::SYSTEM_POLICY),
            ps: PathBuf::from("/usr/bin/ps"),
            who: PathBuf::from("/usr/bin/who"),
            virsh: PathBuf::from("/usr/bin/virsh"),
            docker: PathBuf::from("/usr/bin/docker"),
            sh: PathBuf::from("/bin/sh"),
            hooks_dir: PathBuf::from("/etc/overseer/hooks"),
            hook_uid: 0,
            boot_id_path: PathBuf::from("/proc/sys/kernel/random/boot_id"),
            hostname_path: PathBuf::from("/proc/sys/kernel/hostname"),
            minute_secs: 60,
            poll: Duration::from_secs(15),
            proc_dir: PathBuf::from("/proc"),
            uptime_path: PathBuf::from("/proc/uptime"),
            loadavg_path: PathBuf::from("/proc/loadavg"),
            sshd: PathBuf::from("/usr/sbin/sshd"),
            guard_rescue_secs: overseer_proto::services::GUARD_RESCUE_SECS,
            unit_dir: PathBuf::from("/etc/systemd/system"),
            allowed_uids,
            socket_gid,
            account_record: PathBuf::from(crate::account::INSTALL_RECORD),
            account: AccountConfig::production(),
            grace: Duration::from_secs(120),
            probe_timeout: Duration::from_secs(180),
            zoneinfo_dir: PathBuf::from("/usr/share/zoneinfo"),
            host_zone: None,
            settings_limits: SettingsLimits::production(),
        }
    }
}
