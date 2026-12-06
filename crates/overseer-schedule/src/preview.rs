//! Assembling the preview: validate, resolve the zone, search, and turn what the search found into the reply, notes
//! and findings included. Total: every failure is a finding.

use crate::search::{SearchInput, next_runs};
use crate::sentence::{sentence, zone_label};
use crate::time::format_utc;
use crate::validate::{ValidateContext, resolve_zone, validate};
use crate::zone::{Epoch, ZoneSource};
use overseer_proto::schedule::consts::{PREVIEW_COUNT, PREVIEW_MAX_FINDINGS, SEARCH_MAX_CANDIDATES, SEARCH_MAX_DAYS};
use overseer_proto::schedule::findings::{Finding, FindingCode, Severity};
use overseer_proto::schedule::preview::{
    Computed, NeverFires, NeverReason, PreviewItem, RunNote, SchedulePreview, SearchStats, Stop, ZoneReport, ZoneSourceKind,
};
use overseer_proto::schedule::{Schedule, SkipReason};

pub struct PreviewRequest<'a> {
    pub schedule: &'a Schedule,
    /// 1 to 20 (clamped).
    pub count: u8,
    /// Absent: `now`.
    pub from: Option<Epoch>,
    pub now: Epoch,
    pub computed_by: Computed,
    /// Findings from checks only the evaluating server can make (a task the policy does not have). They take part
    /// in `valid` like the others.
    pub extra_findings: &'a [Finding],
}

fn date_of(key: &str) -> &str {
    key.split('T').next().unwrap_or(key)
}

fn time_of(key: &str) -> &str {
    key.split_once('T').map_or(key, |(_, t)| t)
}

fn join_and(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [a] => (*a).to_string(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// Keep the errors, then the warnings, then the notes, until [`PREVIEW_MAX_FINDINGS`]; relative order is preserved.
fn cap_findings(findings: Vec<Finding>) -> Vec<Finding> {
    if findings.len() <= PREVIEW_MAX_FINDINGS {
        return findings;
    }
    let mut keep = vec![false; findings.len()];
    let mut left = PREVIEW_MAX_FINDINGS;
    for sev in [Severity::Error, Severity::Warning, Severity::Info] {
        for (i, f) in findings.iter().enumerate() {
            if f.severity == sev && left > 0 {
                keep[i] = true;
                left -= 1;
            }
        }
    }
    findings.into_iter().zip(keep).filter_map(|(f, k)| k.then_some(f)).collect()
}

pub fn preview(zones: &dyn ZoneSource, req: &PreviewRequest<'_>) -> SchedulePreview {
    let s = req.schedule;
    let ctx = ValidateContext { now: req.now, zones, computed_by: req.computed_by };
    let mut findings = validate(s, &ctx);
    findings.extend(req.extra_findings.iter().cloned());
    let valid = !findings.iter().any(|f| f.severity == Severity::Error);
    let from = req.from.unwrap_or(req.now);
    let report = zones.report();
    let host_zone = zones.host_zone().ok();
    let resolved = resolve_zone(s, &ctx).ok();
    let zone_name = resolved.as_ref().map(|(_, n)| n.clone());
    let zone = Some(ZoneReport {
        name: zone_name.clone().unwrap_or_default(),
        host_zone,
        source: if s.when.tz == "UTC" { ZoneSourceKind::None } else { report.kind },
        tzdata_version: if s.when.tz == "UTC" { None } else { report.version.clone() },
    });

    let mut items = Vec::new();
    let mut runs = 0u32;
    let mut more = false;
    let mut never_fires = None;
    let mut search = SearchStats { examined: 0, days: 0, stop: Stop::NoMoreSlots };
    let mut sentence_text = None;

    if let (true, Some((rules, name))) = (valid, resolved.as_ref()) {
        let out = next_runs(&SearchInput {
            schedule: s,
            zone: rules.as_ref(),
            from,
            count: req.count.clamp(PREVIEW_COUNT.0, PREVIEW_COUNT.1) as usize,
        });
        search = SearchStats { examined: out.examined, days: out.days, stop: out.stop };
        runs = out.runs as u32;
        more = out.stop == Stop::Count;
        sentence_text = Some(sentence(s, &zone_label(&s.when.tz, Some(name))));
        if out.runs == 0 {
            let (reason, message) = if out.skipped_blackout > 0 && out.skipped_blackout >= out.skipped_window {
                (NeverReason::Blackouts, format!("every run in the next {SEARCH_MAX_DAYS} days falls in a blackout period"))
            } else if out.skipped_window > 0 {
                (NeverReason::Window, format!("every run in the next {SEARCH_MAX_DAYS} days falls outside the window"))
            } else if out.stop == Stop::NoMoreSlots {
                (NeverReason::RuleEnded, format!("this schedule has no run after {}", format_utc(from)))
            } else {
                (
                    NeverReason::SearchLimit,
                    format!(
                        "no run was found in the next {SEARCH_MAX_DAYS} days or among {SEARCH_MAX_CANDIDATES} candidate times; check the rule"
                    ),
                )
            };
            findings.push(Finding::warning(FindingCode::NeverFires, "/when", message.clone()));
            never_fires = Some(NeverFires { reason, message });
        }
        if s.when.tz != "UTC" && report.kind != ZoneSourceKind::None {
            let source = if report.kind == ZoneSourceKind::System { "system" } else { "bundled" };
            let msg = match &report.version {
                Some(v) => format!("time zone data: {source} {v}"),
                None => format!("time zone data: {source}"),
            };
            findings.push(Finding::info(FindingCode::ZoneData, "/when/tz", msg));
        }
        for item in &out.items {
            match item {
                PreviewItem::Run(r) => {
                    for note in &r.notes {
                        match note {
                            RunNote::Gap { asked } => {
                                let date = date_of(&r.slot);
                                // `local_due` is `YYYY-MM-DDTHH:MM:SS`; never cut it at a fixed place without checking.
                                let hm = r.local_due.get(11..16).unwrap_or("");
                                let local = if r.local_due.starts_with(date) {
                                    hm.to_string()
                                } else {
                                    format!("{} {hm}", r.local_due.get(..10).unwrap_or(&r.local_due))
                                };
                                findings.push(Finding::info(
                                    FindingCode::GapSlot,
                                    "/when/rule",
                                    format!("{date} {asked} does not exist in {name} (clocks go forward); it runs at {local} instead"),
                                ));
                            }
                            RunNote::Fold => findings.push(Finding::info(
                                FindingCode::FoldSlot,
                                "/when/rule",
                                format!(
                                    "{} {} happens twice in {name} (clocks go back); it runs once, at the first one",
                                    date_of(&r.slot),
                                    time_of(&r.slot)
                                ),
                            )),
                            RunNote::Merged { with } => {
                                let mut all: Vec<&str> = vec![time_of(&r.slot)];
                                all.extend(with.iter().map(|k| time_of(k)));
                                findings.push(Finding::info(
                                    FindingCode::MergedSlots,
                                    "/when/rule",
                                    format!("{} fall on the same moment on {}; they run once", join_and(&all), date_of(&r.slot)),
                                ));
                            }
                            _ => {}
                        }
                    }
                }
                PreviewItem::Skipped(p) => {
                    if p.reason == SkipReason::Window && p.notes.contains(&RunNote::EmptyWindowDay) {
                        findings.push(Finding::info(
                            FindingCode::WindowEmptyDay,
                            "/when/window",
                            format!("on {} the clock change leaves the window empty; that run is skipped", date_of(&p.first_slot)),
                        ));
                    }
                }
            }
        }
        items = out.items;
    }

    // Each message once, in the catalogue's order, within the reply's limit.
    findings.sort_by_key(|f| f.code as u8);
    findings.dedup_by(|a, b| a.code == b.code && a.path == b.path && a.message == b.message);
    let findings = cap_findings(findings);
    SchedulePreview {
        valid,
        computed_by: req.computed_by,
        now: req.now,
        from,
        zone,
        sentence: if valid { sentence_text } else { None },
        findings,
        items,
        runs,
        more,
        never_fires,
        search,
        content_hash: valid.then(|| s.content_hash()),
    }
}
