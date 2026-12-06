//! Validation: the zone-free rules of `overseer_proto::schedule::findings` plus the rules that need a time zone data
//! source or the clock reading: the zone itself, a `once` in the past, a window on an interval rule.

use crate::zone::{Epoch, ZoneError, ZoneRules, ZoneSource, instant_of};
use overseer_proto::schedule::findings::{Finding, FindingCode, quoted, tz_name_ok};
use overseer_proto::schedule::preview::Computed;
use overseer_proto::schedule::{LocalDateTime, Rule, Schedule};
use std::sync::Arc;

pub struct ValidateContext<'a> {
    /// The clock reading (unix seconds); the crate itself never reads a clock.
    pub now: Epoch,
    pub zones: &'a dyn ZoneSource,
    pub computed_by: Computed,
}

impl ValidateContext<'_> {
    pub(crate) fn where_(&self) -> &'static str {
        match self.computed_by {
            Computed::Host => "server",
            Computed::Local => "computer",
        }
    }
}

/// The zone a schedule's `tz` means, or the finding that says why there is none. `host` asks the source for its own.
pub(crate) fn resolve_zone(s: &Schedule, ctx: &ValidateContext<'_>) -> Result<(Arc<dyn ZoneRules>, String), Finding> {
    let tz = s.when.tz.as_str();
    let w = ctx.where_();
    let path = "/when/tz";
    let name = if tz == "host" {
        ctx.zones.host_zone().map_err(|_| {
            Finding::error(FindingCode::HostZoneUnknown, path, format!("this {w}'s time zone could not be read; choose a zone by name"))
        })?
    } else if tz_name_ok(tz) {
        tz.to_string()
    } else {
        // Already reported by the zone-free rules.
        return Err(Finding::error(FindingCode::TzInvalid, path, String::new()));
    };
    match ctx.zones.zone(&name) {
        Ok(z) => Ok((z, name)),
        Err(ZoneError::WrongCase { given, canonical }) => {
            Err(Finding::error(FindingCode::TzCase, path, format!("write the time zone as {canonical}, not {given}")))
        }
        Err(ZoneError::NoData) => {
            Err(Finding::error(FindingCode::TzUnavailable, path, format!("no time zone data was found on this {w}; only UTC can be used")))
        }
        Err(ZoneError::HostUnknown) => Err(Finding::error(
            FindingCode::HostZoneUnknown,
            path,
            format!("this {w}'s time zone could not be read; choose a zone by name"),
        )),
        Err(ZoneError::BadName { .. }) => Err(Finding::error(FindingCode::TzInvalid, path, String::new())),
        Err(ZoneError::Unknown { .. }) => {
            Err(Finding::error(FindingCode::TzUnknown, path, format!("this {w} has no time zone named {}", quoted(&name))))
        }
    }
}

/// Every error, warning and note about the document that does not need a search. Ordered as the design's catalogue.
pub fn validate(s: &Schedule, ctx: &ValidateContext<'_>) -> Vec<Finding> {
    let mut out = s.static_findings();
    let zone = match resolve_zone(s, ctx) {
        Ok((z, name)) => Some((z, name)),
        Err(f) => {
            // `TzInvalid` with no text is the zone-free rule's job (already in `out`).
            if !f.message.is_empty() {
                out.push(f);
            }
            None
        }
    };
    if let (Some((zone, name)), Rule::Once { on, at }) = (&zone, &s.when.rule)
        && let Some(latest) = at.iter().max()
        && instant_of(zone.as_ref(), LocalDateTime { date: *on, time: *latest }).0 <= ctx.now
    {
        out.push(Finding::error(
            FindingCode::OncePast,
            "/when/rule/on",
            format!("{on} {latest} has already passed in {name}; choose a time in the future"),
        ));
    }
    if matches!(s.when.rule, Rule::Interval { .. }) && s.when.window.is_some() {
        out.push(Finding::info(
            FindingCode::WindowInterval,
            "/when/window",
            "runs of an interval rule that fall outside the window are skipped",
        ));
    }
    if s.when.tz == "host" && zone.is_some() && ctx.computed_by == Computed::Local {
        out.push(Finding::info(
            FindingCode::HostZoneIsLocal,
            "/when/tz",
            "the time zone \"host\" was read from this computer, not from the server",
        ));
    }
    // Catalogue order: a stable sort by code keeps each rule's own findings in the order they were found.
    out.sort_by_key(|f| f.code as u8);
    out
}
