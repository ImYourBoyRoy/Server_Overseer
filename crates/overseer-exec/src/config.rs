use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    /// The executor's own socket.
    pub socket: PathBuf,
    /// Job records and logs. Root only.
    pub state_dir: PathBuf,
    /// The update engine (`update-clean`).
    pub engine: PathBuf,
    pub apt_get: PathBuf,
    pub systemctl: PathBuf,
    pub dpkg: PathBuf,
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
    /// Where the load average is read (tests point this at nothing so a busy build machine cannot flip a result).
    pub loadavg_path: PathBuf,
    /// Where administrator unit overrides live (`<unit>.d/overseer.conf` goes under it).
    pub unit_dir: PathBuf,
    /// Only these uids may connect (overseerd's user, and root).
    pub allowed_uids: Vec<u32>,
    /// Group that may traverse to the socket (informational; the uid check is the real guard).
    pub socket_gid: Option<u32>,
    /// After SIGINT, how long a job gets before SIGTERM. Nothing is ever SIGKILLed.
    pub grace: Duration,
    /// Limit for the read-only engine calls (plan, verdict, version).
    pub probe_timeout: Duration,
}

impl Config {
    pub fn production(allowed_uids: Vec<u32>, socket_gid: Option<u32>) -> Self {
        Self {
            socket: PathBuf::from("/run/overseer/exec.sock"),
            state_dir: PathBuf::from("/var/lib/overseer"),
            engine: PathBuf::from("/usr/local/bin/update-clean"),
            apt_get: PathBuf::from("/usr/bin/apt-get"),
            systemctl: PathBuf::from("/usr/bin/systemctl"),
            dpkg: PathBuf::from("/usr/bin/dpkg"),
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
            loadavg_path: PathBuf::from("/proc/loadavg"),
            unit_dir: PathBuf::from("/etc/systemd/system"),
            allowed_uids,
            socket_gid,
            grace: Duration::from_secs(120),
            probe_timeout: Duration::from_secs(180),
        }
    }
}
