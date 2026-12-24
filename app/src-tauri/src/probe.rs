//! The read-only probe: connectivity tests per address, then one fixed script per host. Nothing here
//! changes a machine. It runs no update tool: what a plan or a restart verdict says comes from the daemon's own typed
//! operations, never from this script.

use crate::inventory::Host;
use crate::ssh::{self, Failure, SshError};
use overseer_proto::thermal::{ThermalReading, reading_from_status};
use serde::Serialize;
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::{net::TcpStream, time::timeout};

const LIMIT: Duration = Duration::from_secs(60);
const TCP_LIMIT: Duration = Duration::from_secs(3);

/// Fixed, read-only. `apt-get -s` only simulates; `systemctl list-*`, `ss`, `docker ps` and `virsh list` only
/// read. Sections are separated by `---NAME---` lines.
pub const SCRIPT: &str = r#"LC_ALL=C; export LC_ALL
kv() { printf '%s=%s\n' "$1" "$2"; }
kv hostname "$(hostname 2>/dev/null)"
if [ -r /etc/os-release ]; then . /etc/os-release; kv os "$PRETTY_NAME"; fi
kv kernel "$(uname -r)"
kv newest_kernel "$(ls /boot/vmlinuz-* 2>/dev/null | sed 's#.*/vmlinuz-##' | sort -V | tail -n 1)"
kv uptime_since "$(uptime -s 2>/dev/null)"
kv load "$(cut -d' ' -f1-3 /proc/loadavg)"
kv cores "$(nproc 2>/dev/null)"
if [ -f /var/run/reboot-required ]; then kv reboot_required 1; else kv reboot_required 0; fi
kv reboot_pkgs "$(sort -u /var/run/reboot-required.pkgs 2>/dev/null | tr '\n' ' ')"
INST=$(apt-get -s -o Debug::NoLocking=1 full-upgrade 2>/dev/null | grep '^Inst ' | head -n 500)
if [ -n "$INST" ]; then kv upgradable "$(printf '%s\n' "$INST" | wc -l)"; else kv upgradable 0; fi
kv root_used "$(df -P / | awk 'NR==2{print $5}')"
kv mem_total_mb "$(awk '/MemTotal/{printf "%d",$2/1024}' /proc/meminfo)"
kv mem_avail_mb "$(awk '/MemAvailable/{printf "%d",$2/1024}' /proc/meminfo)"
echo '---DISKS---'; timeout 8 df -P -T -B1 -x tmpfs -x devtmpfs -x squashfs -x overlay -x efivarfs -x ramfs -x nsfs -x fuse.lxcfs -x cifs -x smb3 -x nfs -x nfs4 -x fuse.sshfs -x 9p 2>/dev/null | awk 'NR>1 && $1 !~ /^\/dev\/loop/ && !seen[$1]++ { m=$7; for (i=8;i<=NF;i++) m=m" "$i; if (m !~ /^\/(run|snap|sys|proc|dev|var\/lib\/(docker|snapd|kubelet|containers))/) print $1 "\t" $2 "\t" $3 "\t" $4 "\t" $5 "\t" m }' | head -n 40
echo '---UPDATES---'; [ -n "$INST" ] && printf '%s\n' "$INST"
echo '---SERVICES---'; systemctl list-units --type=service --all --no-legend --plain --no-pager 2>/dev/null | head -n 600
echo '---UNITFILES---'; systemctl list-unit-files --type=service --no-legend --plain --no-pager 2>/dev/null | head -n 900
echo '---TIMERS---'; systemctl list-units --type=timer --all --no-legend --plain --no-pager 2>/dev/null | head -n 100
echo '---PORTS---'; ss -H -lntup 2>/dev/null | head -n 400
echo '---ADDRS---'
ip -o -4 addr show scope global 2>/dev/null | awk '{print $2, $4}' | head -n 40
ip -o -6 addr show scope global 2>/dev/null | awk '{print $2, $4}' | head -n 40
if command -v tailscale >/dev/null 2>&1; then
  tailscale ip 2>/dev/null | awk '{print "tailscale0", $1}' | head -n 4
  tailscale status --json --peers=false 2>/dev/null | grep -m1 -o '"DNSName": *"[^"]*"' | sed 's/.*: *"//; s/"$//; s/\.$//; s/^/tsname /'
fi
if command -v docker >/dev/null 2>&1; then echo '---DOCKER---'; docker ps --format '{{.Names}}|{{.Image}}|{{.Status}}|{{.Ports}}' 2>/dev/null | head -n 200; fi
if command -v virsh >/dev/null 2>&1; then echo '---VIRSH---'; virsh -c qemu:///system list --all 2>/dev/null | head -n 100; fi
# What is busy right now: a count of running program names, the top CPU users and who is logged in.
# `ps` cuts names at 15 characters, so the idle helper Ubuntu keeps running all day (unattended-upgrade-sh...) would look like a real
# update run. Count the helpers by command line and leave them out; they are not work.
IDLE=$(ps -eo args= 2>/dev/null | grep -c '[u]nattended-upgrade-sh')
echo '---PROCS---'; ps -eo comm= 2>/dev/null | sort | uniq -c | sort -rn | awk -v idle="${IDLE:-0}" '{ if ($2 == "unattended-upgr") { $1 -= idle; $2 = "unattended-upgrade" } if ($1 > 0) print }' | head -n 80
echo '---CPU---'; ps -eo pcpu=,comm= --sort=-pcpu 2>/dev/null | head -n 6
echo '---SESSIONS---'; who 2>/dev/null | head -n 20 | while read -r u rest; do case "$u" in ''|*[!0-9]*) ;; *) n=$(getent passwd "$u" 2>/dev/null | cut -d: -f1); [ -n "$n" ] && u=$n ;; esac; echo "$u $rest"; done
# The fan controller's status, read only: one GET of /api/status on this machine's own loopback (its other endpoints change
# fan behaviour and are never called). Nothing is printed for a host that has no fan controller beyond what says so.
FAN=$(systemctl list-unit-files --type=service --no-legend --plain --no-pager 2>/dev/null | awk '$1 ~ /fan-controller\.service$/ { print $1; exit }')
LISTENING=$(ss -H -lnt 2>/dev/null | awk '$4 ~ /:9105$/ { print 1; exit }')
echo '---THERMAL---'
kv now "$(date +%s)"
kv unit "$FAN"
kv listening "${LISTENING:-0}"
if [ -n "$FAN" ] || [ -n "$LISTENING" ]; then
  if command -v curl >/dev/null 2>&1; then
    BODY=$(curl -fsS --max-time 4 http://127.0.0.1:9105/api/status 2>/dev/null | head -c 20000)
  else
    BODY=$(timeout 5 bash -c 'exec 3<>/dev/tcp/127.0.0.1/9105 && printf "GET /api/status HTTP/1.0\r\nHost: localhost\r\n\r\n" >&3 && cat <&3' 2>/dev/null | head -c 20000 | sed '1,/^\r\{0,1\}$/d')
  fi
  if [ -n "$BODY" ]; then kv fetch ok; printf '%s\n' "$BODY"; else kv fetch failed; fi
fi
echo '---END---'
exit 0
"#;

#[derive(Debug, Clone, Serialize, Default)]
pub struct Facts {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub newest_kernel: String,
    pub uptime_since: String,
    pub load: String,
    pub reboot_required: bool,
    pub reboot_pkgs: Vec<String>,
    pub upgradable: Option<u32>,
    pub root_used: String,
    pub mem_total_mb: Option<u32>,
    pub mem_avail_mb: Option<u32>,
    pub cores: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct UpdateItem {
    pub package: String,
    pub old: Option<String>,
    pub new: String,
    pub repo: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ServiceItem {
    pub unit: String,
    pub active: String,
    pub sub: String,
    /// `enabled`, `disabled`, `static`, `masked`, ... from `list-unit-files`; absent for units without a file.
    pub enabled: Option<String>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PortItem {
    pub proto: String,
    pub address: String,
    pub port: u16,
    /// Only visible for processes the probing user may inspect (all of them once the daemon, as root, lists).
    pub process: Option<String>,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ContainerItem {
    pub name: String,
    pub image: String,
    pub status: String,
    pub ports: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VmItem {
    pub name: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProcCount {
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CpuUse {
    pub name: String,
    pub pcpu: f32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Session {
    pub user: String,
    pub tty: String,
    pub since: String,
    pub from: String,
}

/// One mounted filesystem on a real disk (network shares, RAM disks and container layers are left out).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DiskItem {
    pub device: String,
    pub fstype: String,
    pub mount: String,
    pub size_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
    /// As `df` reports it: used / (used + available), rounded up.
    pub percent: u8,
}

/// Tab-separated `device type size used avail mount` lines (bytes). `/` first, then by mount point.
pub fn parse_disks(text: &str) -> Vec<DiskItem> {
    let mut out: Vec<DiskItem> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 6 {
                return None;
            }
            let (size, used, avail): (u64, u64, u64) = (f[2].parse().ok()?, f[3].parse().ok()?, f[4].parse().ok()?);
            let denom = used + avail;
            let percent = if denom == 0 { 0 } else { ((used * 100).div_ceil(denom)).min(100) as u8 };
            Some(DiskItem {
                device: f[0].into(),
                fstype: f[1].into(),
                mount: f[5].trim().into(),
                size_bytes: size,
                used_bytes: used,
                avail_bytes: avail,
                percent,
            })
        })
        .filter(|d| d.size_bytes > 0)
        .collect();
    out.sort_by(|a, b| (a.mount != "/").cmp(&(b.mount != "/")).then_with(|| a.mount.cmp(&b.mount)));
    out
}

/// `uniq -c` lines: `   12 cargo`.
pub fn parse_procs(text: &str) -> Vec<ProcCount> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (n, name) = l.split_once(char::is_whitespace)?;
            Some(ProcCount { name: name.trim().to_string(), count: n.parse().ok()? }).filter(|p| !p.name.is_empty())
        })
        .collect()
}

/// `ps -o pcpu=,comm=` lines: ` 98.2 cargo`.
pub fn parse_cpu(text: &str) -> Vec<CpuUse> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (c, name) = l.split_once(char::is_whitespace)?;
            Some(CpuUse { name: name.trim().to_string(), pcpu: c.parse().ok()? }).filter(|p| !p.name.is_empty())
        })
        .collect()
}

/// `who` lines: `alice pts/0 2026-11-30 17:09 (192.168.1.5)`.
pub fn parse_sessions(text: &str) -> Vec<Session> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (user, tty) = (it.next()?, it.next()?);
            let rest: Vec<&str> = it.collect();
            let from = rest
                .last()
                .filter(|t| t.starts_with('('))
                .map(|t| t.trim_matches(|c| c == '(' || c == ')').to_string())
                .unwrap_or_default();
            let since = rest.iter().take_while(|t| !t.starts_with('(')).copied().collect::<Vec<_>>().join(" ");
            Some(Session { user: user.into(), tty: tty.into(), since, from })
        })
        .collect()
}

/// An address the server reports for itself (and so a candidate to add to its connection settings).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OwnAddress {
    pub addr: String,
    /// The network interface, or `tailscale`.
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AddressTest {
    pub addr: String,
    pub label: String,
    pub enabled: bool,
    pub reachable: bool,
    pub ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStatus {
    pub id: String,
    pub ok: bool,
    pub error: Option<String>,
    pub error_kind: Option<Failure>,
    pub via: Option<String>,
    pub tests: Vec<AddressTest>,
    pub facts: Option<Facts>,
    pub updates: Vec<UpdateItem>,
    pub services: Vec<ServiceItem>,
    pub timers: Vec<ServiceItem>,
    pub ports: Vec<PortItem>,
    pub containers: Vec<ContainerItem>,
    pub vms: Vec<VmItem>,
    /// Addresses the server reports for itself, not counting container and VM bridges.
    pub own_addresses: Vec<OwnAddress>,
    /// Running program names with how many of each (`ps`), busiest first.
    /// Every mounted local disk, the root filesystem first.
    pub disks: Vec<DiskItem>,
    pub procs: Vec<ProcCount>,
    /// The programs using the most CPU right now (percent of one core).
    pub busy_cpu: Vec<CpuUse>,
    /// People logged in at a terminal or over SSH with a terminal (`who`).
    pub sessions: Vec<Session>,
    /// The fan controller's status (read-only). `None` only when the probe did not report it at all.
    pub thermal: Option<ThermalReading>,
    pub checked_at: u64,
}

#[derive(Debug, Default)]
pub struct Parsed {
    pub facts: Facts,
    pub updates: Vec<UpdateItem>,
    pub services: Vec<ServiceItem>,
    pub timers: Vec<ServiceItem>,
    pub ports: Vec<PortItem>,
    pub containers: Vec<ContainerItem>,
    pub vms: Vec<VmItem>,
    pub own_addresses: Vec<OwnAddress>,
    pub disks: Vec<DiskItem>,
    pub procs: Vec<ProcCount>,
    pub busy_cpu: Vec<CpuUse>,
    pub sessions: Vec<Session>,
    pub thermal: Option<ThermalReading>,
}

fn endpoint(addr: &str, port: u16) -> String {
    if addr.contains(':') { format!("[{addr}]:{port}") } else { format!("{addr}:{port}") }
}

async fn test_one(addr: String, label: String, enabled: bool, port: u16) -> AddressTest {
    let start = Instant::now();
    let reachable = matches!(timeout(TCP_LIMIT, TcpStream::connect(endpoint(&addr, port))).await, Ok(Ok(_)));
    let ms = reachable.then(|| start.elapsed().as_millis() as u64);
    AddressTest { addr, label, enabled, reachable, ms }
}

pub(crate) async fn test_addresses(host: &Host) -> Vec<AddressTest> {
    let tasks: Vec<_> =
        host.addresses.iter().map(|a| tokio::spawn(test_one(a.addr.clone(), a.label.clone(), a.enabled, host.port))).collect();
    let mut out = Vec::new();
    for (task, a) in tasks.into_iter().zip(&host.addresses) {
        out.push(task.await.unwrap_or(AddressTest {
            addr: a.addr.clone(),
            label: a.label.clone(),
            enabled: a.enabled,
            reachable: false,
            ms: None,
        }));
    }
    out
}

async fn run_remote_any(host: &Host, tests: &[AddressTest]) -> Result<(String, String), SshError> {
    if host.keys.is_empty() {
        return Err(SshError::new(Failure::AuthFailed, "no SSH key was found for this host"));
    }
    let mut last = SshError::new(Failure::Unreachable, "no address answered on the SSH port");
    for test in tests.iter().filter(|t| t.reachable && t.enabled) {
        for key in &host.keys {
            match ssh::run_remote(&host.user, &test.addr, host.port, key, SCRIPT, LIMIT).await {
                Ok(out) => return Ok((test.addr.clone(), out)),
                Err(e) => {
                    let try_next_key = e.kind == Failure::AuthFailed;
                    last = e;
                    if !try_next_key {
                        break;
                    }
                }
            }
        }
    }
    Err(last)
}

/// Split the probe output into its `---NAME---` sections. Lines before the first marker are the facts.
fn sections(output: &str) -> (String, HashMap<String, String>) {
    let mut head = String::new();
    let mut map: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    for line in output.lines() {
        // A marker is `---NAME---` with NAME in capitals. A bare rule of dashes (virsh prints one) is output.
        let marker = line
            .strip_prefix("---")
            .and_then(|r| r.strip_suffix("---"))
            .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_uppercase()));
        if let Some(name) = marker {
            if name != "END" {
                current = Some(name.to_string());
                map.entry(name.to_string()).or_default();
            } else {
                current = None;
            }
            continue;
        }
        match &current {
            Some(name) => {
                let s = map.get_mut(name).expect("inserted at the marker");
                s.push_str(line);
                s.push('\n');
            }
            None => {
                head.push_str(line);
                head.push('\n');
            }
        }
    }
    (head, map)
}

/// `Inst name [old] (new repo [arch])` or, for a new package, `Inst name (new repo [arch])`.
pub fn parse_updates(text: &str) -> Vec<UpdateItem> {
    text.lines()
        .filter_map(|l| l.strip_prefix("Inst "))
        .filter_map(|rest| {
            let (package, rest) = rest.split_once(' ')?;
            let (old, rest) = match rest.strip_prefix('[') {
                Some(r) => {
                    let (v, after) = r.split_once("] ")?;
                    (Some(v.to_string()), after)
                }
                None => (None, rest),
            };
            let inner = rest.strip_prefix('(')?.trim_end_matches(')');
            let (new, repo) = inner.split_once(' ').unwrap_or((inner, ""));
            let repo = repo.rsplit_once(" [").map(|(r, _)| r).unwrap_or(repo);
            Some(UpdateItem { package: package.to_string(), old, new: new.to_string(), repo: repo.to_string() })
        })
        .collect()
}

/// `UNIT LOAD ACTIVE SUB DESCRIPTION...` from `systemctl list-units --plain --no-legend`.
pub fn parse_units(units: &str, unit_files: &str) -> Vec<ServiceItem> {
    let enabled: HashMap<&str, &str> = unit_files
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?, f.next()?))
        })
        .collect();
    units
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let unit = f.next()?;
            let _load = f.next()?;
            let active = f.next()?;
            let sub = f.next()?;
            let description = f.collect::<Vec<_>>().join(" ");
            Some(ServiceItem {
                unit: unit.to_string(),
                active: active.to_string(),
                sub: sub.to_string(),
                enabled: enabled.get(unit).map(|s| s.to_string()),
                description,
            })
        })
        .collect()
}

/// `ss -H -lntup`: `Netid State Recv-Q Send-Q Local Peer [users:(("name",pid=N,fd=M))]`.
pub fn parse_ports(text: &str) -> Vec<PortItem> {
    let mut out: Vec<PortItem> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 {
                return None;
            }
            let (addr, port) = f[4].rsplit_once(':')?;
            let port: u16 = port.parse().ok()?;
            let address = addr.trim_start_matches('[').trim_end_matches(']').split('%').next().unwrap_or("").to_string();
            let tail = f[6..].join(" ");
            let process = tail.split("((\"").nth(1).and_then(|r| r.split('"').next()).map(String::from);
            let pid = tail.split("pid=").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|p| p.parse().ok());
            Some(PortItem { proto: f[0].to_string(), address, port, process, pid })
        })
        .collect();
    out.sort_by(|a, b| a.port.cmp(&b.port).then_with(|| a.proto.cmp(&b.proto)).then_with(|| a.address.cmp(&b.address)));
    out.dedup();
    out
}

/// `iface 192.168.1.20/24` lines, plus `tailscale0 100.x` and `tsname host.tailnet.ts.net`. Bridges for containers
/// and VMs are not addresses anyone connects to, so they are dropped.
pub fn parse_own_addresses(text: &str) -> Vec<OwnAddress> {
    let skip = |i: &str| {
        i == "lo"
            || i.starts_with("docker")
            || i.starts_with("br-")
            || i.starts_with("veth")
            || i.starts_with("virbr")
            || i.starts_with("cni")
            || i.starts_with("flannel")
    };
    let mut out: Vec<OwnAddress> = Vec::new();
    for l in text.lines() {
        let mut f = l.split_whitespace();
        let (Some(first), Some(second)) = (f.next(), f.next()) else { continue };
        let (addr, label) = if first == "tsname" {
            (second.to_string(), "tailscale name".to_string())
        } else if first.starts_with("tailscale") {
            (second.to_string(), "tailscale".to_string())
        } else if skip(first) {
            continue;
        } else {
            (second.split('/').next().unwrap_or("").to_string(), first.to_string())
        };
        if !crate::inventory::valid_addr(&addr) || out.iter().any(|a| a.addr == addr) {
            continue;
        }
        out.push(OwnAddress { addr, label });
    }
    out
}

pub fn parse_containers(text: &str) -> Vec<ContainerItem> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, '|');
            Some(ContainerItem {
                name: f.next()?.to_string(),
                image: f.next()?.to_string(),
                status: f.next()?.to_string(),
                ports: f.next().unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// `virsh list --all`: a header, a rule, then ` Id   Name   State` rows (`-` for guests that are off).
pub fn parse_vms(text: &str) -> Vec<VmItem> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with("Id") && !l.trim_start().starts_with("---"))
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let _id = f.next()?;
            let name = f.next()?;
            let state = f.collect::<Vec<_>>().join(" ");
            (!state.is_empty()).then(|| VmItem { name: name.to_string(), state })
        })
        .collect()
}

pub fn parse(output: &str) -> Parsed {
    let (head, map) = sections(output);
    let mut f = Facts::default();
    for line in head.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        match k {
            "hostname" => f.hostname = v.into(),
            "os" => f.os = v.into(),
            "kernel" => f.kernel = v.into(),
            "newest_kernel" => f.newest_kernel = v.into(),
            "uptime_since" => f.uptime_since = v.into(),
            "load" => f.load = v.into(),
            "reboot_required" => f.reboot_required = v == "1",
            "reboot_pkgs" => f.reboot_pkgs = v.split_whitespace().map(String::from).collect(),
            "upgradable" => f.upgradable = v.parse().ok(),
            "root_used" => f.root_used = v.into(),
            "mem_total_mb" => f.mem_total_mb = v.parse().ok(),
            "mem_avail_mb" => f.mem_avail_mb = v.parse().ok(),
            "cores" => f.cores = v.parse().ok(),
            _ => {}
        }
    }
    let get = |k: &str| map.get(k).map(String::as_str).unwrap_or("");
    Parsed {
        facts: f,
        updates: parse_updates(get("UPDATES")),
        services: parse_units(get("SERVICES"), get("UNITFILES")),
        timers: parse_units(get("TIMERS"), ""),
        ports: parse_ports(get("PORTS")),
        containers: parse_containers(get("DOCKER")),
        vms: parse_vms(get("VIRSH")),
        own_addresses: parse_own_addresses(get("ADDRS")),
        disks: parse_disks(get("DISKS")),
        procs: parse_procs(get("PROCS")),
        busy_cpu: parse_cpu(get("CPU")),
        sessions: parse_sessions(get("SESSIONS")),
        thermal: parse_thermal(map.get("THERMAL").map(String::as_str)),
    }
}

/// The `THERMAL` section: `now=` (the host's clock, so a skewed laptop clock cannot make a reading look old), `unit=`,
/// `listening=`, `fetch=ok|failed`, then the status JSON. A host with no fan-controller unit and nothing listening on its
/// port has no controller, which is not a fault.
pub fn parse_thermal(section: Option<&str>) -> Option<ThermalReading> {
    let text = section?;
    let (mut now, mut unit, mut listening, mut fetch) = (None, "", false, "");
    let mut body = String::new();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("now=") {
            now = v.trim().parse::<i64>().ok();
        } else if let Some(v) = line.strip_prefix("unit=") {
            unit = v.trim();
        } else if let Some(v) = line.strip_prefix("listening=") {
            listening = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("fetch=") {
            fetch = v.trim();
        } else {
            body.push_str(line);
            body.push('\n');
        }
    }
    if unit.is_empty() && !listening {
        return Some(ThermalReading::not_installed());
    }
    match (fetch, now) {
        ("ok", Some(now)) => Some(reading_from_status(&body, now)),
        ("ok", None) => Some(ThermalReading::down("the host did not report its clock, so the reading's age is unknown")),
        _ => Some(ThermalReading::down("its status API on port 9105 did not answer")),
    }
}

pub async fn probe_host(host: &Host) -> HostStatus {
    let tests = if host.local { Vec::new() } else { test_addresses(host).await };
    let result = if host.local {
        ssh::run_local(SCRIPT, LIMIT).await.map(|o| ("this device".to_string(), o))
    } else {
        run_remote_any(host, &tests).await
    };
    let checked_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    match result {
        Ok((via, out)) => {
            let p = parse(&out);
            HostStatus {
                id: host.id.clone(),
                ok: true,
                error: None,
                error_kind: None,
                via: Some(via),
                tests,
                facts: Some(p.facts),
                updates: p.updates,
                services: p.services,
                timers: p.timers,
                ports: p.ports,
                containers: p.containers,
                vms: p.vms,
                own_addresses: p.own_addresses,
                disks: p.disks,
                procs: p.procs,
                busy_cpu: p.busy_cpu,
                sessions: p.sessions,
                thermal: p.thermal,
                checked_at,
            }
        }
        Err(e) => HostStatus {
            id: host.id.clone(),
            ok: false,
            error: Some(e.message),
            error_kind: Some(e.kind),
            via: None,
            tests,
            facts: None,
            updates: vec![],
            services: vec![],
            timers: vec![],
            ports: vec![],
            containers: vec![],
            vms: vec![],
            own_addresses: vec![],
            disks: vec![],
            procs: vec![],
            busy_cpu: vec![],
            sessions: vec![],
            thermal: None,
            checked_at,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "hostname=spare\nos=Ubuntu 26.04.1 LTS\nkernel=7.0.0-44-generic\nnewest_kernel=7.0.0-44-generic\nuptime_since=2026-11-27 21:25:00\nload=0.08 0.05 0.01\nreboot_required=0\nreboot_pkgs=\nupgradable=3\nroot_used=1%\nmem_total_mb=64000\nmem_avail_mb=60000\n---UPDATES---\n---SERVICES---\n---END---\n";

    // Trimmed from real output captured on the lab hosts.
    const UNITS: &str = "accounts-daemon.service                               loaded    active   running Accounts Service\nalsa-restore.service                                  loaded    active   exited  Save/Restore Sound Card State\nanacron.service                                       loaded    inactive dead    Run anacron jobs\napport-autoreport.service                             loaded    failed   failed  Process error reports when automatic reporting is enabled\n";
    const UNIT_FILES: &str = "accounts-daemon.service                        enabled         enabled\nalsa-restore.service                           static          -\nanacron.service                                disabled        enabled\n";
    const SS: &str = "udp UNCONN 0      0         127.0.0.54:53   0.0.0.0:*\nudp UNCONN 0      0      127.0.0.53%lo:53   0.0.0.0:*\nudp UNCONN 0      0               [::]:5353    [::]:*\ntcp LISTEN 0      4096      127.0.0.54:53   0.0.0.0:*\ntcp LISTEN 0      128         0.0.0.0:22   0.0.0.0:*    users:((\"sshd\",pid=1042,fd=3))\ntcp LISTEN 0      4096           [::]:9105      [::]:*    users:((\"fan-controller\",pid=2200,fd=7))\n";
    const INST: &str = "Inst docker-ce-cli [5:29.10.0-1~ubuntu.26.04~resolute] (5:29.10.1-1~ubuntu.26.04~resolute Docker CE:resolute [amd64])\nInst google-chrome-stable [158.0.8127.36-1] (158.0.8127.88-1 Google:1.0/stable [amd64])\nInst linux-image-7.0.0-45-generic (7.0.0-45.45 Ubuntu:26.04/resolute-updates [amd64])\n";
    const VIRSH: &str = " Id   Name               State\n-----------------------------------\n 1    win-guest          running\n 21   macOS              running\n -    ci-base   shut off\n";
    const DOCKER: &str = "network-supervisor|server-manager-network-supervisor:1|Up 7 days (healthy)|\nqdrant-cpu|qdrant/qdrant:latest|Up 9 days (healthy)|100.64.0.20:6333-6334->6333-6334/tcp, 127.0.0.1:6333-6334->6333-6334/tcp\n";

    #[test]
    fn every_local_disk_is_read_with_the_root_first() {
        let d = parse_disks(
            "/dev/sdb1\text4\t2000000000000\t1000000000000\t1000000000000\t/srv/vmstore\n/dev/sda2\text4\t1005867986944\t866797072384\t87900143616\t/\n/dev/sda1\tvfat\t1124995072\t60784640\t1064210432\t/boot/efi\nbad line\n",
        );
        assert_eq!(d.iter().map(|x| x.mount.as_str()).collect::<Vec<_>>(), ["/", "/boot/efi", "/srv/vmstore"]);
        assert_eq!(d[0].percent, 91);
        assert_eq!(d[2].percent, 50);
        assert!(parse_disks("").is_empty());
    }

    #[test]
    fn parses_facts_and_both_json_documents() {
        let p = parse(SAMPLE);
        assert_eq!(p.facts.hostname, "spare");
        assert_eq!(p.facts.kernel, "7.0.0-44-generic");
        assert!(!p.facts.reboot_required);
        assert_eq!(p.facts.upgradable, Some(3));
        assert_eq!(p.facts.mem_total_mb, Some(64000));
    }

    #[test]
    fn a_host_reports_facts_only_and_no_update_tool_output() {
        let p = parse("hostname=fileserver\nkernel=7.0.0-43-generic\nreboot_required=1\nreboot_pkgs=libc6 linux-base \n---END---\n");
        assert!(p.facts.reboot_required);
        assert_eq!(p.facts.reboot_pkgs, vec!["libc6", "linux-base"]);
    }

    #[test]
    fn updates_are_parsed_with_old_new_and_repo() {
        let u = parse_updates(INST);
        assert_eq!(u.len(), 3);
        assert_eq!(
            u[0],
            UpdateItem {
                package: "docker-ce-cli".into(),
                old: Some("5:29.10.0-1~ubuntu.26.04~resolute".into()),
                new: "5:29.10.1-1~ubuntu.26.04~resolute".into(),
                repo: "Docker CE:resolute".into()
            }
        );
        assert_eq!(u[1].repo, "Google:1.0/stable");
        assert_eq!((u[2].old.clone(), u[2].new.as_str()), (None, "7.0.0-45.45"));
    }

    #[test]
    fn services_carry_state_and_enablement() {
        let s = parse_units(UNITS, UNIT_FILES);
        assert_eq!(s.len(), 4);
        assert_eq!(
            (s[0].unit.as_str(), s[0].active.as_str(), s[0].sub.as_str(), s[0].enabled.as_deref()),
            ("accounts-daemon.service", "active", "running", Some("enabled"))
        );
        assert_eq!(s[1].enabled.as_deref(), Some("static"));
        assert_eq!(s[2].enabled.as_deref(), Some("disabled"));
        assert_eq!((s[3].active.as_str(), s[3].enabled.clone()), ("failed", None));
        assert!(s[3].description.starts_with("Process error reports"));
    }

    #[test]
    fn ports_handle_ipv6_interface_suffixes_and_process_names() {
        let p = parse_ports(SS);
        let ssh = p.iter().find(|x| x.port == 22).unwrap();
        assert_eq!(
            (ssh.proto.as_str(), ssh.address.as_str(), ssh.process.as_deref(), ssh.pid),
            ("tcp", "0.0.0.0", Some("sshd"), Some(1042))
        );
        assert!(p.iter().any(|x| x.port == 53 && x.address == "127.0.0.53"), "%lo suffix removed");
        assert!(p.iter().any(|x| x.port == 5353 && x.address == "::"), "brackets removed");
        let fan = p.iter().find(|x| x.port == 9105).unwrap();
        assert_eq!(fan.process.as_deref(), Some("fan-controller"));
        assert!(p.windows(2).all(|w| w[0].port <= w[1].port), "sorted by port");
        assert!(p.iter().find(|x| x.port == 5353).unwrap().process.is_none());
    }

    #[test]
    fn a_servers_own_addresses_skip_container_bridges_and_include_tailscale() {
        let text = "eth1 192.168.68.20/24\nbond0 192.168.1.20/24\ndocker0 172.17.0.1/16\nbr-1a2b 172.20.0.1/16\nvirbr0 192.168.122.1/24\nenp1 2001:db8::5/64\ntailscale0 100.64.0.20\ntailscale0 fd7a:115c::1\ntsname builder.tail1234.ts.net\nbond0 192.168.1.20/24\n";
        let a = parse_own_addresses(text);
        let pairs: Vec<(&str, &str)> = a.iter().map(|x| (x.addr.as_str(), x.label.as_str())).collect();
        assert_eq!(
            pairs,
            vec![
                ("192.168.68.20", "eth1"),
                ("192.168.1.20", "bond0"),
                ("2001:db8::5", "enp1"),
                ("100.64.0.20", "tailscale"),
                ("fd7a:115c::1", "tailscale"),
                ("builder.tail1234.ts.net", "tailscale name")
            ]
        );
        assert!(parse_own_addresses("garbage\n\n").is_empty());
    }

    #[test]
    fn containers_and_vms_are_parsed() {
        let c = parse_containers(DOCKER);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].name.as_str(), c[0].ports.as_str()), ("network-supervisor", ""));
        assert!(c[1].ports.contains("6333"));
        let v = parse_vms(VIRSH);
        assert_eq!(
            v,
            vec![
                VmItem { name: "win-guest".into(), state: "running".into() },
                VmItem { name: "macOS".into(), state: "running".into() },
                VmItem { name: "ci-base".into(), state: "shut off".into() }
            ]
        );
    }

    #[test]
    fn sections_split_cleanly_and_end_marker_closes_the_last_one() {
        let (head, map) = sections("a=1\n---PORTS---\nx\ny\n---VIRSH---\nz\n---END---\nignored=1\n");
        assert_eq!(head, "a=1\nignored=1\n");
        assert_eq!(map["PORTS"], "x\ny\n");
        assert_eq!(map["VIRSH"], "z\n");
    }

    #[test]
    fn a_rule_of_dashes_in_virsh_output_is_not_a_section_marker() {
        let out = format!("hostname=builder\n---VIRSH---\n{VIRSH}---END---\n");
        let p = parse(&out);
        assert_eq!(p.vms.len(), 3, "the guests under virsh's rule line must be kept: {:?}", p.vms);
        assert_eq!(p.vms[0].name, "win-guest");
    }

    #[test]
    fn the_probe_script_changes_nothing() {
        // Guard against someone adding a mutating command to the fixed script.
        for banned in [
            "rm ",
            "apt-get install",
            "apt-get -y",
            "systemctl start",
            "systemctl stop",
            "systemctl restart",
            "systemctl enable",
            "systemctl disable",
            "systemctl mask",
            "shutdown",
            "poweroff",
            "tee ",
            "mv ",
            "--yes",
            "--restart reboot",
            "update-clean",
            "sudo",
            "dpkg -i",
            "kill ",
            "chmod",
            "chown",
            "docker stop",
            "docker rm",
            "docker run",
            "virsh shutdown",
            "virsh destroy",
            "virsh start",
        ] {
            assert!(!SCRIPT.contains(banned), "probe script contains {banned:?}");
        }
        assert!(
            SCRIPT.contains("apt-get -s") && SCRIPT.contains("systemctl list-units") && SCRIPT.contains("virsh -c qemu:///system list")
        );
    }

    #[test]
    fn the_probe_reads_the_fan_controller_with_one_get_and_never_posts() {
        assert!(SCRIPT.contains("/api/status") && SCRIPT.contains("---THERMAL---"));
        for banned in ["POST", "-X ", "--data", "/api/once", "/api/preset", "/api/restore-safe", "racadm", "ipmitool"] {
            assert!(!SCRIPT.contains(banned), "probe script contains {banned:?}");
        }
    }

    #[test]
    fn the_thermal_section_distinguishes_no_controller_from_a_dead_one() {
        use overseer_proto::thermal::ThermalState as S;
        let state = |t: &str| parse_thermal(Some(t)).map(|r| r.state);
        assert_eq!(state("now=1784810040\nunit=\nlistening=0\n"), Some(S::NotInstalled));
        assert_eq!(state("now=1784810040\nunit=x-fan-controller.service\nlistening=0\nfetch=failed\n"), Some(S::Down));
        assert_eq!(state("now=1784810040\nunit=\nlistening=1\nfetch=failed\n"), Some(S::Down));
        assert_eq!(parse_thermal(None), None);
        let ok = "now=1784810040\nunit=x-fan-controller.service\nlistening=1\nfetch=ok\n{\n  \"timestamp\": \"2026-07-23T06:34:00-06:00\",\n  \"mode\": \"critical\",\n  \"tier\": \"floor45\",\n  \"racadm_supported\": false,\n  \"metrics\": {\"cpu_c\": 90, \"cpus\": [], \"inlet_c\": 30, \"fans\": []}\n}\n";
        let r = parse_thermal(Some(ok)).unwrap();
        assert_eq!((r.state, r.racadm_supported, r.hottest.cpu_c), (S::Alarm, Some(false), Some(90)));
        // the host's own clock decides staleness: a reading 10 minutes before the host's now is stale
        let late = ok.replace("now=1784810040", "now=1784810640");
        assert_eq!(parse_thermal(Some(&late)).unwrap().state, S::Stale);
        // and a full probe carries it through
        let p = parse("hostname=x\n---THERMAL---\nnow=1\nunit=\nlistening=0\n---END---\n");
        assert_eq!(p.thermal.map(|t| t.state), Some(S::NotInstalled));
        assert!(parse("hostname=x\n---END---\n").thermal.is_none());
    }

    #[test]
    fn the_busy_sections_are_read_back() {
        let procs = parse_procs("     12 cargo\n      3 rustc\n      1 Runner.Worker\n");
        assert_eq!(procs[0], ProcCount { name: "cargo".into(), count: 12 });
        assert_eq!(procs.len(), 3);
        assert_eq!(parse_procs("garbage\n\n").len(), 0);
        let cpu = parse_cpu(" 98.2 cargo\n  0.3 sshd\n");
        assert_eq!(cpu[0], CpuUse { name: "cargo".into(), pcpu: 98.2 });
        let who = parse_sessions("alice    pts/0        2026-11-30 17:09 (192.168.1.5)\nroot     tty1         2026-11-29 08:00\n");
        assert_eq!(
            who[0],
            Session { user: "alice".into(), tty: "pts/0".into(), since: "2026-11-30 17:09".into(), from: "192.168.1.5".into() }
        );
        assert_eq!(who[1].from, "");
        let p = parse(
            "cores=12\n---PROCS---\n   2 make\n---CPU---\n 50.0 make\n---SESSIONS---\nme pts/1 2026-11-30 10:00 (10.0.0.2)\n---END---\n",
        );
        assert_eq!(p.facts.cores, Some(12));
        assert_eq!((p.procs.len(), p.busy_cpu.len(), p.sessions.len()), (1, 1, 1));
    }

    #[test]
    fn ipv6_endpoints_are_bracketed() {
        assert_eq!(endpoint("10.0.0.1", 22), "10.0.0.1:22");
        assert_eq!(endpoint("fe80::1", 2222), "[fe80::1]:2222");
    }

    /// Manual check against the real fleet (read-only): `cargo test --lib -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn probes_the_real_fleet() {
        let fleet = crate::inventory::load();
        println!("inventory: {:?} warning: {:?}", fleet.inventory_path, fleet.warning);
        for host in fleet.hosts {
            let s = probe_host(&host).await;
            match &s.facts {
                Some(f) => println!(
                    "{:<12} OK | kernel {} | updates {} listed of {:?} | services {} ({} failed) | ports {} | containers {} | vms {} | own addresses {:?}",
                    host.id,
                    f.kernel,
                    s.updates.len(),
                    f.upgradable,
                    s.services.len(),
                    s.services.iter().filter(|x| x.active == "failed").count(),
                    s.ports.len(),
                    s.containers.len(),
                    s.vms.len(),
                    s.own_addresses.iter().map(|a| format!("{}={}", a.label, a.addr)).collect::<Vec<_>>()
                ),
                None => println!("{:<12} FAIL {:?}: {:?}", host.id, s.error_kind, s.error),
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn probes_this_device_without_ssh() {
        let host = crate::inventory::load().hosts.into_iter().find(|h| h.local).unwrap();
        let status = probe_host(&host).await;
        assert!(status.ok, "{:?}", status.error);
        assert!(!status.facts.unwrap().kernel.is_empty());
        assert!(!status.services.is_empty(), "a systemd host has services");
        assert!(!status.ports.is_empty(), "a normal host listens on something");
    }
}
