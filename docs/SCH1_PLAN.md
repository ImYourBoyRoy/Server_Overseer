# ./docs/SCH1_PLAN.md
# SCH-1 (schedule preview): the buildable implementation plan

Status: **built (2026-12-06), against fakes only; nothing touched a real host.** The plan below is kept as written; where building disagreed with it, the deviations are listed in this file's closing section "Built: deviations". Written by a design agent against `docs/SCHEDULES.md` (889 lines, accepted by the owner)
and the code as it stands today. It changes no code and does not edit `docs/SCHEDULES.md`; section 10 lists the edits that
document needs. Nothing here touched a host. The only things run were read-only: `cargo info`, `cargo tree --offline`, `zdump`,
and a throwaway spike crate in the session scratchpad (outside this repository) that built `jiff` offline.

Legend: **[code]** was read in this repository (symbols are cited, not line numbers, because another session is editing);
**[run]** was observed by running something on this machine on 2026-12-06; **[inference]** is reasoning that was not checked;
**[decision]** is this plan's own choice, so a developer never has to ask.

## 0. Scope

SCH-1 is the first slice of `docs/SCHEDULES.md` section 8.2: a pure calendar crate, a read-only `ScheduleDryRun` operation for
**candidate** documents, `overseer schedule preview --file`, and a preview in the app. No store, no clock thread, no job, no
mutation, nothing new for the host to keep. Everything after it (the store, firing, steps that run) is SCH-2 and later.

| Requirement (`docs/REQUIREMENTS.md`) | In SCH-1 | Out (later slice) |
|---|---|---|
| K5 schedule builder, enforced by the daemon | the document model, its validation, the plain-language sentence, the next-runs preview (R7 "see before saving"), a preview-only builder in the app | the store, the tick loop, firing, run records, saving (SCH-2), restart and reboot execution (SCH-3) |
| K6 replicate between servers | nothing (only the content hash that SCH-4 will compare is fixed now) | templates, drift, push (SCH-4) |
| K7 per-device update settings | how an `apply` step relates to them (section 1.3) | nothing |

Done means: the exit criteria in `docs/SCHEDULES.md` 8.2 (rows 1 to 17 and 23 to 24 pass; property tests pass and a fuzz target
runs clean; the preview in the app equals the CLI for the same file; no executor state is changed) **plus** section 7's DST rows for
a northern and a southern zone, `cargo test --workspace`, `pnpm run check`, `pnpm test`, `cargo test --lib` in `app/src-tauri`,
`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (CI runs both) and `cargo deny check` for both trees.

## 1. Contradictions, gaps and ambiguities in `docs/SCHEDULES.md`, with resolutions

### 1.1 Inside the document (sections 2, 2.4, 2.5, 6 and the tests of 8.1)

| # | Where | Problem | Resolution [decision] |
|---|---|---|---|
| I1 | 2.1 jitter vs 8.1 row 15 | "cap is `min(jitter, window_end - at)`" gives 5400 s for `at` 03:30, window 03:00-05:00, but the same row says every fire is in the half-open range `[03:30, 05:00)`. A delay of exactly 5400 s lands on the window's closing instant, outside the window. | The window is half-open `[from, to)`. The cap is `min(jitter_secs, window_end - base - 1)` in seconds on that day, so the row's value is **5399**. Test `row15` asserts 5399. |
| I2 | 2.1 jitter | Jitter up to 21600 s on an `interval` of 60 minutes, or on two `at` values 30 minutes apart, lets slot N+1 fire before slot N. "Strictly increasing instants" (8.1 property) then fails. | Two guards. Static: `jitter_secs` must be shorter than the nominal spacing between runs (finding `jitter_spacing`). Dynamic safety net: the cap of a slot is also `<= next_nominal_slot - base - 1`, so fire instants are strictly increasing on every day, including DST days. |
| I3 | 2.1 `at` | "1 to 4 sorted unique" does not say whether the daemon sorts or refuses; the canonical hash needs one form. Also two `at` values can collapse to one instant (row 8) and the doc does not say which `slot_key` the merged run carries. | **Refuse** unsorted or repeated lists (finding `at_order`); the builder and `Schedule::normalized()` sort first. Same rule for `on`, `days`, `skip`. A merged run carries the key of the earliest `at` and a `Merged` note naming the others. |
| I4 | 2.1 window | "may cross midnight", "every `at` must lie inside it" and "judged on the resolved start instant" leave open: which date a window belongs to, closing-edge inclusion, what happens on a 23-hour or 25-hour day, and whether it applies to plan-only schedules. | `from > to` means it crosses midnight; `from == to` is refused. Half-open `[from, to)`. A slot at local `(D, t)` belongs to the window that **starts** on `D` when `t >= from` or the window does not cross midnight, else on `D-1`. The window's instants are `resolve(start_date, from)` and `resolve(start_date + (1 if crossing), to)` with the gap/overlap rules of 1.1 I5. The check on `at` values is a pure clock-time test (circular), zone free. The runtime check is on instants. A window that clock changes make empty skips the slot (`window_empty_day` note). The window applies to every schedule, plan-only ones included; the 30-minute minimum applies only when a step changes the server (`apply`, `restart_services`, `reboot`, `task`). |
| I5 | 2.5 gap and overlap | The rules are stated for `HH:MM` slots only. Not stated: what `anchor` of an interval, a window edge and a blackout do. | One function, `resolve_local`, for every local time: unique gives that instant; a **gap** gives the first instant after the gap (the transition instant, which is also right for a 30-minute gap and for a whole skipped day); a **fold** gives the first occurrence. It is non-decreasing in local time (a property test). |
| I6 | 2.5 vs row 14 | "After" is undefined at the boundary and for jitter: a slot at 03:30 with a 20-minute delay is still upcoming at 03:40. | A run is listed when its **latest possible** instant (`due + cap`) is strictly after `from`. A skipped slot is listed when its `due` is strictly after `from`. With zero jitter this is "strictly after". |
| I7 | 2.1 interval | `anchor` is "a local date-time" with no zone, no first-slot rule, no mention of an anchor far in the past (a 2000 anchor with a 60-minute step is 230,000 steps before today, so walking is a denial of service). Window, blackouts and jitter on an interval are unspecified. | `anchor` is `YYYY-MM-DDTHH:MM` in the schedule's zone, resolved by I5. Slots are `A + k * every_minutes * 60` s for `k >= 0` (never before the anchor), **found arithmetically** (`k = ceil((from - A) / step)`), key `anchor+k`. Blackouts judge the local date of the slot's instant. A window skips slots outside it. Jitter is capped by I2. |
| I8 | 2.1 monthly | The wire shape of `days` (numbers and `"last"` mixed) and `nth` (numbers and `"last"`) is not given; `days` and `nth` are "or" but nothing says both-or-neither is an error; `[28, "last"]` in February is one date. | `days: [1, 15, "last"]` (integers or the string `last`, increasing, `last` at the end, at most 29 entries) **or** `nth: 1|2|3|4|"last"` with `weekday`. Both or neither is `monthly_shape`. Dates are deduplicated per `(date, time)`. |
| I9 | 2.4.4 vs row 23 | "`once.on` must be a future date" can be date-level or instant-level, and "future" has no reference. | **Instant-level and strictly after `now`**, where `now` is a parameter (the pure crate has no clock). It is not checked against `--from`. A `once` slot that is in the future but inside a blackout is valid and "never fires". |
| I10 | 2.4.10 vs row 24 | "3660 days or 50,000 candidate dates": dates and candidates are different units, and "never fires" has several causes. | Two budgets: 3660 days from the search start date and 50,000 **candidate slots** (every slot examined, listed or skipped). The flag `never_fires` carries a reason: `rule_ended` (a finite rule has nothing after `from`), `blackouts`, `window`, or `search_limit`. Valid but a warning, never an error. |
| I11 | 2.1 limits vs 6.3 sentence | Defaults: `grace_minutes` 180 but `max_start_delay_minutes` 120, and a catch-up must satisfy both, so the default catch-up is 2 hours, yet the 6.3 sentence says "within 3 hours". `retry` defaults to 90 minutes, which breaks rule 7 when a person lowers `max_start_delay_minutes` below 90. | The sentence states the effective value `min(grace, max_start_delay)`. When `retry` is **omitted** its effective value is `{every 10, for min(90, max_start_delay)}`; an explicit value is checked strictly (`retry_too_long`); `null` means no retry. Owner decision 2 (section 9) offers to raise the default delay to 180 so the accepted "3 h" holds. |
| I12 | 2.3 hash | "SHA-256 of canonical JSON of every client-settable field" is ambiguous when a default is omitted versus written, when a set is ordered differently, or when `origin` and the daemon fields are present. | The hash is over the **fully defaulted** document (every field written, defaults filled) with `origin`, `revision`, `hash`, `edited_by`, `edited_at` removed, sorted object keys, no whitespace, integers only, lists in the strict order of I3. `"sha256:"` plus 64 lowercase hex. Sorting is done by the code, not left to `serde_json`'s map (the app's dependency tree is free to switch it to insertion order). |
| I13 | 2.1 and 2.4.3 time zone | Case, aliases, path-like names and "host" are not pinned. This machine's tzdata has no `US/Central` [run], so an alias a person types may not exist on a given host. | `UTC` always resolves, with no data. `host` means "the zone the evaluating computer reports". Any other name must match the data's canonical case exactly (the library finds names case-insensitively, so the code compares `iana_name`; finding `tz_case`). Names must be `A-Za-z0-9_+-/`, at most 64, no leading or trailing `/`, no empty segment (so no `..` and no path). Unknown names are `tz_unknown`. No alias translation. |
| I14 | 2.4.1 and 2.4.2 | Slug "same as task ids": `slug()` requires the first character to be a lowercase letter or digit; "16 schedules" cannot be checked without a store; `blackouts[].why` has no limit; no rule says a blackout list is ordered. | Same `slug` rule (first character letter or digit), 40 characters. The 16 limit is SCH-2. `why`: 0 to 80 plain characters. Blackouts: sorted by `from`, not overlapping, each `from <= to`, at most 366 days inclusive, years 2000 to 2099 (all dates, everywhere). |
| I15 | 2.1 steps table, 2.4.6 | Order and multiplicity are underspecified: `plan` position, repeated `plan` or `restart_services`, where `task` may sit, "restart_services is before reboot" is implied by "reboot is last". | `plan` only first; one each of `plan`, `apply`, `restart_services`, `reboot`; `task` ids unique and allowed anywhere before `reboot`; at most 6 steps. `reboot` last and needs a window and `max_reboots_per_7d`. A step "changes the server" for the window rule when it is `apply`, `restart_services`, `reboot` or `task`. |
| I16 | 2.4 | "enforced by the protocol crate" would turn every draft mistake into a decode-time `Invalid` frame, and the preview exists to explain mistakes. | Split: the protocol's `check_limits` enforces **bounds only** (sizes, counts, `count 1..20`) so an oversized request is refused cheaply; every rule of 2.4 is a **finding** in the reply, with a path and an exact text. Only a document that is not the right JSON shape (unknown field, wrong type, bad `HH:MM`, bad date) fails at decode, with serde's own message. |
| I17 | 4.1 `ScheduleDryRun` | The reply is said to contain conflicts with other schedules and a "right now" guard check; with no store and no tick loop those have no source in SCH-1. | Deferred to SCH-2, where the same guard functions the tick loop uses will exist (building a copy now would be thrown away). The builder's "Right now" line in SCH-1 reads the app's existing poll (`status.held`, `busyNow`). |
| I18 | 2.1 `host` zone | "re-read each tick" is SCH-2. For a preview, `host` needs a value from the caller. | The evaluator takes the host's zone name from its `ZoneSource`. Unreadable gives `host_zone_unknown`. The CLI flag `--zone Z` supplies that name and is an error for a document whose `tz` is not `host`. |
| I19 | 2.2 and 4.3 examples | The run record's `due_utc` 1796718600 is 08:30Z, not 09:30Z (03:30 CST is 1796722200); the audit lines' `ts` is before the slot. 6.3's warning examples name Sunday 14 March 2027 and Monday 8 March 2027 for a Tuesday/Thursday schedule. | Illustrative only. They are not vectors. Section 7's expected values come from `zdump` and the spike, not from the doc's examples. |
| I20 | 2.1 versioning | The document says "(version 1)" but carries no version field. | No field. Capability is the `features` string `schedule-preview/1` (1.2 C3); any later field is additive with a default, and an older daemon refuses unknown fields (`deny_unknown_fields`), which fails safe. |
| I21 | 2.1 jitter hash | `SHA-256(host_salt ‖ id ‖ slot_key)` concatenates without separators, so different (id, slot) pairs can collide. The preview has no salt. | `SHA-256(salt[16] ‖ 0x00 ‖ id ‖ 0x00 ‖ slot_key)`, first 8 bytes big-endian, modulo `cap + 1`. The preview shows the **range** `[due, due + cap]` (there is no salt before SCH-2), never an instant. |
| I22 | 8.1 row 3 to 8 "h" | Rows were "worked out by hand and must be confirmed". | Confirmed in this plan: all of rows 3 to 8 match `zdump -v` and the spike's results from both the system tzdata and the bundled data (both are tzdata 2026f) [run]. |
| I23 | 2.5 `once` and `from` | After a `once` fired, there is "no more"; the doc does not say how that looks. | Zero runs and `never_fires.reason = rule_ended` (an informational warning). |

### 1.2 The document against the current code

| # | Doc statement | Code today | Resolution |
|---|---|---|---|
| C1 | Steps `restart_services` and `reboot` "need the 3.x tool until E3"; rule 2.4.8 flags `needs_attention` with the `require_engine` message; SCH-3 "requires E3 or keeps the `require_engine` gate"; guard table row "No Python, no `update-clean`" mentions it. | **Stale.** `require_engine` no longer exists anywhere in `crates/` (E4, 2026-12-06, `docs/ENGINE_PORT.md`); restart and reboot run in the engine. [code: grep found no match] | Delete rule 2.4.8 and every "3.x tool" note. Nothing in SCH-1 gates on a tool. |
| C2 | `Apply{All}` is the unattended run. | `Operation::Apply { scope, options: RunOptions }` exists. | The `apply` step carries `options` (1.3). |
| C3 | `StatusInfo` gains `features: Vec<String>` with `"schedules/1"`. | `StatusInfo` has no `features` field [code]. The app detects an old daemon by `ErrorCode::Invalid` (`settingsSupported`), which is also what a mistyped field returns. | Add `features: Vec<String>` (`#[serde(default)]`) in SCH-1 with `"schedule-preview/1"`. `"schedules/1"` joins in SCH-2 for the store operations. The app tests for the string, not for `Invalid`. |
| C4 | A new operation is mutating by default. | `is_mutating` is a negative list [code]; a new variant is mutating unless listed. | `ScheduleDryRun` is added to the read list and the test that enumerates the sets is extended. |
| C5 | `class_of` returns `None` for schedule operations. | `class_of` ends in `_ => None` [code]; the MCP `tools()` list is written by hand [code]. | No change. SCH-1 pins both with tests (section 7.7). |
| C6 | Tokens "in `app/src/app.css`". | The file is deleted; tokens are `app/src/styles/tokens.css` [code: `git status` shows it removed]. | Edit 6's intro. |
| C7 | The app "calls the daemon". | `daemon_call(id, op: Operation)` is generic in the Tauri backend [code], so a new operation needs no new command for the host path. Only the local fallback needs one. | One Tauri command (`schedule_preview_local`). |
| C8 | "Executor tests run on a fixture host." | True: `FixtureHost`, and three test files build `Config` as a struct literal [code: `exec_flow.rs`, `cli.rs`, `chain.rs`]. | Adding two `Config` fields touches those three literals (section 8). |
| C9 | `--from`, `--zone` | Not in the doc's 4.5. | Added to `preview` (section 6). |
| C10 | No fuzz target exists although `docs/DESIGN.md` P2 promises "fuzzing on the operation parser" [code: no `fuzz/` directory]. `cargo fuzz` is not installed and only stable toolchains exist [run]. | | Section 7.9 and owner decision 4. |

### 1.3 How a scheduled `apply` relates to the saved update settings (K7)

[code] The engine already treats the device's saved settings as **floors that a run can tighten and never loosen**: in
`overseer-engine/src/lib.rs` the run's options are combined as `opts.full &= !policy.safe_upgrade()` and
`opts.clean_all_cache &= !policy.autoclean()`; in `apply.rs` a stage is skipped when it is in `opts.skip` **or** in
`policy.skip_stages`. The saved settings (`UpdateSettings`: `upgrade_mode`, `cache_clean`, `skip`, `locks`, plus the file's own
hand-written rules) live in the host's policy file, so they apply to every run, a scheduled one included.

[decision]

- The schedule's `apply` step has an optional `options: RunOptions` (same type and same JSON as `Apply`/`Plan`, default omitted).
  Effective behaviour of a scheduled run is the union: saved settings and file rules, then the step's options. A schedule can ask
  for a safe upgrade or extra skipped stages for its own runs; it can never make a run less careful than the device's settings.
  Package locks are never in the schedule: they are the device's, and the engine already honours them.
- `plan` has no options: a `plan` step runs with the options of the schedule's `apply` step when there is one (so the plan
  describes what the apply will do), else the defaults.
- The sentence states the step's own options (`installs updates (safe upgrade, skip snap-prune)`). The preview does **not**
  claim to know the device's floors in SCH-1 (it has no store and does not read the policy file); the builder shows them from the
  app's existing `deviceFloors` helper, which already reads `GetUpdateSettings`. [inference: `deviceFloors` is in `derive.ts`
  and used by the Updates tab; reuse is expected to be direct]
- Locks and "scope" are not schedulable (`Packages` scope stays unschedulable, as the doc says).
- This adds `options` to the data model the owner accepted. It is owner decision 3.

## 2. The time-zone decision (open question 8)

### 2.1 What the pure crate needs

For a zone and a local date and time: one of **unique instant**, **gap** (and the first instant after it) or **fold** (and both
instants); the offset and abbreviation at an instant; the zone's name; and the host's own zone. Rules must be right past the
tzdata's last explicit transition (2037 in "fat" files; slim files hold only a POSIX-TZ footer).

### 2.2 Options, with evidence

| Option | Evidence | Verdict |
|---|---|---|
| **A. `jiff` 1.x** (system tzdata through `TimeZoneDatabase::from_dir`/`from_env`, bundled data as the fallback) | Registry here has `jiff` 1.1.0 (latest), 1.0.3 and 0.2.46. 1.1.0: edition 2024, MSRV 1.85 (workspace 1.100), license `Unlicense OR MIT` (both on the `deny.toml` allow list), `build = false` (no build script, no C), default features `std, tz-system, tz-fat, tzdb-bundle-platform, tzdb-zoneinfo, tzdb-concatenated`. `from_env()` tries system zoneinfo, then concatenated, then bundled **only if** `tzdb-bundle-always` (or the platform bundle on Windows) is enabled [code: `jiff-1.1.0/src/tz/db/mod.rs`]. `AmbiguousOffset::{Unambiguous, Gap{before, after}, Fold{before, after}}` and `TimeZone::following(ts)` give exactly the gap/fold data needed. **Already in the app tree**: `app/src-tauri/Cargo.lock` carries `jiff` 0.2.46 and 1.0.3 through `serde_with` [code]; the workspace has no calendar crate today. Bundled data is one 207,040-byte file, tzdata **2026f** (`jiff_tzdb::VERSION`), the same version as this machine's `tzdata` package [run]. | **Recommended.** |
| B. `chrono-tz` | **Not in the local registry cache** (`cargo info chrono-tz --offline` fails) [run], so it could not be built or measured here. `chrono` 0.4.45 is in the app tree, and `deny.toml` lists `chrono` among the "unmaintained" notices [code]. By upstream design (inference) it compiles the database into the binary at build time and never reads the host's tzdata, so freshness is tied to its releases and the daemon would answer from different data than the host's own. Gap/fold would still need a hand-written "first instant after the gap". | Not recommended. |
| C. Read `/usr/share/zoneinfo` directly with a hand-written TZif reader | This machine's `America/Chicago` is a "fat" 3,592-byte file with transitions to 2037 and the footer `CST6CDT,M3.2.0,M11.1.0` [run]; upstream and other distributions default to "slim" files, which hold only the footer for future dates, so a **POSIX-TZ footer evaluator is mandatory**, not optional. Estimate 500 to 700 lines plus tests (inference). No answer for Windows (no zoneinfo), so bundling data (and the freshness chore) returns anyway. The code would parse system files **as root**. | Not recommended: it re-implements what `jiff` does and adds a root-side parser we would own. |
| D. Shell out to `zdump`/`date` | A root executor must not run command text for this; absent on Windows and not guaranteed on macOS. | Rejected. |
| E. Embedded database only (`jiff-tzdb` alone or our own copy) | Deterministic, but ignores a host's updated tzdata (a government rule change the host already has) until our next release. | Use only as the fallback of A. |

### 2.3 Spike results [run] (scratchpad crate, not in the repository; `jiff` `=1.0.3`)

`jiff` 1.1.0 could not be built **offline** here: `jiff-static 1.1.0` (an inert `cfg(any())` dependency that Cargo still downloads)
is not in the cache, while 1.0.3 is. A developer therefore needs one online `cargo fetch` after the dependency is approved.

- Rows 3 to 8 of the doc's table, evaluated by "gap gives `following(earlier())`, fold gives `earlier()`", matched `zdump -v`
  exactly, with `TimeZoneDatabase::from_dir("/usr/share/zoneinfo")` **and** with `TimeZoneDatabase::bundled()`:
  Chicago 2026-03-08 02:30 gives 08:00:00Z; 03:30 gives 08:30:00Z; 2026-11-01 01:30 gives 06:30:00Z; London 2026-03-29 01:30
  gives 01:00:00Z; 2026-10-25 01:30 gives 00:30:00Z; Chicago 02:15 and 02:45 on 2026-03-08 both give 08:00:00Z.
- Southern zone: `Australia/Sydney` 2026-10-04 02:30 (gap) gives 2026-10-03T16:00:00Z; 2026-04-05 02:30 (fold) gives
  2026-04-04T15:30:00Z. `Australia/Lord_Howe` 2026-10-04 02:15 (30-minute DST) gives 2026-10-03T15:30:00Z. All agree with `zdump`.
- Lookup is case-insensitive (`america/chicago` resolves to `iana_name() == "America/Chicago"`), so the code must compare names
  (I13). `Mars/Base` and `../etc/passwd` are errors. `US/Central` is **not found** in this host's system data.
- Static musl x86_64 release binaries (opt 3, LTO, strip, `panic = abort`): empty program 390 KB; with `jiff` and system data only
  754 KB (+364 KB); with `jiff` and bundled data 1,037 KB (+647 KB, of which about 283 KB is the bundle and the spike's printing).
  The existing static binaries are `overseer-exec` 3.5 MB, `overseer` 2.2 MB, `overseerd` 1.4 MB [run: `dist/`].
- Not examined: CPU cost of 50,000 lookups (estimate 0.05 to 0.25 s, inference), `jiff` behaviour on Windows and macOS (the
  Windows path uses the platform bundle by design; not built here), Europe/Dublin parity between bundled "rearguard" data and a
  system file (jiff documents the difference; `Europe/Dublin` is excluded from the cross-source property test).
- `jiff` itself contains `unsafe` in six files (formatting, Windows and Android system-zone code, `timezone.rs`) [run: grep]. Our
  crates `#![forbid(unsafe_code)]`.

### 2.4 Recommendation and what the owner must approve

**Use `jiff` 1.x behind a small trait**, so the algorithms are tested without tz data and a later change of library touches one
adapter file. Source order: the system directory first (the executor uses the fixed path `/usr/share/zoneinfo`, never an
environment variable; the CLI and app use `TimeZoneDatabase::from_env()` which honours `TZDIR`), then the bundled data, and the
reply says which one answered and its tzdata version (read from `<dir>/tzdata.zi`'s first line when present, as this host's file
reads `# version 2026f`; `jiff_tzdb::VERSION` for the bundle).

Does the **root executor need it in SCH-1?** Only to answer `ScheduleDryRun` with the target host's own data and zone, which is
what makes a preview authoritative (docs 5.4 step 4 uses it for replication) and exercises the dependency in root once, read-only
and with nothing at stake, before any clock exists. SCH-2 needs it there anyway. [decision] Link it in SCH-1. The fallback if the
owner declines a root dependency: ship SCH-1 without the operation (the CLI `--local` and the app's local path still work with the
client's data, labelled "computed here, not by the server") and move `ScheduleDryRun` to SCH-2; every other deliverable is unchanged.

The owner must approve, exactly:

1. Adding the third-party crate `jiff` 1.x (`Unlicense OR MIT`, one maintainer, no C, no build script) to the daemon workspace,
   so it runs inside the **root** `overseer-exec` (to parse root-owned tz files and answer preview requests), the CLI and the app.
2. The **bundled-data fallback** (feature `bundled-tzdb`, default on): +about 283 KB in each of the three binaries; without it a
   host without tzdata can use only `UTC` and the preview says so.
3. A freshness duty: refresh `jiff-tzdb` (`cargo update -p jiff-tzdb`, then `cargo deny check`) before each release and record the
   tzdata version in the `docs/BUILD.md` versions table.
4. One online `cargo fetch` on the build machine (offline builds lack `jiff-static 1.1.0`).

## 3. Crate layout

### 3.1 Which crate owns what [decision]

`overseer-proto` owns the **document and wire types, the constants, the civil-date primitives and the zone-free validation**,
like `policy.rs` and `settings.rs` do today. `overseer-schedule` owns **everything that needs a time zone or a search**.
Reason: the `apply` step embeds `RunOptions` and `SkipStage`, which live in `overseer-proto`; a pure crate that owned the
document would depend on proto while proto needs the document for `Operation::ScheduleDryRun`, a cycle. The pure crate depends
on proto (tokio comes along as a compile-time dependency of proto only; the schedule code uses none of it).

```
crates/overseer-proto/src/schedule/        (new module, `pub mod schedule;` in lib.rs)
  mod.rs        Schedule, When, Rule, Step, Limits, Missed, Retry, Origin, Blackout, Window; check_bounds, normalized,
                canonical_json, content_hash, effective_* helpers
  consts.rs     every default and limit number of docs/SCHEDULES.md, in one place
  civil.rs      Date, TimeOfDay, LocalDateTime, Weekday, DayOfMonth, Nth (strict serde), calendar arithmetic
  findings.rs   Finding, Severity, FindingCode, and static_findings() (zone free, clock free)
  preview.rs    ScheduleTarget, SchedulePreview and its parts (the reply), ZoneReport, SearchStats
crates/overseer-schedule/                  (new crate, `#![forbid(unsafe_code)]`, no clock, no I/O except the jiff adapter)
  src/lib.rs        docs, re-exports
  src/zone.rs       ZoneRules, ZoneSource, Resolution, OffsetInfo, ZoneError, ZoneSourceReport, FixtureZone (feature "testing")
  src/zone_jiff.rs  JiffZones: the only module that names `jiff` (feature "zones")
  src/time.rs       Epoch helpers: parse_instant, format_utc, local_parts, window_bounds
  src/jitter.rs     Salt, jitter_delay, slot cap
  src/slots.rs      slot generation for every rule kind (crate-private)
  src/search.rs     next_runs with the hard work bounds
  src/validate.rs   validate(): static findings plus zone, once and spacing checks
  src/sentence.rs   sentence(), phrase helpers
  src/preview.rs    preview(): assembles the SchedulePreview
  tests/            rows.rs (golden vectors), dst.rs, validate.rs, sentence.rs, properties.rs, fuzz_lite.rs, no_clock.rs
  tests/golden/schedule_vectors.json
  fuzz/             cargo-fuzz targets (not a workspace member; see 7.9)
```

`Cargo.toml` of the new crate:

```toml
[package]
name = "overseer-schedule"
description = "Schedule calendar maths: rules, time zones, DST, jitter, windows, blackouts, the plain-language sentence, a bounded next-runs search. No clock, no I/O."
edition.workspace = true
version.workspace = true
rust-version.workspace = true
publish.workspace = true

[features]
default = ["zones", "bundled-tzdb"]
zones = ["dep:jiff"]
bundled-tzdb = ["zones", "jiff/tzdb-bundle-always"]
testing = []                                   # FixtureZone, for other crates' tests

[dependencies]
overseer-proto.workspace = true
sha2.workspace = true
serde.workspace = true
serde_json.workspace = true
jiff = { workspace = true, optional = true }

[dev-dependencies]
tempfile.workspace = true
```

Workspace edits: add `"crates/overseer-schedule"` to `members`; under `[workspace.dependencies]` add
`overseer-schedule = { path = "crates/overseer-schedule" }` and `jiff = "1.1"`. `overseer-exec`, `overseer` and
`app/src-tauri` depend on `overseer-schedule` (the app by path). No other new dependency; there is no proptest, quickcheck or
arbitrary in the cache, so property tests use a seeded generator written in the test (7.8).

### 3.2 Constants (`overseer-proto/src/schedule/consts.rs`)

All numbers from the doc, plus the ones this plan fixed. Entries marked SCH-2 are defined now so the doc's "one constants file"
holds; SCH-1 uses the rest.

```rust
pub const YEAR_MIN: i16 = 2000;                 pub const YEAR_MAX: i16 = 2099;       // plan: all dates
pub const MAX_SCHEDULES: usize = 16;            // SCH-2
pub const MAX_REVISIONS_KEPT: usize = 10;       // SCH-2
pub const MAX_RUN_RECORDS: usize = 500;         pub const RUN_LOG_MAX_BYTES: usize = 1 << 20;   // SCH-2
pub const ID_MAX: usize = 40;                   pub const TITLE_MAX: usize = 80;
pub const NOTE_MAX: usize = 500;                pub const WHY_MAX: usize = 80;        // plan
pub const TZ_MAX: usize = 64;
pub const AT_MAX: usize = 4;                    pub const STEPS_MAX: usize = 6;
pub const BLACKOUTS_MAX: usize = 50;            pub const BLACKOUT_MAX_DAYS: i64 = 366;
pub const JITTER_MAX_SECS: u32 = 21_600;
pub const INTERVAL_MIN_MINUTES: u32 = 60;       pub const INTERVAL_MAX_MINUTES: u32 = 10_080;
pub const WINDOW_MIN_MINUTES_WHEN_MUTATING: u32 = 30;
pub const MAX_START_DELAY: (u32, u32) = (5, 1440);   pub const MAX_START_DELAY_DEFAULT: u32 = 120;
pub const MAX_RUNTIME: (u32, u32) = (30, 1440);      pub const MAX_RUNTIME_DEFAULT: u32 = 240;
pub const MAX_REBOOTS_PER_7D: (u8, u8) = (1, 7);
pub const MIN_GAP: (u32, u32) = (5, 10_080);         pub const MIN_GAP_DEFAULT: u32 = 60;
pub const PAUSE_AFTER_FAILURES: (u8, u8) = (0, 10);  pub const PAUSE_AFTER_FAILURES_DEFAULT: u8 = 3;
pub const GRACE: (u32, u32) = (15, 1440);            pub const GRACE_DEFAULT: u32 = 180;
pub const RETRY_EVERY: (u32, u32) = (1, 120);        pub const RETRY_EVERY_DEFAULT: u32 = 10;
pub const RETRY_FOR: (u32, u32) = (1, 1440);         pub const RETRY_FOR_DEFAULT: u32 = 90;
pub const SEARCH_MAX_DAYS: u32 = 3660;               pub const SEARCH_MAX_CANDIDATES: u32 = 50_000;
pub const PREVIEW_COUNT: (u8, u8) = (1, 20);         pub const PREVIEW_COUNT_DEFAULT: u8 = 5;
pub const PREVIEW_MAX_ITEMS: usize = 100;            pub const PREVIEW_MAX_FINDINGS: usize = 60;   // plan
pub const TICK_MAX_SECS: u64 = 30;                   pub const CLOCK_BACKSTEP_SECS: u64 = 300;     // SCH-2
pub const FORWARD_STEP_MAX_HOURS: u64 = 36;          pub const FLEET_OVERLAP_PERCENT: u8 = 25;     // SCH-2, SCH-5
pub const BOUND_FACTOR: usize = 4;      // protocol bounds are 4 x the documented limits (strings, lists), see check_bounds
```

### 3.3 Types in `overseer-proto::schedule` (serde shapes are the wire)

Every struct is `Debug, Clone, PartialEq, Eq, Serialize, Deserialize` with `#[serde(deny_unknown_fields)]`; enums are
internally tagged where the doc shows `kind`.

```rust
pub struct Schedule {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")] pub note: String,
    #[serde(default = "yes")] pub enabled: bool,
    pub when: When,
    pub steps: Vec<Step>,
    #[serde(default)] pub limits: Limits,
    #[serde(default)] pub missed: Missed,
    /// Omitted = the default retry; `null` = no retry (always written, so `null` round-trips).
    #[serde(default = "Retry::default_some")] pub retry: Option<Retry>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub origin: Option<Origin>,      // not content
    // Daemon fields: accepted, ignored by a dry run, never content.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub edited_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub edited_at: Option<u64>,
}
pub struct When {
    pub tz: String,                                   // "UTC" | "host" | IANA name
    pub rule: Rule,
    #[serde(default)] pub jitter_secs: u32,
    #[serde(default)] pub window: Option<Window>,
    #[serde(default)] pub blackouts: Vec<Blackout>,
}
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rule {
    Daily    { at: Vec<TimeOfDay> },
    Weekly   { on: Vec<Weekday>, at: Vec<TimeOfDay> },
    Monthly  { #[serde(default)] days: Option<Vec<DayOfMonth>>, #[serde(default)] nth: Option<Nth>,
               #[serde(default)] weekday: Option<Weekday>, at: Vec<TimeOfDay> },
    Once     { on: Date, at: Vec<TimeOfDay> },
    Interval { every_minutes: u32, anchor: LocalDateTime },
}
pub struct Window   { pub from: TimeOfDay, pub to: TimeOfDay }
pub struct Blackout { pub from: Date, pub to: Date, #[serde(default)] pub why: String }
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Plan            { #[serde(default)] on_refused: OnRefused },
    Apply           { #[serde(default, skip_serializing_if = "RunOptions::is_default")] options: RunOptions,
                      #[serde(default)] on_refused: OnRefused },
    RestartServices { #[serde(default)] on_refused: OnRefused },
    Reboot          { #[serde(default)] on_refused: OnRefused },
    Task            { id: String, #[serde(default)] on_refused: OnRefused },
}
#[serde(rename_all = "snake_case")] pub enum OnRefused { #[default] Stop, Continue }
pub struct Limits {   // defaults from consts
    pub max_start_delay_minutes: u32, pub max_runtime_minutes: u32, pub max_reboots_per_7d: Option<u8>,
    pub min_gap_minutes: u32, pub pause_after_failures: u8 }
pub struct Missed { pub mode: MissedMode, pub grace_minutes: u32 }       // mode: skip | run_once_in_window | run_once
pub struct Retry  { pub every_minutes: u32, pub for_minutes: u32 }
pub struct Origin { pub template: String, pub template_revision: u64 }
```

Civil types (`civil.rs`, strict `Deserialize`/`Serialize` as strings; a bad value is a decode error with serde's message):

```rust
pub struct Date { /* year i16 2000..=2099, month, day; calendar-valid */ }      // "YYYY-MM-DD"
impl Date {
    pub fn new(year: i16, month: u8, day: u8) -> Result<Date, String>;
    pub fn parse(s: &str) -> Result<Date, String>;
    pub fn days_since_epoch(self) -> i64;                // Hinnant days-from-civil
    pub fn from_days(days: i64) -> Option<Date>;         // None outside 2000..=2099
    pub fn add_days(self, n: i64) -> Option<Date>;
    pub fn weekday(self) -> Weekday;
    pub fn days_in_month(year: i16, month: u8) -> u8;
    pub fn last_of_month(self) -> Date;
}
pub struct TimeOfDay(u16);                               // "HH:MM", 00:00 to 23:59, minutes after midnight
pub struct LocalDateTime { pub date: Date, pub time: TimeOfDay }   // "YYYY-MM-DDTHH:MM"
pub enum Weekday { Mon, Tue, Wed, Thu, Fri, Sat, Sun }   // "mon".."sun", Mon = 0
pub enum DayOfMonth { Day(u8), Last }                    // JSON: integer (0..=255 accepted, range is a finding) or "last"
pub enum Nth { N(u8), Last }                             // JSON: integer or "last"
```

`DayOfMonth` and `Nth` need small hand-written `Serialize`/`Deserialize` (an integer or the string `last`).

Methods on `Schedule`:

```rust
impl Schedule {
    pub fn check_bounds(&self) -> Result<(), ProtoError>;      // sizes only (below); used by Operation::check_limits
    pub fn static_findings(&self) -> Vec<Finding>;             // every zone-free, clock-free rule of 2.4 (section 4.8)
    pub fn normalized(self) -> Schedule;                       // sort and dedupe set-like lists (builder and CLI helper)
    pub fn canonical_json(&self) -> String;                    // defaulted, content only, sorted keys (I12)
    pub fn content_hash(&self) -> String;                      // "sha256:" + hex of canonical_json
    pub fn effective_retry(&self) -> Option<Retry>;            // omitted -> {10, min(90, max_start_delay)}; null -> None
    pub fn effective_catch_up_minutes(&self) -> Option<u32>;   // None for mode skip, else min(grace, max_start_delay)
    pub fn changes_server(&self) -> bool;                      // apply | restart_services | reboot | task present
    pub fn rule_kind(&self) -> &'static str;
    pub fn nominal_spacing_secs(&self) -> Option<u64>;         // interval, or smallest gap between `at` values; None if >= 23 h
}
```

`check_bounds` (BOUND_FACTOR x the limit, so findings can still explain mistakes while memory stays bounded): `id` at most 160
bytes, `title` 320 characters, `note` 2000 characters, `tz` 256 bytes, `steps` at most 24, `at` at most 16, `on` at most 28,
`days` at most 116, `blackouts` at most 200, `why` 320 characters, task id 160 bytes, `options.skip` at most `SkipStage::ALL.len()`
(the existing rule). Error text: `the schedule document is too large ({field})`.

Reply and findings types (`findings.rs`, `preview.rs`):

```rust
#[serde(rename_all = "snake_case")] pub enum Severity { Error, Warning, Info }
pub struct Finding { pub severity: Severity, pub code: FindingCode, pub path: String /* JSON pointer */, pub message: String }
#[serde(rename_all = "snake_case")] pub enum FindingCode { /* the closed list in section 4.8 */ }

#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleTarget { Candidate { schedule: Box<Schedule> } }     // SCH-2 adds `Saved { id, revision }`

pub struct SchedulePreview {
    pub valid: bool,                         // no Error finding
    pub computed_by: Computed,               // host | local
    pub now: i64, pub from: i64,             // unix seconds UTC
    pub zone: Option<ZoneReport>,
    pub sentence: Option<String>,            // present when the document has no Error finding
    pub findings: Vec<Finding>,
    pub items: Vec<PreviewItem>,             // runs and folded skips, in time order, at most PREVIEW_MAX_ITEMS
    pub runs: u32,                           // number of Run items
    pub more: bool,                          // the search stopped at `count` runs
    pub never_fires: Option<NeverFires>,
    pub search: SearchStats,
    pub content_hash: Option<String>,
}
pub struct ZoneReport { pub name: String, pub host_zone: Option<String>, pub source: ZoneSourceKind /* system|bundled|none */,
                        pub tzdata_version: Option<String> }
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewItem { Run(PreviewRun), Skipped(PreviewSkip) }
pub struct PreviewRun {
    pub slot: String,               // "2026-12-08T03:30" (interval: "anchor+17")
    pub weekday: Weekday,           // of the nominal local date
    pub local_due: String,          // "2026-12-08T03:30:00": the instant `due` shown in the zone (after a gap or fold rule)
    pub local_latest: String,       // `latest` shown in the zone
    pub due: i64, pub latest: i64,  // unix seconds UTC; latest = due + cap
    pub utc_offset_secs: i32, pub zone_abbrev: Option<String>,    // at `due`
    pub notes: Vec<RunNote>,
}
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunNote { Gap { asked: String }, Fold, Merged { with: Vec<String> }, JitterClipped { cap_secs: u32, by: ClipReason }, EmptyWindowDay }
pub struct PreviewSkip { pub reason: SkipReason /* blackout | window */, pub first_slot: String, pub last_slot: String, pub count: u32 }
pub struct NeverFires { pub reason: NeverReason /* rule_ended | blackouts | window | search_limit */, pub message: String }
pub struct SearchStats { pub examined: u32, pub days: u32, pub stop: Stop /* count | no_more_slots | horizon | candidates | items */ }
```

All integers, so `Eq` holds and `Reply` (which derives only `PartialEq`) stays valid.

### 3.4 Public API of `overseer-schedule`

```rust
// zone.rs
pub type Epoch = i64;                                    // unix seconds, UTC
pub enum Resolution { Unique(Epoch), Gap { transition: Epoch }, Fold { first: Epoch, second: Epoch } }
pub struct OffsetInfo { pub offset_secs: i32, pub abbrev: Option<String> }
pub trait ZoneRules: Send + Sync {
    fn name(&self) -> &str;
    fn resolve(&self, local: LocalDateTime) -> Resolution;   // local time at second 0
    fn offset_at(&self, at: Epoch) -> OffsetInfo;
}
pub trait ZoneSource: Send + Sync {
    fn zone(&self, name: &str) -> Result<std::sync::Arc<dyn ZoneRules>, ZoneError>;   // "UTC" never needs data
    fn host_zone(&self) -> Result<String, ZoneError>;                                 // a name `zone` accepts
    fn report(&self) -> ZoneSourceReport;                                             // kind and tzdata version
}
pub enum ZoneError { BadName { name: String }, Unknown { name: String }, WrongCase { given: String, canonical: String },
                     NoData, HostUnknown }                                            // Display + Error

// zone_jiff.rs (feature "zones")
pub struct JiffZones { /* TimeZoneDatabase, kind, version, host zone override */ }
impl JiffZones {
    pub fn system_then_bundled(dir: &std::path::Path) -> JiffZones;   // the executor: fixed directory, no environment
    pub fn from_env() -> JiffZones;                                   // CLI and app: honours TZDIR
    pub fn bundled_only() -> JiffZones;                               // hermetic tests
    pub fn with_host_zone(self, name: Option<String>) -> JiffZones;   // None = the computer's own (jiff `TimeZone::system()`)
}
impl ZoneSource for JiffZones { /* ... */ }

// zone.rs, feature "testing" or cfg(test): independent oracle for tests
pub struct FixtureZone { /* std offset, dst offset, rule: second Sunday of March 02:00 to first Sunday of November 02:00 (US) or an explicit transition list */ }
pub struct FixtureZones { /* name -> FixtureZone, plus UTC */ }

// time.rs
pub fn parse_instant(text: &str) -> Result<Epoch, String>;   // RFC 3339 "2026-12-04T12:00[:00]Z" or +/-HH:MM, or digits (unix seconds)
pub fn format_utc(at: Epoch) -> String;                      // "2026-12-04T12:00:00Z"
pub fn local_parts(at: Epoch, offset_secs: i32) -> (Date, u32 /* seconds of day */);
pub fn window_bounds(zone: &dyn ZoneRules, w: &Window, start_date: Date) -> Option<(Epoch, Epoch)>;

// jitter.rs
pub struct Salt(pub [u8; 16]);
pub fn jitter_delay(salt: &Salt, schedule_id: &str, slot_key: &str, cap_secs: u32) -> u32;

// search.rs
pub struct SearchInput<'a> { pub schedule: &'a Schedule, pub zone: &'a dyn ZoneRules, pub from: Epoch, pub count: usize }
pub struct SearchOutput { pub items: Vec<PreviewItem>, pub runs: usize, pub examined: u32, pub days: u32, pub stop: Stop,
                          pub skipped_blackout: u32, pub skipped_window: u32 }
pub fn next_runs(input: &SearchInput<'_>) -> SearchOutput;           // never panics, never exceeds the budgets

// validate.rs
pub struct ValidateContext<'a> { pub now: Epoch, pub zones: &'a dyn ZoneSource }
pub fn validate(s: &Schedule, ctx: &ValidateContext<'_>) -> Vec<Finding>;   // static_findings + tz, once, spacing

// sentence.rs
pub fn sentence(s: &Schedule, zone_label: &str) -> String;
pub fn jitter_phrase(secs: u32) -> String;                           // "20 minutes", "6 hours", "45 seconds"
pub fn minutes_phrase(minutes: u32) -> String;                       // "2 hours", "90 minutes"

// preview.rs
pub struct PreviewRequest<'a> { pub schedule: &'a Schedule, pub count: u8, pub from: Option<Epoch>, pub now: Epoch,
                                pub computed_by: Computed }
pub fn preview(zones: &dyn ZoneSource, req: &PreviewRequest<'_>) -> SchedulePreview;  // total: every failure is a finding
```

Error type: only `ZoneError` (above) and `String` for the two parsers; `preview` and `next_runs` are infallible by design.
`SCH-2` will reuse `next_runs`, `jitter_delay`, `window_bounds` and `resolve` unchanged.

Purity: no `SystemTime`, no `Instant::now`, no environment reads, no file access outside `zone_jiff.rs` (a test greps the other
sources, 7.9).

## 4. Algorithms

### 4.1 Calendar arithmetic (no library)

`days_from_civil`/`civil_from_days` are Howard Hinnant's algorithms (the same ones `overseer::time()` already uses).
Weekday: `(days_since_epoch + 3) mod 7` with Monday = 0 (1970-01-01 was a Thursday). Valid dates: years 2000 to 2099 only, so
`from_days` and `add_days` return `None` beyond them and the search treats `None` as the end of its range (`Stop::Horizon`).
Cross-checked against `jiff` for every day of 2000 to 2099 (7.8 P6).

### 4.2 Local time to instant (`resolve_local`)

```
fn instant_of(zone, local: LocalDateTime) -> (Epoch, Kind) where Kind in {Plain, Gap, Fold}
    match zone.resolve(local):
        Unique(t)             -> (t, Plain)
        Gap{transition}       -> (transition, Gap)        // the first instant after the gap
        Fold{first, second}   -> (first, Fold)            // the first occurrence; `second` is never used
```

The `jiff` adapter implements `resolve` from the verified spike:

```
amb = tz.to_ambiguous_timestamp(civil_datetime(local, second 0))
match amb.offset():
    Unambiguous{..}      -> Unique(amb.unambiguous())
    Fold{..}             -> Fold{ first: amb.earlier(), second: amb.later() }
    Gap{..}              -> early = amb.earlier()                   // the time read with the later offset: before the jump
                            t = tz.following(early).next().timestamp()   // the first transition after it
                            late = amb.later()
                            if early < t && t <= late { Gap{transition: t} } else { Gap{transition: late} }  // paranoia, see tests
```

Properties (tested): the function is **non-decreasing** in local time; a whole skipped local day (Pacific/Apia 2011-12-30) maps
every time of that day to the same transition instant; a 30-minute gap (Lord Howe) works the same as a 1-hour gap.

### 4.3 Slot generation (`slots.rs`)

A slot is `{ key: String, date: Date, time: TimeOfDay, base: Epoch, kind }` with `base` from 4.2. The generator yields slots in
strictly increasing `base` by walking **dates** from `start_date`:

- `start_date` = the local date (in the zone) of `from - 172_800` (two days back, so a slot whose jitter range still covers
  `from` is not missed). Walking forward one day at a time.
- `daily`: every date; `weekly`: dates whose weekday is in `on`; `monthly days`: for each month the dates of `days`
  (`Last` = `last_of_month`), sorted and deduplicated; `monthly nth`: the nth weekday of the month (`first = 1 + (weekday - weekday_of_the_1st) mod 7`,
  `+7 * (n-1)`; `Last` = last day minus `(weekday_of_last - weekday) mod 7`); `once`: the single date.
  For each date, for each `at` in order: resolve to a slot with key `YYYY-MM-DDTHH:MM`.
- **Merge:** after resolving a date's slots, a slot whose `base` equals the previous slot's `base` is dropped and recorded as
  `Merged{with: [its key]}` on the kept slot (row 8).
- `interval` (arithmetic, no walk): `A = instant_of(anchor).0`, `step = every_minutes * 60`. First index
  `k = max(0, ceil((from - 172_800 - A) / step))`; slot `k` has `base = A + k*step`, key `anchor+k`, `date` = the local date of
  `base` (via `offset_at`), `kind = Plain`. Anchor beyond `YEAR_MAX` or arithmetic overflow ends the range.

Candidates are counted as they are produced (`examined += 1`), before any skipping.

### 4.4 Skips: blackout and window

For a slot, in this order:

1. **Blackout**: `date` (nominal local date; for `interval`, the local date of `base`) inside any `[from, to]` inclusive: skipped,
   reason `blackout`.
2. **Window**: if `when.window` exists, `(ws, we) = window_bounds(zone, window, window_start_date)` with
   `window_start_date = date` if the window does not cross midnight or `time >= window.from`, else `date - 1`; the slot passes
   iff `ws <= base < we` (`we` computed on `start + 1 day` when the window crosses midnight). Otherwise skipped, reason `window`.
   `window_bounds` returns `instant_of(start, from).0` and `instant_of(end_date, to).0`; if they are equal or inverted (a window the
   clocks emptied) the slot gets the `EmptyWindowDay` note on the skip's first slot and is skipped.

Consecutive skipped slots with the same reason fold into one `PreviewSkip` (first key, last key, count), so a 366-day blackout is
one item.

### 4.5 Jitter

`cap = min(jitter_secs, window_cap, neighbour_cap)` in seconds, where
`window_cap = we - base - 1` (only with a window), `neighbour_cap = next_base - base - 1` (`next_base` = the next **nominal**
slot's base, skipped or not, so editing a blackout never changes an unrelated slot's delay; absent for the last slot of a finite
rule). If `cap` is lower than `jitter_secs`, the run carries `JitterClipped{cap_secs, by: window|next_run}`. The run's
`latest = base + cap`.

`jitter_delay(salt, id, slot_key, cap) = u64_be(SHA-256(salt[16] ‖ 0x00 ‖ id ‖ 0x00 ‖ slot_key)[..8]) mod (cap + 1)`.
`id` cannot contain `0x00` (slug) and `slot_key` is ASCII, so the encoding is unambiguous. The preview never calls it (no salt);
SCH-2's tick loop does with the store's salt.

### 4.6 The bounded search (`next_runs`)

```
input: schedule, zone, from, count (1..=20)
state: examined = 0, days_walked = 0, runs = 0, items = [], pending_skip = None
loop over slots in increasing base (4.3), with one slot of look-ahead for neighbour_cap:
    if examined >= 50_000                    -> stop = Candidates
    if days_walked >= 3660 (date walk) or base > from + 3660*86400 (interval) or date out of range
                                             -> stop = Horizon
    examined += 1
    apply 4.4:
       skipped -> if base > from: fold into pending_skip (flush when the reason changes or a run is emitted)
       passed  -> compute cap (4.5); if base + cap > from: flush pending_skip, push Run, runs += 1
    if runs == count                         -> stop = Count
    if items.len() >= 100                    -> stop = Items
no more slots (finite rule) -> stop = NoMoreSlots
```

Total work is bounded by 50,000 candidate slots, each O(1) calls into the zone (the interval rule jumps arithmetically, 4.3).
`days` in the reply is `days_walked`.

`never_fires` when `runs == 0`: if some slots were skipped, the reason with more skips (`blackouts` on a tie); else
`rule_ended` when `stop == NoMoreSlots`; else `search_limit`. Messages (exact):

| reason | message |
|---|---|
| rule_ended | `this schedule has no run after {from}` |
| blackouts | `every run in the next 3660 days falls in a blackout period` |
| window | `every run in the next 3660 days falls outside the window` |
| search_limit | `no run was found in the next 3660 days or among 50000 candidate times; check the rule` |

`{from}` is `format_utc(from)`. A once-schedule that has a run is not flagged. `more` is `stop == Count`.

### 4.7 The plain-language sentence

`sentence(s, zone_label)` joins four parts with single spaces. `zone_label` is the zone name, `UTC`, or for `host`
`this server's time zone (Europe/London)` (without the parenthesis when unknown). Examples are exact (tests in 7.5).

**Part 1, when.** Rule phrase, then the time phrase, then `, {zone_label}`, then `, only between {from} and {to}` (any window,
crossing or not), then `.`.

| Rule | Rule phrase | Time phrase |
|---|---|---|
| daily | `Every day` | ` at {times}` |
| weekly | `Every {days}`: the weekday names Monday..Sunday in order joined `A, B and C`; all seven gives `Every day` | ` at {times}` |
| monthly days | `On the {1st, 15th and last day} of every month` (ordinals `1st 2nd 3rd 4th ... 21st 22nd 23rd 24th ... 28th`; `last` is `last day`) | ` at {times}` |
| monthly nth | `On the {first Sunday} of every month` (`first second third fourth last`) | ` at {times}` |
| once | `One time only, on {Thursday 24 December 2026}` | ` at {times}` |
| interval | `Every {n} {hours|days|minutes}` (`Every hour`, `Every day`, `Every week` for 60, 1440, 10080; whole hours as hours, whole days as days, else minutes) and `, starting {7 March 2026} at {22:00}` | none |

`{times}` is `03:30`, `03:30 and 15:30`, `03:30, 11:30 and 19:30`. With jitter: ` around {times} (up to {jitter_phrase} later)`
for the `at` rules, and ` (each run up to {jitter_phrase} later)` for interval. `jitter_phrase`: whole hours as `N hour(s)`, else whole
minutes as `N minute(s)`, else `N second(s)`.

**Part 2, what runs.** `It {items}.` in step order, joined `a, b and c`: plan `checks for updates (read-only)`; apply
`installs updates` plus ` (safe upgrade, autoclean, skip snap-prune)` when options exist (the text `RunOptions::describe()`
already produces, minus its leading space); `restart_services` `restarts services that run old code`; reboot
`reboots only if a reboot is advised and nothing is busy, at most once a week` (`twice a week`, then `{n} times a week`; the
budget is a 7-day count); task `runs the saved task {id}`. A plan-only schedule reads `It only checks for updates and changes nothing.`

**Part 3, missed.** `skip`: `If the server was off, it does not catch up.` `run_once_in_window` with a window:
`If the server was off, it catches up once, inside the window, within {minutes_phrase(effective)}.` without a window: `... catches up once, within ...`.
`run_once`: `If the server was off, it catches up once, within {..}, whenever that is.` `minutes_phrase`: whole hours as `N hour(s)`,
else `N minutes`.

**Part 4, blackouts** (omitted when none; more than five become `Skips {n} date ranges.`). `Skips {ranges}.` Each range: one
day `24 December`; same month `24 to 26 December`; different months `30 December to 2 January`; crossing a year both years are
written. Ranges joined `a, b and c`.

The doc's own example (with `max_start_delay_minutes` 120 as written there) reads: `Every Tuesday and Thursday around 03:30 (up to 20 minutes later), America/Chicago, only between 02:00 and 05:00. It installs updates, restarts services that run old code, and reboots only if a reboot is advised and nothing is busy, at most once a week. If the server was off, it catches up once, inside the window, within 2 hours. Skips 24 to 26 December.` (the doc's "3 hours" is I11).

### 4.8 Validation: the rules of 2.4 as findings

`Schedule::static_findings()` (proto, zone and clock free) and `validate()` (adds zone and `now`). Order: identity, zone, rule,
jitter, window, blackouts, steps, limits. `valid` is "no Error". Placeholders in `{}`; `{where}` is `computer` when
`computed_by` is `local` and `server` when `host`; `{what}` strings are Debug-quoted and cut to 40 characters.

| code | sev | path | exact text |
|---|---|---|---|
| id_invalid | error | /id | `{id} is not a valid schedule id (lowercase letters, digits and - only, up to 40, starting with a letter or digit)` |
| title_length | error | /title | `the title must be 1 to 80 plain characters` |
| note_invalid | error | /note | `the note must be at most 500 characters with no control characters except line breaks` |
| tz_invalid | error | /when/tz | `{tz} is not a usable time zone name (use UTC, host, or a name like America/Chicago; letters, digits, _ + - and / only, up to 64)` |
| tz_unknown | error | /when/tz | `this {where} has no time zone named {tz}` |
| tz_case | error | /when/tz | `write the time zone as {canonical}, not {given}` |
| tz_unavailable | error | /when/tz | `no time zone data was found on this {where}; only UTC can be used` |
| host_zone_unknown | error | /when/tz | `this {where}'s time zone could not be read; choose a zone by name` |
| at_count | error | /when/rule/at | `a rule needs 1 to 4 times of day` |
| at_order | error | /when/rule/at/{i} | `times of day must be in increasing order without repeats ({b} does not come after {a})` |
| weekly_on | error | /when/rule/on | `choose 1 to 7 different weekdays, in the order mon, tue, wed, thu, fri, sat, sun` |
| monthly_shape | error | /when/rule | `a monthly rule needs either days, or nth together with weekday` |
| monthly_days_count | error | /when/rule/days | `choose 1 to 29 different days of the month` |
| monthly_day_range | error | /when/rule/days/{i} | for 29 to 31: `days 29 to 31 are not allowed because some months are shorter; use "last" for the last day of the month`; otherwise `{n} is not a day of the month` |
| monthly_days_order | error | /when/rule/days/{i} | `days must be in increasing order without repeats, with "last" at the end` |
| monthly_nth | error | /when/rule/nth | `nth must be 1, 2, 3, 4 or "last"` |
| once_past | error | /when/rule/on | `{date} {time} has already passed in {tz}; choose a time in the future` (the latest `at`) |
| interval_every | error | /when/rule/every_minutes | `the interval must be between 60 and 10080 minutes (1 hour to 7 days)` |
| jitter_range | error | /when/jitter_secs | `the random delay must be between 0 and 21600 seconds (6 hours)` |
| jitter_spacing | error | /when/jitter_secs | `the random delay ({j}) must be shorter than the time between runs ({s})` (phrases of 4.7) |
| window_equal | error | /when/window | `the window must start and end at different times` |
| window_at | error | /when/rule/at/{i} | `{at} is outside the window {from} to {to}; every run time must be inside it` |
| window_short | error | /when/window | `a window that allows changes must be at least 30 minutes long` |
| blackout_count | error | /when/blackouts | `at most 50 blackout periods` |
| blackout_reversed | error | /when/blackouts/{i} | `the blackout {from} to {to} ends before it starts` |
| blackout_long | error | /when/blackouts/{i} | `a blackout may last at most 366 days` |
| blackout_order | error | /when/blackouts/{i} | `blackouts must be in date order and must not overlap` |
| blackout_why | error | /when/blackouts/{i}/why | `the reason must be at most 80 plain characters` |
| steps_count | error | /steps | `a schedule needs 1 to 6 steps` |
| step_duplicate | error | /steps/{i} | `{kind} can appear only once` (task: `the task {id} appears twice`) |
| step_plan_first | error | /steps/{i} | `the check step must come first` |
| step_reboot_last | error | /steps/{i} | `the reboot step must be the last step` |
| task_id_invalid | error | /steps/{i}/id | `{id} is not a valid task id` |
| reboot_needs_window | error | /when/window | `a reboot step requires a window` |
| reboot_needs_budget | error | /limits/max_reboots_per_7d | `a reboot step requires a limit on reboots per 7 days (1 to 7)` |
| limit_range | error | /limits/{field} | `{label} must be between {lo} and {hi}` (labels: `the longest start delay (minutes)`, `the longest run time (minutes)`, `the reboots per 7 days`, `the minimum gap (minutes)`, `the failures before pausing`) |
| missed_range | error | /missed/grace_minutes | `the catch-up grace must be between 15 and 1440 minutes` |
| missed_run_once_reboot | error | /missed/mode | `"run once whenever" cannot be used with a reboot step; choose "skip" or "run once if still in the window"` |
| retry_range | error | /retry/{field} | `{label} must be between {lo} and {hi}` (`the retry interval (minutes)`, `the retry period (minutes)`) |
| retry_too_long | error | /retry/for_minutes | `retrying for {r} minutes cannot be longer than the longest start delay ({d} minutes)` |
| gap_slot | info | /when/rule | `{date} {time} does not exist in {tz} (clocks go forward); it runs at {local} instead` |
| fold_slot | info | /when/rule | `{date} {time} happens twice in {tz} (clocks go back); it runs once, at the first one` |
| merged_slots | info | /when/rule | `{a} and {b} fall on the same moment on {date}; they run once` |
| window_empty_day | info | /when/window | `on {date} the clock change leaves the window empty; that run is skipped` |
| never_fires | warning | /when | the message of 4.6 |
| zone_data | info | /when/tz | `time zone data: {source} {version}` (`system`/`bundled`) |
| host_zone_is_local | info | /when/tz | `the time zone "host" was read from this computer, not from the server` |
| window_interval | info | /when/window | `runs of an interval rule that fall outside the window are skipped` |

Server-side only (the executor, from `get_policy` as `GetPolicy` reads it): `task_missing` (`this server has no task {id}`),
`task_disabled` (`the task {id} is switched off`), `task_kind` (`only hook, start-VMs and start-containers tasks can be scheduled (task {id} is "{label}")`), all errors at `/steps/{i}/id`.
`gap_slot`, `fold_slot`, `merged_slots` and `window_empty_day` are emitted for the **listed** runs only (at most 20 plus skips),
so the finding count stays under `PREVIEW_MAX_FINDINGS`; extras are dropped in order of severity.

Rules that depend on others are checked only when their inputs are valid (for example `window_at` only when the window and the
times parsed and are ordered), so one mistake does not cascade.

## 5. The protocol surface for SCH-1

New in `overseer-proto/src/lib.rs`:

```rust
// Operation
/// Read-only: what a candidate schedule would do next. Changes nothing and keeps nothing.
ScheduleDryRun {
    target: ScheduleTarget,
    #[serde(default = "default_preview_count")] count: u8,                           // 1..=20, default 5
    #[serde(default, skip_serializing_if = "Option::is_none")] from: Option<i64>,   // unix seconds UTC; absent = now
},
// Reply
SchedulePreview { preview: Box<SchedulePreview> },
// StatusInfo
#[serde(default)] pub features: Vec<String>,      // "schedule-preview/1"
```

JSON: `{"op":"schedule_dry_run","target":{"kind":"candidate","schedule":{...}},"count":5,"from":1796385600}` and the reply
`{"kind":"schedule_preview","preview":{...}}`.

- **`check_limits`**: `count` outside 1..=20 gives `the preview count must be 1 to 20`; `from` outside `2000-01-01T00:00Z` to
  `2100-01-01T00:00Z` gives `the start time is outside 2000 to 2099`; then `schedule.check_bounds()`. Nothing else: mistakes in the
  document are findings (I16), not refusals.
- **`is_mutating`**: `ScheduleDryRun` joins the read list; the test that enumerates the sets gets it. So the daemon does not audit it
  (it audits mutating operations only [code: `handle` in `overseerd`]).
- **`summary()`**: `preview schedule ({rule_kind} rule, {n} steps)`. It contains no user string at all (no id, title, note or why),
  even though a preview is never audited, because `summary()` is the one function every log line goes through.
- **Agents**: `class_of` returns `None` (it is not requestable and needs no approval, like every read) and **agents may read it**:
  it keeps nothing, starts nothing, is bounded (50,000 candidates, one reply of well under 64 KiB), and its reply echoes only
  validated names (zone, task ids, slot keys, fixed phrases), never `title`, `note` or `why`; a rejected id appears quoted and
  cut to 40 characters. The MCP tool `schedule_preview` itself is SCH-6; in SCH-1 the gateway still has no schedule tool and a test
  pins that (7.7).
- **Why it is read-only and stores nothing**: the handler takes no lock on the job slot, never calls `begin`, writes no file,
  touches no policy and spawns no process. It computes in `spawn_blocking` from the request and the clock reading and returns.
  Tests assert the state directory's file list and bytes are identical before and after, `ListJobs` is unchanged, and it works
  while a job runs and while the queue is held.
- **How the executor evaluates it** (`crates/overseer-exec/src/ops/schedule.rs`, new; one arm in `Executor::handle`):
  1. `now = SystemTime::now()` (the only clock read; the pure crate gets `now` as an argument).
  2. `preview(&zones, &PreviewRequest{ schedule, count, from, now, computed_by: Host })` on a blocking thread, with `zones =
     JiffZones::system_then_bundled(&cfg.zoneinfo_dir).with_host_zone(cfg.host_zone.clone())`, built once in `Executor::with_engine`.
  3. Add the server-side findings for `task` steps from the same read `GetPolicy` does.
  4. Reply `Reply::SchedulePreview`.
  New `Config` fields: `zoneinfo_dir: PathBuf` (production `/usr/share/zoneinfo`; tests a missing directory, so the bundled data
  answers and tests are hermetic) and `host_zone: Option<String>` (production `None`, the system zone; tests a fixed name).
  `Config::production()` and the three test literals are updated.
- **Old daemon, new client**: an unknown `op` returns `Invalid`; the clients check `features` first (1.2 C3).

## 6. CLI and app

### 6.1 CLI: `overseer schedule preview`

```
overseer schedule preview --file FILE|- [--count N] [--from TIME] [--zone ZONE] [--local]
```

`--count` 1 to 20 (default 5). `--from` is `parse_instant` text (RFC 3339 `2026-12-04T12:00:00Z` or `+02:00` offsets, or unix
seconds); default now. `--zone Z` supplies the zone `tz: "host"` stands for and is an error for any other document (`--zone only
applies to a schedule whose tz is "host"`). `--local` computes here with this computer's tz data and **does not connect to a
daemon** (the dispatch happens before `connect`, like `mcp` and `bridge`). A hidden `--now TIME` (valid only with `--local`) fixes
the clock for tests. `--file -` reads stdin; more than 256 KiB is refused. The file is parsed with the proto types first, so a
mistyped field or a bad `HH:MM` fails at once with serde's line and column. Without `--local` the CLI sends
`ScheduleDryRun` through the daemon (host-authoritative); if the daemon answers `Invalid` mentioning the operation it prints
`this daemon is older than this command and cannot preview schedules; use --local for a preview computed here`.

Exit status: 0 when `valid`, 1 when the document has an error finding (the preview is still printed) or the command fails.

Text output (the plain-language sentence and runs; times are the server's local time first, UTC second):

```
Nightly updates (nightly-updates): valid
Every Tuesday and Thursday around 03:30 (up to 20 minutes later), America/Chicago, only between 02:00 and 05:00. It installs
updates, restarts services that run old code, and reboots only if a reboot is advised and nothing is busy, at most once a
week. If the server was off, it catches up once, inside the window, within 2 hours. Skips 24 to 26 December.
Time zone data: system 2026f (computed by the server)

Next 4 runs after 2026-12-04 12:00:00Z
  #  Local                             UTC
  1  Tue 2026-12-08 03:30-03:50 CST    2026-12-08 09:30:00Z to 09:50:00Z
  2  Thu 2026-12-10 03:30-03:50 CST    2026-12-10 09:30:00Z to 09:50:00Z
  -  not run (blackout): 2026-12-24 to 2026-12-26 (2 times)
  3  Tue 2026-12-29 03:30-03:50 CST    2026-12-29 09:30:00Z to 09:50:00Z
  4  Thu 2026-12-31 03:30-03:50 CST    ...
Notes
  info  2026-03-08T02:30 does not exist ...
Warnings and errors
  (none)
```

Zero jitter prints the single time. `--json` (the global flag) prints the whole reply envelope
`{"kind":"schedule_preview","preview":{...}}` pretty-printed, **identical in shape for the daemon path and `--local`** (only
`computed_by`, `zone.source` and `now` differ), which is what the "app equals CLI" check compares.

Files: `crates/overseer/src/main.rs` (`Cmd::Schedule`, `ScheduleCmd::Preview`), `crates/overseer/src/schedule.rs` (new: file
reading, `--local` evaluation, text rendering), `crates/overseer/src/lib.rs` (`pub mod schedule;`), `crates/overseer/Cargo.toml`
(`overseer-schedule`), tests in `crates/overseer/tests/cli.rs`.

### 6.2 App

**Backend** (`app/src-tauri`): `Cargo.toml` gains `overseer-schedule = { path = "../../crates/overseer-schedule" }`. New
`src/schedule.rs`:

```rust
pub fn preview_local(zones: &dyn ZoneSource, schedule: Schedule, count: u8, from: Option<i64>, now: i64) -> SchedulePreview;
```

and in `lib.rs` one command, registered in `generate_handler!`:

```rust
#[tauri::command]
fn schedule_preview_local(schedule: Schedule, count: u8, from: Option<i64>) -> Result<SchedulePreview, String>;
```

(`JiffZones::from_env()` created once in a `OnceLock`; `now` from `SystemTime`; `computed_by: Local`.) The host-authoritative
preview needs **no new command**: the frontend calls the existing `daemon_call` with the new operation. A Rust test in
`app/src-tauri` runs the golden vectors through `preview_local` with `JiffZones::bundled_only()`.

**Frontend** (`app/src`), none of it styled in `.svelte`, `.ts` or `.rs`:

| File | Purpose |
|---|---|
| `lib/types.ts` | `Schedule` and parts, `ScheduleTarget`, `SchedulePreview` and parts, `Operation` variant `{ op: 'schedule_dry_run'; target: ...; count?: number; from?: number }`, `Reply` variant `{ kind: 'schedule_preview'; preview: SchedulePreview }`, `StatusInfo.features?: string[]` |
| `lib/api.ts` | `schedulePreviewLocal(schedule, count, from?)` |
| `lib/schedule.ts` | pure: `Draft`, `defaultDraft()`, `draftToSchedule(draft, id)`, `describeFinding`, `formatRun(run)`, `utcText(sec)`; tested in `lib/schedule.test.ts` (`pnpm test`) |
| `lib/SchedulesTab.svelte` | the host tab: banner, draft/paste switch, `ScheduleBuilder`, `SchedulePreview`, the "Right now" line from `view.status.held` and `view.busyNow` |
| `lib/ScheduleBuilder.svelte` | the minimal form (below) |
| `lib/SchedulePreview.svelte` | the preview (below); owns the debounced call and the stale-reply guard |
| `lib/derive.ts` | `TabId` gains `'schedules'` |
| `lib/HostDetail.svelte` | one tab entry (when the probe is ok) and one render block |
| `styles/views/schedules.css`, `styles/components/schedule-preview.css` | all rules, classes prefixed `sch-`; both `@import`ed once in `styles/index.css` |

**Minimal builder**: a name; a pattern (every day, selected weekdays with `aria-pressed` toggle buttons, monthly days or nth
weekday, once, every N hours with an anchor); 1 to 4 times with add and remove; time zone (text, with the daemon's reported
`zone.host_zone` offered as "Use this server's zone, {name}"); random delay in minutes; an optional window; blackout rows
(from, to, reason); steps: check, install (with the existing `SKIPPABLE_STAGES` checkboxes and a safe-upgrade checkbox), restart
services, reboot (with the weekly limit field and a note that it needs a window). Limits, missed and retry show their defaults as
read-only text. The `task` step is available in paste mode only. A second mode, **Paste a schedule document**, takes the same JSON the CLI takes
(so preview parity is testable by eye); parse errors show with JSON's own position.

**Preview component** (what it shows): the sentence as a live region (`aria-live="polite"`); a source line: `Computed by this
server, time zone data {source} {version}` or `Computed here, not by the server` (local path); the findings, errors first
(`role="alert"`), each as icon plus text plus the path's field name; a real `<table>` with a `<caption>` ("Next {n} runs"),
header cells, columns **#**, **Local** (weekday, date, time range, abbreviation), **UTC**, **Notes**; skipped periods as one row
spanning the table (`Not run (blackout): 24 Dec 2026 to 26 Dec 2026, 3 times`); the `never_fires` message; the content hash in a
muted line; a banner "This previews a draft. Saving schedules is not available yet." Colour is never the only signal (icon and
word), motion respects `prefers-reduced-motion` through the existing base rules, every control has a label. Calls are debounced
350 ms; each carries a counter and an older reply is dropped. Host path when `status.features` includes `schedule-preview/1`,
else the local command.

Checks: `pnpm run check` (svelte-check, tsc, `check-css.mjs`), `pnpm test`, `cargo test --lib` in `app/src-tauri`.

## 7. Test plan

All pure tests pass `now` explicitly; the default for vectors is `now = 2026-12-04T12:00:00Z` and the **default `from` is the
same**. The zones: `UTC`; `America/Chicago` (northern; transitions 2026-03-08 and 2026-11-01); `Europe/London` (2026-03-29,
2026-10-25); `Australia/Sydney` (southern; 2026-10-04 and 2026-04-05, 2027-04-04); `Australia/Lord_Howe`; `Pacific/Apia`.
Expected values below were taken from `zdump -v` and the spike (rows 3 to 8 equal the doc's hand values) and, for epoch numbers
and jitter, computed independently with Python's `hashlib` and `datetime` while planning; the Rust tests must reproduce them,
and a disagreement is a bug to investigate, not a vector to adjust. Every test runs twice: `JiffZones::bundled_only()` and, where
the host has `/usr/share/zoneinfo`, the system directory (skipped with a message otherwise).

### 7.1 `tests/golden/schedule_vectors.json`

The reference data the doc asks for (8.1), consumed by four places: the crate's `tests/rows.rs`, the CLI test
(`overseer schedule preview --local --now ... --json`), the Tauri `preview_local` test, and the executor test (daemon path, only
the vectors without `"needs_now": true`, because the daemon uses the real clock for `once`). Format:
`{ name, row, note, schedule: {...}, now, from, count, expect: { valid, runs: ["2026-03-08T08:30:00Z", ...], skips?: [...], codes: [...], never_fires?: "..." } }`.
Comparison is on `items` (run instants and folded skips) and `findings[].code`; `now` and `computed_by` are ignored.

### 7.2 Rows 1 to 17 and 23 to 24 (named tests in `tests/rows.rs`)

| Test | Row | Input | Expected |
|---|---|---|---|
| `row01_daily_utc` | 1 | daily `03:30`, `UTC`, from 2026-12-04T12:00Z, count 3 | 2026-12-05T03:30Z, 12-06, 12-07 (1796441400, 1796527800, 1796614200) |
| `row02_weekly_tue_thu_utc` | 2 | weekly tue,thu `03:30`, UTC | 2026-12-08T03:30Z (1796700600), 12-10 (1796873400), 12-15 (1797305400) |
| `row03_sunday_on_the_dst_day_chicago` | 3 | weekly sun `03:30`, America/Chicago, from 2026-03-07T00:00Z, count 2 | 2026-03-08T08:30:00Z (1772958600), 2026-03-15T08:30:00Z (1773563400); no notes |
| `row04_spring_gap_chicago` | 4 | daily `02:30`, America/Chicago, from 2026-03-07T12:00Z, count 2 | 2026-03-08T08:00:00Z (1772956800) with note `Gap{asked:"02:30"}`; 2026-03-09T07:30:00Z (1773041400) |
| `row05_fall_overlap_chicago` | 5 | daily `01:30`, America/Chicago, from 2026-10-31T12:00Z, count 3 | 2026-11-01T06:30:00Z (1793514600) with `Fold`; 2026-11-02T07:30:00Z (1793604600); 2026-11-03T07:30:00Z; and **no** run at 2026-11-01T07:30Z |
| `row06_spring_gap_london` | 6 | daily `01:30`, Europe/London, from 2026-03-28T12:00Z, count 2 | 2026-03-29T01:00:00Z (1774746000) `Gap`; 2026-03-30T00:30:00Z |
| `row07_fall_overlap_london` | 7 | daily `01:30`, Europe/London, from 2026-10-24T12:00Z, count 2 | 2026-10-25T00:30:00Z (1792888200) `Fold` and **no** run at 2026-10-25T01:30Z; then 2026-10-26T01:30:00Z |
| `row08_two_times_collapse_chicago` | 8 | daily `[02:15, 02:45]`, America/Chicago, from 2026-03-07T12:00Z, count 3 | 2026-03-08T08:00:00Z **once** (slot key `2026-03-08T02:15`, note `Merged{with:["2026-03-08T02:45"]}`), 2026-03-09T07:15:00Z, 2026-03-09T07:45:00Z |
| `row09_monthly_last_day_leap` | 9 | monthly days `["last"]` `23:30`, UTC, from 2028-01-31T23:31:00Z, count 3 | 2028-02-29T23:30Z, 2028-03-31T23:30Z, 2028-04-30T23:30Z |
| `row10_monthly_1st_and_15th` | 10 | monthly days `[1,15]` `04:00`, UTC, from 2026-12-04T12:00Z, count 3 | 2026-12-15T04:00Z, 2027-01-01T04:00Z, 2027-01-15T04:00Z |
| `row11_monthly_first_sunday` | 11 | monthly nth 1 weekday sun `05:00`, UTC, count 3 | 2026-12-06T05:00Z, 2027-01-03T05:00Z, 2027-02-07T05:00Z |
| `row12_once_then_nothing` | 12 | once 2026-12-24 `22:00`, UTC, count 3 | one run 2026-12-24T22:00Z, `more=false`, `stop=no_more_slots`, no `never_fires`. With `from` 2026-12-25T00:00Z: zero runs, `never_fires.reason = rule_ended` |
| `row13_interval_counts_elapsed_time` | 13 | interval 360 min, anchor `2026-03-07T22:00`, America/Chicago, from 2026-03-08T07:00Z (1772953200), count 4 | 1772964000 (10:00Z), 1772985600 (16:00Z), 1773007200 (22:00Z), 1773028800 (2026-03-09T04:00Z); every difference is exactly 21600; `local_due` reads 2026-03-08T05:00, 11:00, 17:00, 23:00 (the wall clock moved by the DST change, the step did not) |
| `row13b_far_anchor_is_computed_not_walked` | 13 | interval 60 min, anchor `2000-01-01T00:00`, UTC, from 2026-12-04T12:00Z | first run 2026-12-04T13:00Z and `search.examined <= 5` |
| `row14_blackout_folded_and_skipped` | 14 | daily `03:30`, UTC, blackout 2026-12-24 to 2026-12-26 "holiday freeze", from 2026-12-23T12:00Z, count 2 | items in order: `Skipped{blackout, first "2026-12-24T03:30", last "2026-12-26T03:30", count 3}`, run 2026-12-27T03:30Z, run 2026-12-28T03:30Z (the 12-23 slot is before `from`, so not listed) |
| `row15_jitter_is_capped_by_the_window` | 15 | daily `03:30`, UTC, window 03:00 to 05:00, jitter 7200, count 5 | every run: `due` 03:30:00Z and `latest - due == 5399` with note `JitterClipped{cap_secs:5399, by:window}`; with `Salt([0,1,..,15])` and id `nightly-updates`, `jitter_delay(.., cap 5399)` is **2375** for slot `2026-12-08T03:30`, **5323** for `2026-12-10T03:30`, **999** for `2026-12-15T03:30`; every delay is at most 5399 so every fire is inside `[03:30:00, 04:59:59]` |
| `row15b_jitter_golden_without_window` | 15 | same salt, id, `cap 1200` | `222`, `463`, `871` for the same three slots; and for the all-`0xFF` salt `2026-12-08T03:30` gives `386` |
| `row15c_jitter_is_deterministic_and_salted` | 15 | 1000 slots, two salts | same salt and slot give the same delay; at least 990 of 1000 slots differ between the two salts |
| `row16_at_outside_window_is_rejected` | 16 | daily `03:30`, window 04:00 to 06:00 | `valid=false`, finding `window_at`, path `/when/rule/at/0`, text `03:30 is outside the window 04:00 to 06:00; every run time must be inside it`; also: window 22:00 to 02:00 accepts `23:30` and `01:00` and rejects `03:30`; `from == to` gives `window_equal` |
| `row17_monthly_day_30_is_rejected` | 17 | monthly days `[30]` | `monthly_day_range`, path `/when/rule/days/0`, text `days 29 to 31 are not allowed because some months are shorter; use "last" for the last day of the month`; the same for 29 and 31; `0` gives `0 is not a day of the month`; `["last", 1]` gives `monthly_days_order` |
| `row23_once_in_the_past_is_rejected` | 23 | `now` 2026-12-04T12:00Z; once 2026-12-01 `03:30`; once 2026-12-04 `03:30`; once 2026-12-04 `12:00`; once 2026-12-04 `23:00` | the first three: `once_past` (an earlier time today and exactly `now` are past: instant-level and strict); the last is valid |
| `row24a_once_inside_a_blackout_never_fires` | 24 | once 2027-01-10 `03:30`, UTC, blackout 2027-01-01 to 2027-01-31 | valid; zero runs; `never_fires.reason = blackouts`; one folded `Skipped` item |
| `row24b_blackouts_beyond_the_horizon` | 24 | daily `03:30`, UTC, eleven consecutive 366-day blackouts from 2026-12-07 | valid; zero runs; `never_fires.reason = blackouts`; `search.stop = horizon`; `search.days <= 3660` |
| `row24c_candidate_budget` | 24 | interval 60 min, anchor `2026-12-05T00:30`, UTC, window 03:00 to 03:30 (slots fall on :30, so none lies in `[03:00, 03:30)`) | valid; zero runs; `never_fires.reason = window`; `search.stop = horizon` (3660 days is 87,840 hourly slots, so the 50,000-candidate budget stops it first: then `search.stop = candidates` and the reason is `window`; the test asserts whichever the code reports is one of the two and that `examined <= 50000`) |

### 7.3 DST, northern and southern, and the unusual zones (`tests/dst.rs`)

| Test | Input | Expected |
|---|---|---|
| `sydney_spring_gap` | daily `02:30`, Australia/Sydney, from 2026-10-03T00:00Z, count 2 | 2026-10-03T16:00:00Z (1791043200, the gap; note `Gap`), then 2026-10-04T15:30:00Z (02:30 AEDT on the 5th) |
| `sydney_autumn_fold` | daily `02:30`, Australia/Sydney, from 2026-04-04T00:00Z, count 3 | 2026-04-04T15:30:00Z (1775316600, first 02:30, AEDT, note `Fold`), 2026-04-05T16:30:00Z (1775406600), 2026-04-06T16:30:00Z; **no** run at 2026-04-04T16:30Z (the second 02:30) |
| `lord_howe_half_hour_gap` | daily `02:15`, Australia/Lord_Howe, from 2026-10-03T00:00Z, count 1 | 2026-10-03T15:30:00Z |
| `apia_skipped_day` | daily `03:30`, Pacific/Apia, from 2011-12-29T12:00Z, count 3, `now` 2011-12-01 | 2011-12-29T13:30:00Z, 2011-12-30T10:00:00Z (1325239200: the whole local 30th does not exist), 2011-12-30T13:30:00Z (1325251800) |
| `weekly_across_both_chicago_transitions` | weekly sun `03:30`, Chicago, from 2026-03-01T00:00Z, count 40 | strictly increasing; local time of every run is 03:30; the 2026-11-01 run is 09:30Z (CST) and the 2026-10-25 run is 08:30Z (CDT) |
| `window_on_the_spring_day` | daily `02:30`, Chicago, window 02:00 to 05:00, from 2026-03-07T12:00Z, count 2 | 2026-03-08T08:00:00Z (inside `[08:00Z, 10:00Z)`), 2026-03-09T07:30Z |
| `window_emptied_by_the_gap` | daily `02:30`, Chicago, window 02:00 to 03:00, same `from`, count 2 | the 2026-03-08 slot is a `Skipped{window}` (window `[08:00Z, 08:00Z)`); then 2026-03-09T07:30Z |
| `unknown_and_misspelt_zones` | tz `Mars/Base`; `america/chicago`; `../etc/passwd`; `/etc/x`; `America//Chicago`; `UTC` with an empty `ZoneSource` | `tz_unknown`; `tz_case` with text `write the time zone as America/Chicago, not america/chicago`; `tz_invalid`; `tz_invalid`; `tz_invalid`; valid, no data needed |
| `host_zone` | tz `host` with host zone `Europe/London`; with none | resolves and the sentence names it; `host_zone_unknown` |
| `sources_agree_on_the_rows` | rows 3 to 8 and the Sydney, Lord Howe and Apia tests with system data and bundled data | identical items |

### 7.4 Validation (`tests/validate.rs`)

One test per code of 4.8 with the exact text and path (for the rows not already in 7.2), plus: every error leaves `sentence = None`
and `valid = false`; `valid` equals "no Error"; a document with only warnings and info is valid; a draft with five mistakes returns
five findings in the order of 4.8; `jitter_spacing` for interval 60 min with jitter 3600; `retry_too_long` for `retry.for_minutes
100` with `max_start_delay 90`; an omitted `retry` with `max_start_delay 60` is valid (effective `{10, 60}`) and `retry: null` is
valid; `reboot_needs_window`, `reboot_needs_budget`, `missed_run_once_reboot`, `step_reboot_last`, `step_plan_first`,
`step_duplicate`; a window of 20 minutes is `window_short` with an `apply` step and fine with only `plan`; `check_limits` accepts
a draft with mistakes but refuses `count` 0 and 21, a `from` in 1999, and an `id` of 200 bytes (`check_bounds`).

### 7.5 Sentence (`tests/sentence.rs`, exact strings)

- Daily: `Every day at 03:30, UTC.` plus a part 2. Two times: `at 03:30 and 15:30`; three: `at 03:30, 11:30 and 19:30`.
- Weekly Tuesday and Thursday with 20-minute jitter, Chicago, window 02:00 to 05:00: `Every Tuesday and Thursday around 03:30 (up to 20 minutes later), America/Chicago, only between 02:00 and 05:00.` All seven days: `Every day`.
- Monthly days `[1, 15, "last"]`: `On the 1st, 15th and last day of every month at 04:00, UTC.` Monthly nth 1 sun: `On the first Sunday of every month at 05:00, UTC.` nth `last` fri: `On the last Friday of every month ...`.
- Once: `One time only, on Thursday 24 December 2026 at 22:00, UTC.`
- Interval 360 anchored 2026-03-07T22:00 Chicago with 10-minute jitter: `Every 6 hours, starting 7 March 2026 at 22:00 (each run up to 10 minutes later), America/Chicago.`; 60 gives `Every hour`, 1440 `Every day`, 10080 `Every week`, 90 `Every 90 minutes`.
- Jitter phrases: 45 s, 20 minutes, 1 hour, 6 hours, 90 minutes, 5400 s gives `90 minutes`.
- Steps: plan only: `It only checks for updates and changes nothing.`; apply with `safe_upgrade` and `skip [snap-prune]`: `It installs updates (safe upgrade, skip snap-prune).`; apply, restart, reboot with budgets 1, 2 and 3: `... at most once a week.`, `... twice a week.`, `... 3 times a week.`; a task: `runs the saved task start-vms`.
- Missed: the three modes with and without a window; the effective minutes `min(180, 120)` reads `within 2 hours`, and with `max_start_delay 180` reads `within 3 hours`.
- Blackouts: `Skips 24 to 26 December.`; one day `Skips 24 December.`; `Skips 30 December to 2 January.` (across a year `Skips 30 December 2026 to 2 January 2027.`); two ranges joined with `and`; six ranges `Skips 6 date ranges.`
- The full doc example (4.7) as one golden string.
- The sentence for `tz: "host"` with host zone `Europe/London`: `... this server's time zone (Europe/London) ...`.

### 7.6 Hash and canonical form (`tests/validate.rs`)

The same document written with defaults omitted, with defaults written, with object keys in another order and with `origin` and the
daemon fields present hashes identically; changing `enabled` changes the hash; `origin` alone does not; the hash of one frozen
document is pinned as a literal after the first run (`sha256:...`), so a later change to the canonical form fails loudly.

### 7.7 Protocol, executor, CLI, app

- `overseer-proto` (`lib.rs` tests): `only_state_changing_operations_are_mutating` extended; `schedule_dry_run_round_trips_and_denies_unknown_fields`
  (an unknown field anywhere, a wrong `kind`, a missing `target`); `summary()` contains no id, title, note, why or zone text (a
  candidate full of hostile text); `check_limits` cases of 7.4; `class_of(ScheduleDryRun) == None`; `StatusInfo` without
  `features` still parses (older daemon).
- `overseer` MCP: `tools()` contains no schedule tool; calling `schedule_dry_run` or `schedule_preview` through the gateway is refused as an unknown tool.
- `overseer-exec` (`tests/schedule_dry_run.rs`, new): `dry_run_answers_with_the_servers_zone_data`; `dry_run_changes_nothing` (state-directory
  file list and bytes before and after; `ListJobs` empty; `Status.held` unchanged); `dry_run_works_while_a_job_runs_and_while_held`;
  `dry_run_reports_task_findings` (missing, disabled, wrong kind, using a fixture policy); `dry_run_rejects_nothing_but_oversize`
  (a draft with errors returns a reply with `valid=false`, not an error frame); `dry_run_budget_is_bounded` (hostile interval and
  blackout documents return within a second and `examined <= 50000`); the golden vectors without `needs_now` equal the crate's results.
- `overseer` CLI (`tests/cli.rs`): `schedule preview --file` text and `--json` against the rig (real chain, fake engine);
  `--local --now` golden equality; exit status 1 for an invalid file with the preview still printed; `--zone` refused for a
  document with an explicit zone; a bad `HH:MM` fails with a line and column; `--file -`; oversize file refused; an old daemon
  (a rig that answers `Invalid`) prints the hint.
- App: `schedule.test.ts` (`draftToSchedule` for each pattern, sorted unique lists, `formatRun`); `cargo test --lib`: `preview_local`
  on the golden vectors; `pnpm run check` (no CSS outside `styles/`).
- **Parity**: the same vector file is run through the crate, the CLI `--local`, `preview_local` and the executor; this is the "preview in the app equals the CLI" evidence.

### 7.8 Property tests (`tests/properties.rs`, seeded SplitMix64 in the test, no new dependency)

Documents are generated from the rules of section 4.8 (and, for P2, from arbitrary bytes). 2,000 cases per property in CI,
`OVERSEER_PROP_CASES` raises it. A failing seed is printed.

- **P1** For arbitrary valid documents, zones (`UTC`, Chicago, London, Sydney, Lord_Howe, Apia, Asia/Kolkata, Asia/Kathmandu, America/St_Johns, Antarctica/Troll, Africa/Casablanca) and `from` in 2000 to 2099: `next_runs` never panics; run `due` instants are strictly increasing; `due <= latest < next due`; every run inside its window when one exists; `examined <= 50000`; `days <= 3660`.
- **P2** `preview` never panics on arbitrary (even invalid) documents; `valid == !findings.any(Error)`.
- **P3** `resolve` is non-decreasing over every minute of 2026 for Chicago, London and Sydney, and the instant it returns round-trips (`offset_at(t)` applied to `t` gives back the local time, except in a gap where it gives the time after the gap).
- **P4** Determinism: `preview` twice gives equal results; `jitter_delay` is a pure function.
- **P5** Oracle: `FixtureZone` (US rule, written independently from the library) agrees with `jiff`'s Chicago for 1,000 random local times in 2026 to 2030 (`unique`, `gap`, `fold` classification and instants).
- **P6** Calendar: `Date` round trips for every day 2000-01-01 to 2099-12-31, weekday equals `jiff`'s, `days_in_month` equals `jiff`'s.
- **P7** Serde: random valid documents round trip, and `content_hash` is stable under key reordering and defaults.
- **P8** Budget: hostile documents (60-minute interval with 11 blackouts, daily with 50 blackouts and a 3660-day horizon) stop within the bounds.
- **P9** Source parity: for random zones except `Europe/Dublin`, system data and bundled data produce equal items (skipped with a message when the host has no tzdata).

### 7.9 Fuzz and "no clock"

- `tests/no_clock.rs`: reads `src/*.rs` (except `zone_jiff.rs`) and fails on `SystemTime`, `Instant::now`, `std::env`, `std::fs` or `std::process`; the purity rule is checked, not trusted.
- `tests/fuzz_lite.rs`: the stable-Rust harness. Generates 20,000 random byte strings per CI run (`OVERSEER_FUZZ_CASES` raises it; an `#[ignore]`d test runs 2,000,000), parses with `serde_json::from_slice::<Schedule>`, and when it parses runs `preview` with a `FixtureZones` source (no file access) and asserts the invariants of P1 and P2.
- `crates/overseer-schedule/fuzz/` (outside the workspace; `Cargo.toml` with `libfuzzer-sys` and `arbitrary`): targets `schedule_json` (same body as `fuzz_lite`, plus `Operation` JSON through `decode_request`) and `civil` (`Date::from_days`, `add_days`, `parse`). Needs a **nightly toolchain and `cargo-fuzz`, neither installed here** [run]: `rustup toolchain install nightly && cargo install cargo-fuzz --locked`, then `cargo +nightly fuzz run schedule_json -- -max_total_time=600` and the same for `civil`; record the run (target, duration, executions, crashes: none) in `MEMORY.md`. Exit evidence for SCH-1 is that run **or** the owner's acceptance of the stable harness alone (owner decision 4).

## 8. Implementation steps

Sizes: S under 150 changed lines, M 150 to 600, L over 600, tests included. Developer order is by dependency; "parallel" means the steps
touch disjoint files.

| Step | What | Files touched | Size | Needs |
|---|---|---|---|---|
| 0 | Owner approvals (section 9, decisions 1 to 5); `cargo fetch` online once | none | n/a | - |
| 1 | Document model in proto: civil types, constants, `Schedule` and parts, `check_bounds`, `normalized`, `canonical_json`, `content_hash`, `static_findings` with every text of 4.8, the preview wire types | `crates/overseer-proto/src/schedule/{mod,consts,civil,findings,preview}.rs`, `crates/overseer-proto/src/lib.rs` (`pub mod schedule;` and re-exports only) | L | 0 |
| 2 | Zone layer: `zone.rs` traits and `FixtureZone`, `zone_jiff.rs` (the spike's logic), `time.rs`, crate skeleton and workspace entries | `Cargo.toml` (members, `overseer-schedule`, `jiff`), `crates/overseer-schedule/Cargo.toml`, `src/{lib,zone,zone_jiff,time}.rs` | M | 1 (types) |
| 3 | Search: `slots.rs`, `jitter.rs`, `search.rs`, window and blackout rules, `validate.rs`, `preview.rs` | `crates/overseer-schedule/src/{slots,jitter,search,validate,preview}.rs` | L | 1, 2 |
| 4 | Sentence | `crates/overseer-schedule/src/sentence.rs` | M | 1 |
| 5 | Vectors and tests: golden file, `rows.rs`, `dst.rs`, `validate.rs`, `sentence.rs`, `properties.rs`, `fuzz_lite.rs`, `no_clock.rs`, the `fuzz/` crate | `crates/overseer-schedule/tests/**`, `crates/overseer-schedule/fuzz/**` | L | 3, 4 (the golden file and test shells can start at step 2) |
| 6 | Protocol: `Operation::ScheduleDryRun`, `Reply::SchedulePreview`, `StatusInfo.features`, `check_limits`, `summary`, `is_mutating`, tests | `crates/overseer-proto/src/lib.rs` (variants, arms, tests), `crates/overseer-proto/src/approvals.rs` (test only), `crates/overseer/src/mcp.rs` (negative test only) | S | 1 |
| 7 | Executor: `Config.zoneinfo_dir`, `Config.host_zone`, `ops/schedule.rs`, the `handle` arm, `status.features`, tests | `crates/overseer-exec/Cargo.toml`, `src/config.rs`, `src/ops.rs` (one `mod` line and one arm), `src/ops/schedule.rs`, `tests/schedule_dry_run.rs`, the `Config` literals in `tests/exec_flow.rs`, `crates/overseer/tests/cli.rs`, `crates/overseerd/tests/chain.rs` | M | 3, 6 |
| 8 | CLI: `schedule preview`, local path, renderer | `crates/overseer/Cargo.toml`, `src/main.rs`, `src/lib.rs`, `src/schedule.rs`, `tests/cli.rs` | M | 3, 6 |
| 9 | App backend: dependency, `schedule.rs`, command, test | `app/src-tauri/Cargo.toml`, `src/schedule.rs`, `src/lib.rs` | S | 3 |
| 10 | App frontend: types, api, `schedule.ts` and tests, components, CSS, tab wiring | `app/src/lib/{types,api,derive,HostDetail,schedule,SchedulesTab,ScheduleBuilder,SchedulePreview}`, `app/src/lib/schedule.test.ts`, `app/src/styles/{views/schedules.css,components/schedule-preview.css,index.css}` | L | 6 (types), 9 for the local path; can start against a stub |
| 11 | Docs, dependency records, memory: the edits of section 10, `README.md`, `docs/REQUIREMENTS.md` (K5, K6 status wording), `docs/BUILD.md` versions row for `jiff` and tzdata, `deny.toml` check, `MEMORY.md` (private), the fuzz record | `docs/SCHEDULES.md`, `README.md`, `docs/REQUIREMENTS.md`, `docs/BUILD.md`, `MEMORY.md` | M | all |

**Parallel groups** (no shared file): after step 1 lands (types compile), run **A** steps 2 then 3, 4 and 5's data (crate files), **B**
step 6 (proto `lib.rs`), and **C** step 10's pure parts (`schedule.ts`, types, CSS, components against a stub). After 3 and 6:
steps 7, 8 and 9 touch three different crates and run in parallel. Step 5's test files can be written alongside 3 and 4 by a second
developer. Step 11 is last. The shared hot spots are `crates/overseer-proto/src/lib.rs` (steps 1 and 6: one line in step 1, then
step 6 owns it) and the three `Config` literals (step 7 only).

## 9. Owner decisions (genuinely the owner's; at most five)

1. **Approve `jiff` 1.x, with the bundled fallback, in the daemon workspace and therefore in the root executor** (section 2.4: four
   exact approvals). Recommend: yes, yes. Fallback if no: SCH-1 without `ScheduleDryRun` (client-side previews only).
2. **Default numbers that contradict each other:** `max_start_delay_minutes` 120 makes the accepted "3 h grace" unreachable (the
   effective catch-up is 2 hours, I11). Recommend: raise the default `max_start_delay_minutes` to 180 (retry's default 90 still fits),
   so the sentence says "within 3 hours". Alternative: keep 120 and state "2 hours".
3. **The `apply` step may carry per-run `RunOptions`, with the device's saved settings as floors** (section 1.3). Recommend: yes. It
   adds one optional field to the accepted data model and cannot loosen the device's settings.
4. **Fuzzing tooling:** a libFuzzer run needs a nightly toolchain and `cargo-fuzz` on the laptop (developer tools only; no host).
   Recommend: approve the install, run the targets once for the SCH-1 exit and keep the stable random-input harness in CI.
   Alternative: accept the stable harness alone as the exit evidence.
5. **A visible, preview-only Schedules tab in the app now** (a builder that cannot save yet) versus keeping it behind an
   "experimental" switch until SCH-2. Recommend: visible, with the banner of 6.2, because the owner asked to see the builder and
   the preview is the first honest use of it.

Everything else in this plan is a reversible implementation choice (module names, finding wording that a test pins, the
`--local` and `--now` flags).

## 10. Edits `docs/SCHEDULES.md` needs when SCH-1 is built

Not made now (this plan may not edit it): delete rule 2.4.8 and every "3.x tool"/`require_engine` mention (1, 2.1 steps table, 8.2
SCH-3); add `options` to the `apply` step and the 1.3 paragraph; replace the 2.4 intro with the bounds-versus-findings split
(I16); fix the row-15 text to 5399 and "half-open"; define "after", `at` order, window ownership, `anchor`, monthly shape,
the hash form, zone naming (I1 to I21); correct the 6.3 sentence to "within 2 hours" (or 3 if decision 2 is taken) and the
2.2, 4.3 and 6.3 example numbers (I19); `StatusInfo.features` string `schedule-preview/1`; tokens file `app/src/styles/tokens.css`;
mark rows 3 to 8 confirmed; record the time-zone decision and its approvals in section 9 question 8; update section 10's
"the workspace has no calendar or time-zone crate" after `jiff` lands.

## 11. Red team of this plan

- **A root process gains a third-party parser for files it did not write.** The files are root-owned system data or our own
  bundle; the code path has no write, no command and no network; and it is exercised first by a read-only operation. If the owner
  still prefers none, decision 1's fallback keeps SCH-1 whole minus the daemon path.
- **A hostile candidate (an agent) burns CPU.** Bounded at 50,000 candidates and 3660 days with an O(1) step each, a sub-second
  cost by estimate (inference), asserted by a test; it is a read, so no approval is asked, and `overseerd` limits connections.
- **The preview and the later fire could disagree.** One crate computes both; SCH-2 reuses `next_runs`, `resolve`, `window_bounds`
  and `jitter_delay` unchanged; the preview shows ranges, never a pretend instant.
- **The golden values are self-referential.** They are not: rows 3 to 8 were matched against `zdump` and two data sources, the
  southern rows against `zdump`, the epoch numbers and jitter values against Python computed before any Rust exists.
- **Scope creep.** Not in SCH-1: store, tick loop, conflicts, "right now", run records, templates, MCP tool, rings, saving. The
  only additions to the accepted design are the `apply` options field, `features`, `--local`/`--zone`/`--from`, and finding codes.
- **The proto crate grows by about a thousand lines.** Accepted: it follows `policy.rs` and `settings.rs`, and the alternative is a
  dependency cycle (section 3.1).

## 12. Evidence (what was read and run)

Read: `AGENTS.md`; `docs/SCHEDULES.md` (all); `docs/BUILD.md`; `docs/UPDATE_CLEAN_PARITY.md` (settings rows); `docs/REQUIREMENTS.md` (K5 to K7);
`crates/overseer-proto/src/{lib,settings,policy,approvals}.rs` (`Operation`, `Reply`, `StatusInfo`, `RunOptions`, `SkipStage`,
`is_mutating`, `check_limits`, `summary`, `class_of`, `slug`, `plain`); `crates/overseer-exec/src/{ops,config,server,main}.rs` and
`ops/tasks.rs` (`handle`, `begin`, `begin_internal`, `get_policy`, `Config`); `crates/overseerd/src/lib.rs` (audit on mutating
only); `crates/overseer/src/{main,lib,mcp}.rs` and `tests/cli.rs`; `crates/overseer-engine/src/{lib,apply,policy}.rs` (floors);
`deploy/overseer-exec.service.in`; `deny.toml`; `.github/workflows/ci.yml`; `app/src/lib/{HostDetail,Tabs,Panel,UpdateSettingsCard,daemon.svelte,api,types,derive.test}`;
`app/src-tauri/src/{lib,daemon}.rs`, `app/scripts/check-css.mjs`, `app/README.md` (Styling); `jiff` 1.1.0 and 1.0.3 sources and
manifests, `jiff-tzdb` 1.0.0, `jiff-core` 1.1.0 in `~/.cargo/registry`.

Run (read-only or in the session scratchpad): `cargo info jiff --offline` and `chrono-tz --offline` (the latter absent); `cargo tree
--offline -i` in the workspace and the app; `zdump -v -c 2026,2028` for Chicago, London, Sydney and `-c 2011,2012` for Apia;
`dpkg -l tzdata` (2026f); `head -1 /usr/share/zoneinfo/tzdata.zi`; `ls` of `dist/`; a spike crate (`jiff =1.0.3`, offline, glibc
and musl) printing the gap/fold instants, the lookup behaviour and the binary sizes; Python `hashlib` and `datetime` for the jitter
and epoch numbers. Nothing was installed, no repository file other than this one was written, no host was contacted.

## Built: deviations from this plan (2026-12-06)

- **Owner decisions applied:** `jiff` 1.1.0 (system tz data first, bundled fallback, linked into the root executor too); default
  `max_start_delay_minutes` 180 (so I11's "3 hours" sentence holds without a special case and `docs/SCHEDULES.md` says so); `apply` carries
  `options: RunOptions`, saved device settings are floors; fuzz evidence is the stable random-input harness
  (`crates/overseer-schedule/tests/fuzz_lite.rs`: 20,000 cases in the normal run, 2,000,000 with `--release -- --ignored`); the preview-only
  Schedules tab ships in the app.
- **Plan values that the crate disagreed with (the crate was right, or the plan's example was mis-set):** row 24b put its blackout start on
  2026-12-07, which leaves the 12-05 and 12-06 slots as runs, so the vector's blackout now starts 2026-12-05. Row 13b's "two-day lookback"
  for an interval did not keep `examined <= 5` with count 3; the vector starts the search at `from - jitter_secs` instead. The DST rows (3 to 8,
  Sydney, Lord Howe, Apia) all matched `zdump`.
- **`PreviewSkip` gained `notes`** (so `window_empty_day` reaches the reply), and `Limits` fields are `u32` on the wire.
- **`--zone` on the daemon path** rewrites `tz: "host"` to the given zone before sending (the protocol has no "assume this host zone" field);
  with `--local` it pins what `host` means.
- **Parity runs** are the shared vector file through the crate, the executor (vectors without `needs_now`, with `from` passed explicitly), the
  CLI `--local --now`, and the app backend's `preview_local`; the app's frontend is only a formatter.

