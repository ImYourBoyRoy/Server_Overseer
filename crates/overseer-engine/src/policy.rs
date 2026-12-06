//! The fleet policy: what the update tool must never touch, and what it must refuse.
//!
//! One rule per line, `#` starts a comment, tokens are shell-quoted. A rule may start with
//! `@hostglob[,hostglob...]` to apply only on matching hosts. This is a port of the reference's
//! `policy.py`; `docs/POLICY.md` and `config/fleet.policy.example` describe the grammar. Rules for other hosts
//! are still validated, so one typo fails on every machine.

use crate::fnmatch::fnmatchcase;
use crate::pyutil::{is_digits, splitlines};
use regex::Regex;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::LazyLock;

pub const STAGES: [&str; 7] = ["upgrade", "autoremove", "rc-purge", "cache-clean", "snap-refresh", "snap-prune", "firmware"];
const NEEDRESTART_MODES: [&str; 2] = ["list", "auto"];
const GRACEFUL_HANDLERS: [&str; 2] = ["libvirt", "docker"];
const FIRMWARE_MODES: [&str; 3] = ["report", "auto", "off"];
const UPGRADE_MODES: [&str; 2] = ["full", "safe"];
const CACHE_MODES: [&str; 2] = ["all", "obsolete"];

/// The default location of the policy a root run trusts.
pub const SYSTEM_POLICY: &str = "/etc/update-clean/policy.conf";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyError(pub String);

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PolicyError {}

fn bad<T>(msg: String) -> Result<T, PolicyError> {
    Err(PolicyError(msg))
}

static OPERATOR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(<<|<=|>=|>>|==|!=|<|>|=)\s*(\S+)$").unwrap());

/// Policy comparison symbols to `dpkg --compare-versions` operators. The bare `<` and `>` of control-file syntax
/// mean "or equal" in dpkg, so they map to the strict forms.
fn operator(symbol: &str) -> &'static str {
    match symbol {
        "<" | "<<" => "lt",
        "<=" => "le",
        "=" | "==" => "eq",
        ">=" => "ge",
        ">" | ">>" => "gt",
        _ => "ne",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limit {
    pub pattern: String,
    /// A dpkg operator name: lt, le, eq, ge, gt, ne.
    pub operator: &'static str,
    /// As written in the policy file.
    pub symbol: String,
    pub version: String,
    /// `file:line`, for messages.
    pub where_: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    pub source: Option<String>,
    pub hold: Vec<String>,
    pub protect: Vec<String>,
    pub forbid: Vec<String>,
    pub limits: Vec<Limit>,
    pub snap_skip: Vec<String>,
    pub skip_stages: BTreeSet<String>,
    pub block_unattended_full_pci: Vec<String>,
    pub log_keep: Option<u64>,
    pub log_max_age_days: Option<u64>,
    pub needrestart: Option<String>,
    pub firmware: Option<String>,
    /// `safe`: the upgrade never removes an installed package (every run, however it was started).
    pub upgrade_mode: Option<String>,
    /// `obsolete`: the cache clean keeps still-current downloads.
    pub cache_clean: Option<String>,
    pub require_services: Vec<String>,
    pub lock_wait: Option<u64>,
    pub graceful: Vec<String>,
    pub graceful_timeout: Option<u64>,
    pub restart_notes: Vec<String>,
    pub never_restart: Vec<String>,
}

/// Multiarch packages print as `name:arch`; rules match the bare name too.
fn matches(name: &str, patterns: &[String]) -> bool {
    let bare = name.split(':').next().unwrap_or(name);
    patterns.iter().any(|p| fnmatchcase(name, p) || fnmatchcase(bare, p))
}

impl Policy {
    pub fn firmware_mode(&self) -> &str {
        self.firmware.as_deref().unwrap_or("report")
    }
    /// Minutes a run waits for another package manager (10 unless the policy says).
    pub fn lock_wait_minutes(&self) -> u64 {
        self.lock_wait.unwrap_or(10)
    }
    /// Does the policy require `upgrade --with-new-pkgs` instead of `full-upgrade`?
    pub fn safe_upgrade(&self) -> bool {
        self.upgrade_mode.as_deref() == Some("safe")
    }
    /// Does the policy require `autoclean` instead of `clean`?
    pub fn autoclean(&self) -> bool {
        self.cache_clean.as_deref() == Some("obsolete")
    }
    pub fn needrestart_mode(&self) -> &str {
        self.needrestart.as_deref().unwrap_or("list")
    }
    pub fn is_held(&self, package: &str) -> bool {
        matches(package, &self.hold)
    }
    pub fn is_protected(&self, package: &str) -> bool {
        matches(package, &self.protect)
    }
    pub fn is_forbidden(&self, package: &str) -> bool {
        matches(package, &self.forbid)
    }
    pub fn is_snap_skipped(&self, name: &str) -> bool {
        matches(name, &self.snap_skip)
    }
    pub fn is_never_restart(&self, unit: &str) -> bool {
        matches(unit, &self.never_restart)
    }
    pub fn limits_for(&self, package: &str) -> Vec<&Limit> {
        self.limits.iter().filter(|l| matches(package, std::slice::from_ref(&l.pattern))).collect()
    }

    /// The rules as the plan document lists them.
    pub fn summary(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let list = |label: &str, items: &[String]| format!("{label}: {}", items.join(" "));
        if !self.hold.is_empty() {
            lines.push(list("hold", &self.hold));
        }
        if !self.protect.is_empty() {
            lines.push(list("protect", &self.protect));
        }
        if !self.forbid.is_empty() {
            lines.push(list("forbid", &self.forbid));
        }
        for l in &self.limits {
            lines.push(format!("limit: {} {} {}", l.pattern, l.symbol, l.version));
        }
        if !self.snap_skip.is_empty() {
            lines.push(list("snap-skip", &self.snap_skip));
        }
        if !self.skip_stages.is_empty() {
            lines.push(format!("skip-stage: {}", self.skip_stages.iter().cloned().collect::<Vec<_>>().join(" ")));
        }
        for rx in &self.block_unattended_full_pci {
            lines.push(format!("block-unattended-full-if-pci: {rx}"));
        }
        if !self.require_services.is_empty() {
            lines.push(list("require-service", &self.require_services));
        }
        if !self.graceful.is_empty() {
            lines.push(list("graceful", &self.graceful));
        }
        if let Some(t) = self.graceful_timeout {
            lines.push(format!("graceful-timeout: {t} minutes"));
        }
        if !self.never_restart.is_empty() {
            lines.push(list("never-restart", &self.never_restart));
        }
        for note in &self.restart_notes {
            lines.push(format!("restart-note: {note}"));
        }
        if let Some(t) = self.lock_wait {
            lines.push(format!("lock-wait: {t} minutes"));
        }
        if let Some(n) = self.needrestart.as_deref().filter(|n| !n.is_empty()) {
            lines.push(format!("needrestart: {n}"));
        }
        if let Some(f) = self.firmware.as_deref().filter(|f| !f.is_empty()) {
            lines.push(format!("firmware: {f}"));
        }
        if let Some(m) = self.upgrade_mode.as_deref() {
            lines.push(format!("upgrade-mode: {m}"));
        }
        if let Some(m) = self.cache_clean.as_deref() {
            lines.push(format!("cache-clean: {m}"));
        }
        if let Some(k) = self.log_keep {
            lines.push(format!("log-keep: {k}"));
        }
        if let Some(d) = self.log_max_age_days {
            lines.push(format!("log-max-age-days: {d}"));
        }
        lines
    }
}

/// `shlex.split(line, comments=True)` in POSIX mode, error messages included. A `#` that starts a token or
/// follows a word ends the line; quotes group; a backslash escapes (inside double quotes only `"` and `\`).
fn shlex_split(line: &str) -> Result<Vec<String>, String> {
    #[derive(PartialEq, Clone, Copy)]
    enum State {
        Space,
        Word,
        Quote(char),
        Escape(Option<char>),
    }
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quoted = false;
    let mut state = State::Space;
    let mut chars = line.chars();
    loop {
        let next = chars.next();
        match state {
            State::Space => match next {
                None => break,
                Some(c) if " \t\r\n".contains(c) => {
                    if !token.is_empty() || quoted {
                        tokens.push(std::mem::take(&mut token));
                        quoted = false;
                    }
                }
                Some('#') => break,
                Some('\\') => state = State::Escape(None),
                Some(c @ ('\'' | '"')) => state = State::Quote(c),
                Some(c) => {
                    token.push(c);
                    state = State::Word;
                }
            },
            State::Word => match next {
                None => {
                    tokens.push(std::mem::take(&mut token));
                    break;
                }
                Some(c) if " \t\r\n".contains(c) => {
                    state = State::Space;
                    tokens.push(std::mem::take(&mut token));
                    quoted = false;
                }
                Some('#') => {
                    tokens.push(std::mem::take(&mut token));
                    break;
                }
                Some(c @ ('\'' | '"')) => state = State::Quote(c),
                Some('\\') => state = State::Escape(None),
                Some(c) => token.push(c),
            },
            State::Quote(q) => {
                quoted = true;
                match next {
                    None => return Err("No closing quotation".into()),
                    Some(c) if c == q => state = State::Word,
                    Some('\\') if q == '"' => state = State::Escape(Some(q)),
                    Some(c) => token.push(c),
                }
            }
            State::Escape(from) => match next {
                None => return Err("No escaped character".into()),
                Some(c) => match from {
                    // Inside quotes only the quote itself or the backslash may be escaped; otherwise the backslash stays.
                    Some(q) => {
                        if c != q && c != '\\' {
                            token.push('\\');
                        }
                        token.push(c);
                        state = State::Quote(q);
                    }
                    None => {
                        token.push(c);
                        state = State::Word;
                    }
                },
            },
        }
    }
    Ok(tokens)
}

fn host_applies(token: &str, hostname: &str) -> bool {
    let short = hostname.split('.').next().unwrap_or(hostname).to_lowercase();
    let full = hostname.to_lowercase();
    token[1..].split(',').any(|glob| {
        let glob = glob.trim().to_lowercase();
        !glob.is_empty() && (fnmatchcase(&full, &glob) || fnmatchcase(&short, &glob))
    })
}

fn int_arg(args: &[String], where_: &str, directive: &str) -> Result<u64, PolicyError> {
    match args {
        [one] if is_digits(one) && one.parse::<u64>().is_ok_and(|n| n >= 1) => Ok(one.parse().unwrap()),
        _ => bad(format!("{where_}: {directive} needs one positive integer")),
    }
}

/// Parse a policy file's text. `hostname` selects which `@host` rules apply.
pub fn parse_policy(text: &str, source: &str, hostname: &str) -> Result<Policy, PolicyError> {
    let mut policy = Policy { source: Some(source.to_string()), ..Policy::default() };
    for (index, raw) in splitlines(text).into_iter().enumerate() {
        let where_ = format!("{source}:{}", index + 1);
        let mut tokens = shlex_split(raw).map_err(|e| PolicyError(format!("{where_}: {e}")))?;
        if tokens.is_empty() {
            continue;
        }
        let mut applies = true;
        if tokens[0].starts_with('@') {
            if tokens.len() == 1 {
                return bad(format!("{where_}: host prefix without a rule"));
            }
            applies = host_applies(&tokens[0], hostname);
            tokens.remove(0);
        }
        let directive = tokens.remove(0);
        let args = tokens;
        // Rules for other hosts are still validated, just not kept.
        let mut scratch = Policy::default();
        let target: &mut Policy = if applies { &mut policy } else { &mut scratch };

        match directive.as_str() {
            "hold" | "protect" | "forbid" | "snap-skip" => {
                if args.is_empty() {
                    return bad(format!("{where_}: {directive} needs at least one name or glob"));
                }
                match directive.as_str() {
                    "hold" => target.hold.extend(args),
                    "protect" => target.protect.extend(args),
                    "forbid" => target.forbid.extend(args),
                    _ => target.snap_skip.extend(args),
                }
            }
            "limit" => {
                if args.len() < 2 {
                    return bad(format!("{where_}: limit needs PACKAGE OPERATOR VERSION"));
                }
                let joined = args[1..].concat();
                let Some(m) = OPERATOR_RE.captures(&joined) else {
                    return bad(format!("{where_}: cannot read the version constraint '{}' (use e.g. '< 7.1')", args[1..].join(" ")));
                };
                let (symbol, version) = (m[1].to_string(), m[2].to_string());
                target.limits.push(Limit {
                    pattern: args[0].clone(),
                    operator: operator(&symbol),
                    symbol,
                    version,
                    where_: where_.clone(),
                });
            }
            "skip-stage" => {
                if args.is_empty() {
                    return bad(format!("{where_}: skip-stage needs at least one stage"));
                }
                for stage in args {
                    if !STAGES.contains(&stage.as_str()) {
                        return bad(format!("{where_}: unknown stage '{stage}' (valid: {})", STAGES.join(", ")));
                    }
                    target.skip_stages.insert(stage);
                }
            }
            "block-unattended-full-if-pci" => {
                let [rx] = args.as_slice() else {
                    return bad(format!("{where_}: block-unattended-full-if-pci needs one regex"));
                };
                if let Err(e) = Regex::new(rx) {
                    return bad(format!("{where_}: invalid regex: {e}"));
                }
                target.block_unattended_full_pci.push(rx.clone());
            }
            "needrestart" => match args.as_slice() {
                [mode] if NEEDRESTART_MODES.contains(&mode.as_str()) => target.needrestart = Some(mode.clone()),
                _ => return bad(format!("{where_}: needrestart must be one of: {}", NEEDRESTART_MODES.join(", "))),
            },
            "firmware" => match args.as_slice() {
                [mode] if FIRMWARE_MODES.contains(&mode.as_str()) => target.firmware = Some(mode.clone()),
                _ => return bad(format!("{where_}: firmware must be one of: {}", FIRMWARE_MODES.join(", "))),
            },
            "upgrade-mode" => match args.as_slice() {
                [mode] if UPGRADE_MODES.contains(&mode.as_str()) => target.upgrade_mode = Some(mode.clone()),
                _ => return bad(format!("{where_}: upgrade-mode must be one of: {}", UPGRADE_MODES.join(", "))),
            },
            "cache-clean" => match args.as_slice() {
                [mode] if CACHE_MODES.contains(&mode.as_str()) => target.cache_clean = Some(mode.clone()),
                _ => return bad(format!("{where_}: cache-clean must be one of: {}", CACHE_MODES.join(", "))),
            },
            "graceful" => {
                if args.is_empty() || args.iter().any(|a| !GRACEFUL_HANDLERS.contains(&a.as_str())) {
                    return bad(format!("{where_}: graceful takes one or more of: {}", GRACEFUL_HANDLERS.join(", ")));
                }
                for name in args {
                    if !target.graceful.contains(&name) {
                        target.graceful.push(name);
                    }
                }
            }
            "graceful-timeout" => target.graceful_timeout = Some(int_arg(&args, &where_, &directive)?),
            "restart-note" => {
                if args.is_empty() {
                    return bad(format!("{where_}: restart-note needs some text"));
                }
                target.restart_notes.push(args.join(" "));
            }
            "never-restart" => {
                if args.is_empty() {
                    return bad(format!("{where_}: never-restart needs at least one unit"));
                }
                target.never_restart.extend(args);
            }
            "lock-wait" => match args.as_slice() {
                [n] if is_digits(n) && n.parse::<u64>().is_ok() => target.lock_wait = Some(n.parse().unwrap()),
                _ => return bad(format!("{where_}: lock-wait needs a number of minutes (0 = do not wait)")),
            },
            "require-service" => {
                if args.is_empty() {
                    return bad(format!("{where_}: require-service needs at least one unit name"));
                }
                target.require_services.extend(args);
            }
            "log-keep" => target.log_keep = Some(int_arg(&args, &where_, &directive)?),
            "log-max-age-days" => target.log_max_age_days = Some(int_arg(&args, &where_, &directive)?),
            other => return bad(format!("{where_}: unknown directive '{other}'")),
        }
    }
    Ok(policy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Policy {
        parse_policy(text, "test.policy", "web1").unwrap()
    }
    fn fails(text: &str) -> String {
        parse_policy(text, "test.policy", "web1").unwrap_err().0
    }

    // ---- the reference's own policy tests (tests/test_policy.py, tests/test_unattended_health.py) ----------

    #[test]
    fn all_directives() {
        let p = parse(
            "\n# comment\nhold nvidia-* libnvidia-*      # trailing comment\nprotect linux-image-generic\nlimit nvidia-driver-* < 580\n\
             snap-skip firefox\nskip-stage snap-prune rc-purge\nblock-unattended-full-if-pci \"Tesla P40\"\nlog-keep 10\nlog-max-age-days 30\n",
        );
        assert_eq!(p.hold, ["nvidia-*", "libnvidia-*"]);
        assert_eq!(p.protect, ["linux-image-generic"]);
        assert_eq!((p.limits[0].pattern.as_str(), p.limits[0].operator, p.limits[0].version.as_str()), ("nvidia-driver-*", "lt", "580"));
        assert_eq!(p.snap_skip, ["firefox"]);
        assert_eq!(p.skip_stages.iter().cloned().collect::<Vec<_>>(), ["rc-purge", "snap-prune"]);
        assert_eq!(p.block_unattended_full_pci, ["Tesla P40"]);
        assert_eq!((p.log_keep, p.log_max_age_days), (Some(10), Some(30)));
    }

    #[test]
    fn forbid_rule_parses_and_matches() {
        let p = parse("forbid nvidia-*-open nvidia-open\n");
        assert_eq!(p.forbid, ["nvidia-*-open", "nvidia-open"]);
        assert!(p.is_forbidden("nvidia-driver-580-open"));
        assert!(!p.is_forbidden("nvidia-driver-580-server"));
        assert!(p.summary().contains(&"forbid: nvidia-*-open nvidia-open".to_string()));
        assert!(fails("forbid\n").contains("needs at least one name"));
    }

    #[test]
    fn limit_syntax_variants() {
        let p = parse("limit a \"<=\" 2\nlimit b >=1.0\nlimit c << 3\nlimit d != 4");
        assert_eq!(p.limits.iter().map(|l| l.operator).collect::<Vec<_>>(), ["le", "ge", "lt", "ne"]);
        assert_eq!(p.limits.iter().map(|l| l.version.as_str()).collect::<Vec<_>>(), ["2", "1.0", "3", "4"]);
    }

    #[test]
    fn host_prefix_filters_rules() {
        let text = "@gpu-* hold nvidia-*\nhold always-held\n";
        assert_eq!(parse_policy(text, "t", "gpu-box.lan").unwrap().hold, ["nvidia-*", "always-held"]);
        assert_eq!(parse_policy(text, "t", "web1").unwrap().hold, ["always-held"]);
        let text = "@alpha,beta hold x\n";
        assert_eq!(parse_policy(text, "t", "beta.example.net").unwrap().hold, ["x"]);
        assert!(parse_policy(text, "t", "gamma").unwrap().hold.is_empty());
        assert_eq!(parse_policy("@BETA hold x", "t", "Beta").unwrap().hold, ["x"], "host names compare case-insensitively");
    }

    #[test]
    fn rules_for_other_hosts_are_validated_but_not_applied() {
        let text = "@gpu-* log-keep 5\n@gpu-* hold nvidia-*\n";
        let p = parse(text);
        assert_eq!(p.log_keep, None);
        assert!(p.hold.is_empty());
        assert!(fails("@gpu-* skip-stage nonsense\n").contains("unknown stage"));
    }

    #[test]
    fn errors_name_the_file_and_line() {
        let cases = [
            ("hold", "test.policy:1"),
            ("frobnicate x", "unknown directive"),
            ("skip-stage nonsense", "unknown stage"),
            ("limit pkg", "limit needs"),
            ("limit pkg ~ 1", "cannot read the version constraint"),
            ("block-unattended-full-if-pci '('", "invalid regex"),
            ("log-keep zero", "positive integer"),
            ("hold 'unterminated", "test.policy:1"),
            ("@host", "host prefix without a rule"),
        ];
        for (text, expected) in cases {
            let msg = fails(text);
            assert!(msg.contains(expected), "{text:?} -> {msg}");
        }
        assert_eq!(fails("a\nb"), "test.policy:1: unknown directive 'a'");
        assert_eq!(fails("hold x\nfrob"), "test.policy:2: unknown directive 'frob'");
        assert_eq!(fails("hold 'unterminated"), "test.policy:1: No closing quotation");
        assert_eq!(fails("hold x\\"), "test.policy:1: No escaped character");
    }

    #[test]
    fn matching_handles_arch_suffix() {
        let p = parse("hold libfoo:amd64\nprotect lib*");
        assert!(p.is_held("libfoo:amd64"));
        assert!(p.is_protected("libbar:i386"));
        assert!(!p.is_held("other"));
    }

    #[test]
    fn new_rules_parse_and_summarise() {
        let p = parse("needrestart auto\nfirmware auto\nrequire-service docker.service libvirtd.service\nlock-wait 20\n");
        assert_eq!((p.needrestart_mode(), p.firmware_mode(), p.lock_wait), ("auto", "auto", Some(20)));
        assert_eq!(p.require_services, ["docker.service", "libvirtd.service"]);
        let s = p.summary();
        assert!(
            s.contains(&"require-service: docker.service libvirtd.service".to_string()) && s.contains(&"lock-wait: 20 minutes".to_string())
        );
        let d = Policy::default();
        assert_eq!((d.needrestart_mode(), d.firmware_mode(), d.lock_wait), ("list", "report", None));
        assert_eq!(parse("lock-wait 0").lock_wait, Some(0), "zero means do not wait");
        assert!(fails("lock-wait x").contains("lock-wait needs a number"));
        assert!(fails("needrestart sometimes").contains("needrestart must be one of"));
        assert!(fails("firmware flash").contains("firmware must be one of"));
        assert!(parse("skip-stage firmware").skip_stages.contains("firmware"));
    }

    #[test]
    fn graceful_and_restart_rules() {
        let p = parse(
            "graceful libvirt docker libvirt\ngraceful-timeout 7\nnever-restart ollama.service foo*\nrestart-note \"Run vm-shutdown first.\" now\n",
        );
        assert_eq!(p.graceful, ["libvirt", "docker"]);
        assert_eq!(p.graceful_timeout, Some(7));
        assert!(p.is_never_restart("foo-bar") && !p.is_never_restart("bar"));
        assert_eq!(p.restart_notes, ["Run vm-shutdown first. now"]);
        assert_eq!(
            p.summary(),
            [
                "graceful: libvirt docker",
                "graceful-timeout: 7 minutes",
                "never-restart: ollama.service foo*",
                "restart-note: Run vm-shutdown first. now"
            ]
        );
        assert!(fails("graceful vmware").contains("graceful takes one or more of"));
        assert!(fails("graceful-timeout 0").contains("positive integer"));
    }

    #[test]
    fn summary_order_matches_the_reference() {
        let p = parse(
            "log-max-age-days 9\nlog-keep 3\nfirmware auto\nneedrestart auto\nlock-wait 5\nrestart-note n\nnever-restart u\ngraceful docker\n\
             require-service a.service\nblock-unattended-full-if-pci x\nskip-stage upgrade\nsnap-skip s\nlimit p >= 1\nforbid f\nprotect q\nhold h\n",
        );
        let keys: Vec<_> = p.summary().iter().map(|l| l.split(':').next().unwrap().to_string()).collect();
        assert_eq!(
            keys,
            [
                "hold",
                "protect",
                "forbid",
                "limit",
                "snap-skip",
                "skip-stage",
                "block-unattended-full-if-pci",
                "require-service",
                "graceful",
                "never-restart",
                "restart-note",
                "lock-wait",
                "needrestart",
                "firmware",
                "log-keep",
                "log-max-age-days"
            ]
        );
    }

    // ---- shell quoting, edge cases ---------------------------------------------------------------------

    #[test]
    fn quoting_follows_posix_shlex() {
        assert_eq!(shlex_split("a 'b c' \"d e\" f\\ g").unwrap(), ["a", "b c", "d e", "f g"]);
        assert_eq!(shlex_split("x \"say \\\"hi\\\"\" y").unwrap(), ["x", "say \"hi\"", "y"]);
        assert_eq!(shlex_split("x \"back\\slash\"").unwrap(), ["x", "back\\slash"], "inside double quotes only \\ and \" are escapes");
        assert_eq!(shlex_split("x 'a\\b'").unwrap(), ["x", "a\\b"], "single quotes are literal");
        assert_eq!(shlex_split("x '' y").unwrap(), ["x", "", "y"], "an empty quoted word is a word");
        assert_eq!(shlex_split("a#b c").unwrap(), ["a"], "a # ends the line even inside a word");
        assert_eq!(shlex_split("a 'b#c' # tail").unwrap(), ["a", "b#c"]);
        assert_eq!(shlex_split("pre\"mid dle\"post").unwrap(), ["premid dlepost"]);
        assert!(shlex_split("   \t ").unwrap().is_empty());
    }

    #[test]
    fn the_shipped_template_parses_for_every_example_host() {
        let text = include_str!("../../../config/fleet.policy.example");
        for host in ["builder", "fileserver", "spare", "laptop", "somewhere-else"] {
            let p = parse_policy(text, "fleet.policy.example", host).unwrap();
            assert!(!p.summary().is_empty(), "{host}");
            assert!(p.block_unattended_full_pci.is_empty() && p.hold.is_empty(), "{host}: nothing refuses an unattended upgrade");
        }
        let builder = parse_policy(text, "x", "builder").unwrap();
        assert!(builder.require_services.contains(&"docker.service".to_string()));
        assert!(builder.is_forbidden("nvidia-driver-580-open") && builder.is_protected("nvidia-driver-580-server"));
        assert_eq!(builder.limits_for("nvidia-driver-580-server").len(), 1);
        assert!(parse_policy(text, "x", "somewhere-else").unwrap().require_services.is_empty());
    }
}
