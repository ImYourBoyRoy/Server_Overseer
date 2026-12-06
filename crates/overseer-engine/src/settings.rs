//! The settings block this tool owns inside a host's fleet policy file.
//!
//! Everything outside the block belongs to the owner and is never rewritten. The block holds only rules the policy
//! grammar already has or that the engine now understands (`upgrade-mode`, `cache-clean`, `skip-stage`, `hold`), so the
//! engine enforces it on every run whether or not an app is open. A lock keeps its version and date in a trailing
//! comment, which the policy parser ignores.

use crate::Host;
use crate::policy::{Policy, parse_policy};
use overseer_proto::settings::{valid_lock_date, valid_lock_version};
use overseer_proto::{
    CacheClean, FileRules, PackageLock, PackageName, PackageState, SettingsInfo, SkipStage, UpdateSettings, UpgradeMode,
    settings::text_revision,
};

pub const BLOCK_BEGIN: &str = "# >>> overseer managed settings >>> written by Server Overseer; edits inside this block are overwritten";
pub const BLOCK_END: &str = "# <<< overseer managed settings <<<";
const BEGIN_PREFIX: &str = "# >>> overseer managed settings >>>";
const END_PREFIX: &str = "# <<< overseer managed settings <<<";
const LOCK_MARK: &str = "# overseer-lock";

/// The lines before the block, the block's lines (`None`: no block), and the lines after it.
type Parts<'a> = (Vec<&'a str>, Option<Vec<&'a str>>, Vec<&'a str>);

/// The file's text in three parts: before the block, the block's lines, after it. `None` when there is no block.
fn split(text: &str) -> Result<Parts<'_>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let begins: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim_start().starts_with(BEGIN_PREFIX)).map(|(i, _)| i).collect();
    let ends: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim_start().starts_with(END_PREFIX)).map(|(i, _)| i).collect();
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) => Ok((lines, None, vec![])),
        ([b], [e]) if b < e => Ok((lines[..*b].to_vec(), Some(lines[b + 1..*e].to_vec()), lines[e + 1..].to_vec())),
        _ => Err("the managed settings block in the policy file is damaged (a missing, repeated or reversed marker); fix or remove it by hand first".into()),
    }
}

/// The policy text with the managed block taken out: what the owner wrote.
pub fn without_block(text: &str) -> Result<String, String> {
    let (before, _, after) = split(text)?;
    let mut out: Vec<&str> = before;
    out.extend(after);
    Ok(out.join("\n") + if out.is_empty() { "" } else { "\n" })
}

/// The settings inside the block (the defaults when there is none). Strict: a line it does not recognise is an error,
/// because rewriting the block would silently drop it.
pub fn read_managed(text: &str) -> Result<UpdateSettings, String> {
    let (_, block, _) = split(text)?;
    let mut s = UpdateSettings::default();
    for line in block.unwrap_or_default() {
        let t = line.trim();
        if t.is_empty() || (t.starts_with('#') && !t.starts_with(LOCK_MARK)) {
            continue;
        }
        let (rule, comment) = match t.split_once(" #") {
            Some((r, c)) => (r.trim(), Some(format!("#{c}"))),
            None => (t, None),
        };
        let words: Vec<&str> = rule.split_whitespace().collect();
        match words.as_slice() {
            ["upgrade-mode", m] => {
                s.upgrade_mode = UpgradeMode::parse(m).ok_or_else(|| format!("unknown upgrade-mode {m:?} in the managed block"))?
            }
            ["cache-clean", m] => {
                s.cache_clean = CacheClean::parse(m).ok_or_else(|| format!("unknown cache-clean {m:?} in the managed block"))?
            }
            ["skip-stage", stages @ ..] if !stages.is_empty() => {
                for st in stages {
                    let st = SkipStage::parse(st).ok_or_else(|| format!("stage {st:?} cannot be skipped from the managed block"))?;
                    if !s.skip.contains(&st) {
                        s.skip.push(st);
                    }
                }
            }
            ["hold", name] => {
                let package = PackageName::new(*name).map_err(|_| format!("{name:?} in the managed block is not a package name"))?;
                let (mut version, mut since) = (None, None);
                for w in comment.as_deref().unwrap_or("").split_whitespace() {
                    if let Some(v) = w.strip_prefix("version=").filter(|v| valid_lock_version(v)) {
                        version = Some(v.to_string());
                    } else if let Some(d) = w.strip_prefix("since=").filter(|d| valid_lock_date(d)) {
                        since = Some(d.to_string());
                    }
                }
                s.locks.push(PackageLock { package, version, since });
            }
            _ => return Err(format!("the managed block holds a line this tool does not understand: {t:?}")),
        }
    }
    Ok(s)
}

fn render_block(s: &UpdateSettings) -> Vec<String> {
    let mut out = vec![BLOCK_BEGIN.to_string()];
    if s.upgrade_mode != UpgradeMode::Full {
        out.push(format!("upgrade-mode {}", s.upgrade_mode.name()));
    }
    if s.cache_clean != CacheClean::All {
        out.push(format!("cache-clean {}", s.cache_clean.name()));
    }
    if !s.skip.is_empty() {
        let names: Vec<&str> = SkipStage::ALL.iter().filter(|st| s.skip.contains(st)).map(|st| st.name()).collect();
        out.push(format!("skip-stage {}", names.join(" ")));
    }
    for l in &s.locks {
        let mut line = format!("hold {}", l.package);
        if l.version.is_some() || l.since.is_some() {
            line.push_str("  ");
            line.push_str(LOCK_MARK);
            if let Some(v) = &l.version {
                line.push_str(&format!(" version={v}"));
            }
            if let Some(d) = &l.since {
                line.push_str(&format!(" since={d}"));
            }
        }
        out.push(line);
    }
    out.push(BLOCK_END.to_string());
    out
}

/// The line ending the file mostly uses: `\r\n` when it has more CRLF lines than bare LF lines, otherwise `\n` (also
/// for a file with no line break at all, and on a tie).
fn dominant_eol(text: &str) -> &'static str {
    let lf = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    if crlf > lf - crlf { "\r\n" } else { "\n" }
}

/// A line without its ending (`\n` or `\r\n`).
fn content(seg: &str) -> &str {
    let l = seg.strip_suffix('\n').unwrap_or(seg);
    l.strip_suffix('\r').unwrap_or(l)
}

/// The file's text with the block replaced (or added at the end). Nothing outside the block changes: the owner's lines
/// are kept byte for byte, their own line endings included. The block's own lines use the file's dominant line ending
/// (CRLF for a CRLF file, so the file does not turn into a mixed one), and a last line that had no ending gets one only
/// because something now follows it.
pub fn write_managed(text: &str, s: &UpdateSettings) -> Result<String, String> {
    // Damaged markers are refused by the same check the reader uses.
    split(text)?;
    let eol = dominant_eol(text);
    // Lines with their endings; the markers are found on the line's content.
    let segs: Vec<&str> = text.split_inclusive('\n').collect();
    let begin = segs.iter().position(|l| content(l).trim_start().starts_with(BEGIN_PREFIX));
    let end = segs.iter().position(|l| content(l).trim_start().starts_with(END_PREFIX));
    let (before, after): (&[&str], &[&str]) = match (begin, end) {
        (Some(b), Some(e)) => (&segs[..b], &segs[e + 1..]),
        _ => (&segs[..], &[]),
    };
    let mut out = String::with_capacity(text.len() + 256);
    for seg in before {
        out.push_str(seg);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    if begin.is_none() && before.last().is_some_and(|l| !content(l).trim().is_empty()) {
        out.push_str(eol);
    }
    for line in render_block(s) {
        out.push_str(&line);
        out.push_str(eol);
    }
    for (i, seg) in after.iter().enumerate() {
        out.push_str(seg);
        if i + 1 == after.len() && !seg.ends_with('\n') {
            out.push_str(eol);
        }
    }
    Ok(out)
}

fn rules_of(p: &Policy) -> FileRules {
    FileRules {
        hold: p.hold.clone(),
        skip: p.skip_stages.iter().cloned().collect(),
        upgrade_mode: p.upgrade_mode.as_deref().and_then(UpgradeMode::parse),
        cache_clean: p.cache_clean.as_deref().and_then(CacheClean::parse),
    }
}

/// Everything a client needs to show a device's settings. `text` is the policy file (`None`: it does not exist).
/// Fails if the file does not parse, so a broken file is reported instead of edited.
pub fn describe(host: &dyn Host, path: &str, text: Option<&str>, writable: bool, note: &str) -> Result<SettingsInfo, String> {
    let body = text.unwrap_or("");
    let managed = read_managed(body)?;
    let own = without_block(body)?;
    let hostname = host.hostname();
    parse_policy(body, path, &hostname).map_err(|e| e.to_string())?;
    let file = rules_of(&parse_policy(&own, path, &hostname).map_err(|e| e.to_string())?);
    let held: std::collections::HashSet<String> = crate::apt::held_packages(host).into_iter().collect();
    let locks_applied = managed.locks.iter().map(|l| l.package.to_string()).filter(|p| held.contains(p)).collect();
    Ok(SettingsInfo {
        revision: text_revision(body),
        path: path.to_string(),
        exists: text.is_some(),
        managed,
        file,
        locks_applied,
        writable,
        note: note.to_string(),
    })
}

/// The `dpkg-query` output format for the state of packages: status, name, architecture, version.
pub const PACKAGE_STATE_FORMAT: &str = r"-f=${db:Status-Abbrev}\t${Package}\t${Architecture}\t${Version}\n";

/// The installed version of a package, if it is installed (not merely known, or with only its configuration left).
pub fn installed_version(host: &dyn Host, package: &str) -> Option<String> {
    let name = PackageName::new(package).ok()?;
    package_states(host, std::slice::from_ref(&name)).into_iter().next().and_then(|s| s.installed)
}

/// Which of these packages are installed, and at what version, from one `dpkg-query`. A name dpkg does not know, or
/// one whose files are gone, comes back as not installed. A request may carry an architecture (`libc6:i386`): dpkg
/// prints the name and the architecture separately, so both spellings are matched.
pub fn package_states(host: &dyn Host, names: &[PackageName]) -> Vec<PackageState> {
    let mut args: Vec<&str> = vec!["dpkg-query", "-W", PACKAGE_STATE_FORMAT];
    args.extend(names.iter().map(PackageName::as_str));
    let out = host.run(&args, &[]);
    let mut installed: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for line in out.stdout.lines() {
        let mut f = line.split('\t');
        let (Some(status), Some(name), Some(arch), Some(version)) = (f.next(), f.next(), f.next(), f.next()) else { continue };
        let version = version.trim();
        if status.trim() != "ii" || !valid_lock_version(version) {
            continue;
        }
        installed.entry(format!("{name}:{arch}")).or_insert_with(|| version.to_string());
        installed.entry(name.to_string()).or_insert_with(|| version.to_string());
    }
    names.iter().map(|n| PackageState { package: n.clone(), installed: installed.get(n.as_str()).cloned() }).collect()
}

/// Whether `apt-mark showhold` lists `name`. Either side may carry an architecture; a side without one stands for any.
pub fn is_held(held: &std::collections::HashSet<String>, name: &str) -> bool {
    let split = |n: &str| match n.split_once(':') {
        Some((b, a)) => (b.to_string(), Some(a.to_string())),
        None => (n.to_string(), None),
    };
    let (bare, arch) = split(name);
    held.iter().any(|h| {
        let (hb, ha) = split(h);
        hb == bare && (arch.is_none() || ha.is_none() || arch == ha)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(name: &str, v: Option<&str>) -> PackageLock {
        PackageLock { package: PackageName::new(name).unwrap(), version: v.map(String::from), since: v.map(|_| "2026-12-06".into()) }
    }

    #[test]
    fn the_block_round_trips_and_nothing_outside_it_changes() {
        let owner = "# my rules\nhold nvidia-*\n\n@laptop* require-service tailscaled.service\n";
        let s = UpdateSettings {
            upgrade_mode: UpgradeMode::Safe,
            cache_clean: CacheClean::Obsolete,
            skip: vec![SkipStage::SnapPrune, SkipStage::Firmware],
            locks: vec![lock("libfoo", Some("1.2.3-1")), lock("bar", None)],
        };
        let text = write_managed(owner, &s).unwrap();
        assert!(text.starts_with(owner), "the owner's text comes first, byte for byte:\n{text}");
        assert!(text.contains("hold libfoo  # overseer-lock version=1.2.3-1 since=2026-12-06") && text.contains("\nhold bar\n"), "{text}");
        assert_eq!(read_managed(&text).unwrap(), s);
        assert_eq!(without_block(&text).unwrap().trim_end(), owner.trim_end());
        // Writing again replaces the block, wherever it is, and keeps what follows it.
        let moved = format!("{}\n# after\nprotect x\n", text.trim_end());
        let again = write_managed(&moved, &UpdateSettings::default()).unwrap();
        assert!(again.contains("protect x") && !again.contains("libfoo") && again.starts_with(owner), "{again}");
        assert_eq!(read_managed(&again).unwrap(), UpdateSettings::default());
        // The file still parses as a policy, and the managed rules take effect with the owner's.
        let p = parse_policy(&text, "t", "laptop1").unwrap();
        assert_eq!(p.hold, ["nvidia-*", "libfoo", "bar"]);
        assert!(p.safe_upgrade() && p.autoclean() && p.skip_stages.contains("snap-prune") && p.skip_stages.contains("firmware"));
    }

    #[test]
    fn a_crlf_file_stays_crlf_and_a_mixed_file_keeps_the_owners_bytes() {
        let s = UpdateSettings { upgrade_mode: UpgradeMode::Safe, locks: vec![lock("bar", None)], ..Default::default() };
        // CRLF in, CRLF out: no bare LF anywhere, the owner's text unchanged, and it reads back.
        let crlf = "# mine\r\nhold nvidia-*\r\n";
        let out = write_managed(crlf, &s).unwrap();
        assert!(out.starts_with(crlf) && !out.replace("\r\n", "").contains('\n'), "{out:?}");
        assert!(out.ends_with(&format!("{BLOCK_END}\r\n")), "{out:?}");
        assert_eq!(read_managed(&out).unwrap(), s);
        // Rewriting replaces the block in place and keeps what follows it, byte for byte.
        let moved = format!("{}# after\r\nprotect x\r\n", out);
        let again = write_managed(&moved, &UpdateSettings::default()).unwrap();
        assert!(
            again.starts_with(crlf) && again.ends_with("# after\r\nprotect x\r\n") && !again.replace("\r\n", "").contains('\n'),
            "{again:?}"
        );
        // A CRLF file whose last line has no ending: that line is kept and given the file's ending, then the block follows.
        let bare = write_managed("a\r\nhold b", &UpdateSettings::default()).unwrap();
        assert!(bare.starts_with("a\r\nhold b\r\n\r\n# >>>") && !bare.replace("\r\n", "").contains('\n'), "{bare:?}");
        // Mixed, CRLF dominant: the owner's lines keep their own endings; the block uses CRLF.
        let mixed = "a\r\nb\nc\r\n";
        let out = write_managed(mixed, &s).unwrap();
        assert!(out.starts_with(mixed), "{out:?}");
        assert!(out[mixed.len()..].lines().count() > 1 && !out[mixed.len()..].replace("\r\n", "").contains('\n'), "{out:?}");
        // Mixed, LF dominant: the block uses LF.
        let mixed = "a\nb\nc\r\n";
        let out = write_managed(mixed, &s).unwrap();
        assert!(out.starts_with(mixed) && !out[mixed.len()..].contains('\r'), "{out:?}");
        // A mixed file with a block: text before and after stays as it was, only the block lines change.
        let with_block = format!("a\r\nb\n{BLOCK_BEGIN}\nhold old\n{BLOCK_END}\nz\r\ny\n");
        let out = write_managed(&with_block, &UpdateSettings::default()).unwrap();
        assert!(out.starts_with("a\r\nb\n# >>>") && out.ends_with("z\r\ny\n") && !out.contains("old"), "{out:?}");
        // The managed block's own line endings do not depend on the markers having been CRLF.
        assert_eq!(read_managed(&out).unwrap(), UpdateSettings::default());
        // An empty file and an LF file behave as before.
        assert_eq!(write_managed("", &UpdateSettings::default()).unwrap(), format!("{BLOCK_BEGIN}\n{BLOCK_END}\n"));
    }

    #[test]
    fn a_missing_block_is_the_defaults_and_a_damaged_one_is_refused() {
        assert_eq!(read_managed("hold x\n").unwrap(), UpdateSettings::default());
        assert_eq!(write_managed("", &UpdateSettings::default()).unwrap().lines().count(), 2, "an empty block is just its two markers");
        for bad in [
            format!("{BLOCK_BEGIN}\nhold a\n"),
            format!("{BLOCK_END}\n{BLOCK_BEGIN}\n"),
            format!("{BLOCK_BEGIN}\n{BLOCK_END}\n{BLOCK_BEGIN}\n{BLOCK_END}\n"),
        ] {
            assert!(read_managed(&bad).unwrap_err().contains("damaged"), "{bad}");
            assert!(write_managed(&bad, &UpdateSettings::default()).is_err());
        }
        // A line the tool did not write is an error, never silently dropped on the next save.
        let odd = format!("{BLOCK_BEGIN}\nfirmware auto\n{BLOCK_END}\n");
        assert!(read_managed(&odd).unwrap_err().contains("does not understand"));
        assert!(read_managed(&format!("{BLOCK_BEGIN}\nhold libfoo*\n{BLOCK_END}\n")).is_err(), "a glob is not a package lock");
        assert!(read_managed(&format!("{BLOCK_BEGIN}\nskip-stage upgrade\n{BLOCK_END}\n")).is_err(), "the upgrade stage cannot be skipped");
    }

    #[test]
    fn package_states_match_a_name_with_or_without_its_architecture_and_ignore_what_is_not_installed() {
        use crate::testing::ScriptedHost;
        let q = |names: &str| format!("dpkg-query -W {PACKAGE_STATE_FORMAT} {names}");
        let host = ScriptedHost::healthy().stdout(
            &q("libc6:i386 libc6 curl gone cfg"),
            "ii \tlibc6\ti386\t2.39-0ubuntu8\nii \tlibc6\tamd64\t2.39-0ubuntu9\nii \tcurl\tamd64\t8.5.0-2\nrc \tcfg\tamd64\t1.0\nhi \tgone\tamd64\t1.0\n",
        );
        let names: Vec<PackageName> =
            ["libc6:i386", "libc6", "curl", "gone", "cfg"].iter().map(|n| PackageName::new(*n).unwrap()).collect();
        let got: Vec<Option<String>> = package_states(&host, &names).into_iter().map(|s| s.installed).collect();
        assert_eq!(got[0].as_deref(), Some("2.39-0ubuntu8"), "the architecture named is the one reported");
        assert_eq!(got[1].as_deref(), Some("2.39-0ubuntu8"), "a bare name takes the first line dpkg printed");
        assert_eq!(got[2].as_deref(), Some("8.5.0-2"));
        assert_eq!(
            (got[3].as_deref(), got[4].as_deref()),
            (None, None),
            "on hold but not installed, and configuration-only, are not installed"
        );
        // One package: a package that is only configuration files is not "installed at a version".
        let host = ScriptedHost::healthy().stdout(&q("cfg"), "rc \tcfg\tamd64\t1.0\n");
        assert_eq!(installed_version(&host, "cfg"), None);
        assert_eq!(installed_version(&host, "not a name"), None);
    }

    #[test]
    fn held_packages_are_matched_with_or_without_an_architecture() {
        let held: std::collections::HashSet<String> = ["curl".to_string(), "libc6:i386".to_string()].into();
        assert!(is_held(&held, "curl") && is_held(&held, "curl:amd64"));
        assert!(is_held(&held, "libc6:i386") && is_held(&held, "libc6"));
        assert!(!is_held(&held, "libc6:amd64"), "the other architecture is not the one on hold");
        assert!(!is_held(&held, "wget"));
    }

    #[test]
    fn the_revision_follows_the_text() {
        assert_eq!(text_revision("a"), text_revision("a"));
        assert_ne!(text_revision("a"), text_revision("a\n"));
        assert_eq!(text_revision("").len(), 16);
    }
}
