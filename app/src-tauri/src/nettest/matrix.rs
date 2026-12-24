//! The server-to-server reachability matrix: from each chosen server, try a TCP connect to every address and port
//! of every other chosen server, and say what happened. The app SSHes into the source and runs one fixed script
//! there; the targets are written into the script as data after being checked (addresses and ports taken from the
//! app's own host list, never typed by the caller), so this cannot be used to scan anything else. Connect only: no
//! payload is sent, nothing is written on either machine and no firewall is touched.

use super::tcp::PortState;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// How many connects one source runs in one go (the script runs 12 at a time, three seconds at most each).
pub const MAX_TARGETS_PER_SOURCE: usize = 96;

/// The fixed part. `TARGETS` (id, address, port per line) is prepended as data.
const SCRIPT_BODY: &str = r#"LC_ALL=C; export LC_ALL
for t in bash timeout xargs; do command -v "$t" >/dev/null 2>&1 || { echo "MISSING $t"; exit 0; }; done
PROBE='id=$1; a=$2; p=$3
out=$(timeout 3 bash -c "s=\$EPOCHREALTIME; exec 3<>/dev/tcp/\$0/\$1 && echo \"\$s \$EPOCHREALTIME\"" "$a" "$p" 2>&1); rc=$?
case $rc in
  0) st=open;;
  124) st=dropped;;
  *) case "$out" in *efused*) st=refused;; *) st=unreachable;; esac;;
esac
ms=
if [ "$rc" -eq 0 ]; then
  set -- $out
  s=$(printf %s "$1" | tr -d ".,"); e=$(printf %s "$2" | tr -d ".,")
  case "$s$e" in ""|*[!0-9]*) ;; *) us=$((e - s)); ms=$((us / 1000)).$(((us % 1000) / 100));; esac
fi
printf "RESULT\t%s\t%s\t%s\t%s\t%s\n" "$id" "$a" "$p" "$st" "$ms"'
printf '%s\n' "$TARGETS" | xargs -r -P 12 -n 3 sh -c "$PROBE" probe
echo '---END---'
exit 0
"#;

#[derive(Debug, Clone, Deserialize)]
pub struct MatrixHost {
    pub id: String,
    /// The ports to try on this server besides its SSH port (the window passes the ones it listens on).
    #[serde(default)]
    pub ports: Vec<u16>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MatrixRequest {
    pub hosts: Vec<MatrixHost>,
}

/// What one source server saw.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub source: String,
    /// The address the app used to sign in to the source.
    pub via: Option<String>,
    pub error: Option<String>,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MatrixReport {
    pub rows: Vec<Row>,
    pub ran_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub id: String,
    pub addr: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Cell {
    pub target: String,
    pub addr: String,
    pub port: u16,
    pub state: PortState,
    /// Milliseconds the connect took, measured by bash on the source (a connect that worked).
    pub ms: Option<f64>,
    /// Why a failed connect probably failed, in a sentence (filled in by the caller, which can compare addresses).
    pub hint: Option<String>,
}

fn safe_word(s: &str, extra: &[char]) -> bool {
    !s.is_empty() && s.len() <= 253 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
}

/// A host id as the app stores it.
pub fn valid_id(s: &str) -> bool {
    s.len() <= 64 && safe_word(s, &['.', '_', '-'])
}

/// An IP address or a DNS name: letters, digits, dot, dash and colon only.
pub fn valid_address(s: &str) -> bool {
    safe_word(s, &['.', '-', ':'])
}

/// The script for one source. Returns `None` when nothing is left to test after the checks.
pub fn build_script(targets: &[Target]) -> Option<String> {
    let lines: Vec<String> = targets
        .iter()
        .filter(|t| valid_id(&t.id) && valid_address(&t.addr) && t.port > 0)
        .take(MAX_TARGETS_PER_SOURCE)
        .map(|t| format!("{} {} {}", t.id, t.addr, t.port))
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(format!("TARGETS='{}'\n{}", lines.join("\n"), SCRIPT_BODY))
}

/// What the script printed. Output is untrusted: only results for a target that was asked about are kept, once each.
pub fn parse(output: &str, asked: &[Target]) -> Result<Vec<Cell>, String> {
    if let Some(line) = output.lines().find(|l| l.starts_with("MISSING ")) {
        return Err(format!("This server lacks {} (needed for the test).", line.trim_start_matches("MISSING ").trim()));
    }
    let wanted: HashSet<&Target> = asked.iter().collect();
    let mut seen: HashSet<Target> = HashSet::new();
    let mut cells = Vec::new();
    for line in output.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 6 || f[0] != "RESULT" {
            continue;
        }
        let Ok(port) = f[3].parse::<u16>() else { continue };
        let ms = f[5].parse::<f64>().ok();
        let t = Target { id: f[1].to_string(), addr: f[2].to_string(), port };
        if !wanted.contains(&t) || !seen.insert(t.clone()) {
            continue;
        }
        let state = match f[4] {
            "open" => PortState::Open,
            "refused" => PortState::Refused,
            "dropped" => PortState::Dropped,
            "unreachable" => PortState::Unreachable,
            _ => continue,
        };
        cells.push(Cell { target: t.id, addr: t.addr, port: t.port, state, ms: ms.filter(|_| state == PortState::Open), hint: None });
    }
    if cells.is_empty() && !asked.is_empty() {
        return Err("The server did not report any results.".into());
    }
    cells.sort_by(|a, b| (&a.target, &a.addr, a.port).cmp(&(&b.target, &b.addr, b.port)));
    Ok(cells)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::ssh;
    #[cfg(unix)]
    use std::time::Duration;

    fn t(id: &str, addr: &str, port: u16) -> Target {
        Target { id: id.into(), addr: addr.into(), port }
    }

    #[test]
    fn the_script_carries_only_checked_targets_as_data() {
        let s = build_script(&[
            t("builder", "192.0.2.10", 22),
            t("bad id", "192.0.2.11", 22),
            t("x", "192.0.2.1'; rm -rf /; '", 22),
            t("y", "-oProxyCommand=x", 22),
            t("z", "2001:db8::5", 0),
            t("v6", "2001:db8::5", 445),
            t("name", "builder.example.ts.net", 9105),
        ])
        .unwrap();
        assert!(s.starts_with("TARGETS='builder 192.0.2.10 22\nv6 2001:db8::5 445\nname builder.example.ts.net 9105'\n"), "{s}");
        assert!(!s.contains("rm -rf") && !s.contains("ProxyCommand"));
        assert!(build_script(&[t("a b", "x", 1)]).is_none());
    }

    #[test]
    fn the_script_is_capped_and_connects_only() {
        let many: Vec<Target> = (1..=500).map(|p| t("a", "192.0.2.1", p)).collect();
        let s = build_script(&many).unwrap();
        assert_eq!(s.lines().take_while(|l| !l.starts_with("LC_ALL")).count(), MAX_TARGETS_PER_SOURCE);
        for banned in ["rm ", "tee ", "mv ", "sudo", "kill ", "chmod", "systemctl", "apt", "ufw", "iptables", "nft", "dd ", " > /"] {
            assert!(!SCRIPT_BODY.contains(banned), "the matrix script contains {banned:?}");
        }
        assert!(SCRIPT_BODY.contains("/dev/tcp/") && SCRIPT_BODY.contains("timeout 3"));
    }

    #[test]
    fn results_are_parsed_and_untrusted_lines_are_dropped() {
        let asked = [t("fs", "192.0.2.20", 22), t("fs", "192.0.2.20", 445), t("fs", "192.0.2.20", 80), t("fs", "192.0.2.21", 22)];
        let out = "RESULT\tfs\t192.0.2.20\t22\topen\t0.6\n\
                   RESULT\tfs\t192.0.2.20\t445\tdropped\t\n\
                   RESULT\tfs\t192.0.2.20\t80\trefused\t\n\
                   RESULT\tfs\t192.0.2.21\t22\tunreachable\t\n\
                   RESULT\tfs\t192.0.2.20\t22\topen\t7\n\
                   RESULT\tother\t192.0.2.99\t22\topen\t1\n\
                   RESULT\tfs\t192.0.2.20\t25\topen\t1\n\
                   RESULT\tfs\t192.0.2.20\tx\topen\t1\n\
                   RESULT\tfs\t192.0.2.20\t22\tweird\t1\n\
                   garbage\n---END---\n";
        let cells = parse(out, &asked).unwrap();
        assert_eq!(cells.len(), 4, "{cells:?}");
        let state = |addr: &str, port: u16| cells.iter().find(|c| c.addr == addr && c.port == port).unwrap();
        assert_eq!((state("192.0.2.20", 22).state, state("192.0.2.20", 22).ms), (PortState::Open, Some(0.6)), "the first answer wins");
        assert_eq!((state("192.0.2.20", 445).state, state("192.0.2.20", 445).ms), (PortState::Dropped, None));
        assert_eq!(state("192.0.2.20", 80).state, PortState::Refused);
        assert_eq!(state("192.0.2.21", 22).state, PortState::Unreachable);
    }

    #[test]
    fn an_open_port_from_an_old_shell_has_no_time_but_is_still_open() {
        let asked = [t("fs", "192.0.2.20", 22)];
        let cells = parse("RESULT\tfs\t192.0.2.20\t22\topen\t\n", &asked).unwrap();
        assert_eq!((cells[0].state, cells[0].ms), (PortState::Open, None));
    }

    #[test]
    fn a_missing_tool_or_an_empty_answer_is_an_error_not_an_empty_grid() {
        let asked = [t("fs", "192.0.2.20", 22)];
        assert!(parse("MISSING xargs\n", &asked).unwrap_err().contains("xargs"));
        assert!(parse("---END---\n", &asked).is_err());
        assert!(parse("", &[]).unwrap().is_empty());
    }

    /// The real script, run on this machine against real listeners: an open port and a closed one.
    // The script is built for Linux servers; it runs here only as a rehearsal, so only on Unix (Windows also delays refusals).
    #[cfg(unix)]
    #[tokio::test]
    async fn the_script_runs_and_tells_open_from_refused_on_this_machine() {
        if std::process::Command::new("sh")
            .args(["-c", "command -v bash >/dev/null && command -v timeout >/dev/null && command -v xargs >/dev/null"])
            .status()
            .map(|s| !s.success())
            .unwrap_or(true)
        {
            return;
        }
        let open = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open_port = open.local_addr().unwrap().port();
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        let asked = vec![t("loop", "127.0.0.1", open_port), t("loop", "127.0.0.1", closed_port)];
        let script = build_script(&asked).unwrap();
        let out = ssh::run_local(&script, Duration::from_secs(20)).await.unwrap();
        let cells = parse(&out, &asked).unwrap();
        assert_eq!(cells.len(), 2, "{out}");
        let open_cell = cells.iter().find(|c| c.port == open_port).unwrap();
        assert_eq!(open_cell.state, PortState::Open);
        assert!(open_cell.ms.is_some_and(|ms| (0.0..1000.0).contains(&ms)), "{open_cell:?}");
        assert_eq!(cells.iter().find(|c| c.port == closed_port).unwrap().state, PortState::Refused);
    }
}
