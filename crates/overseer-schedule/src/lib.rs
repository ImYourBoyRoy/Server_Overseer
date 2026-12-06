//! Schedule calendar maths for Server Overseer: the next runs of a schedule rule in a time zone (daylight-saving gaps
//! and folds, an interval counted in elapsed time, a window that may cross midnight, blackout dates, a deterministic
//! random delay), the plain-language sentence, and validation with a time-zone data source.
//!
//! The document and wire types live in `overseer_proto::schedule`. This crate has no clock and no I/O of its own: the
//! caller passes `now`, and the one module that touches the machine's tz data is `zone_jiff.rs` (a test greps the
//! rest). `docs/SCHEDULES.md` is the design; `docs/SCH1_PLAN.md` is how this slice was planned.

#![forbid(unsafe_code)]

pub mod golden;
pub mod jitter;
pub mod preview;
pub mod search;
pub mod sentence;
mod slots;
pub mod time;
pub mod validate;
pub mod zone;
#[cfg(feature = "zones")]
pub mod zone_jiff;

pub use jitter::{Salt, jitter_delay};
pub use preview::{PreviewRequest, preview};
pub use search::{SearchInput, SearchOutput, next_runs};
pub use sentence::{jitter_phrase, minutes_phrase, sentence};
pub use time::{format_utc, parse_instant, window_bounds};
pub use validate::{ValidateContext, validate};
pub use zone::{
    Epoch, FixtureZone, FixtureZones, OffsetInfo, Resolution, SlotKind, UtcZone, ZoneError, ZoneRules, ZoneSource, ZoneSourceReport,
    instant_of,
};
#[cfg(feature = "zones")]
pub use zone_jiff::JiffZones;
