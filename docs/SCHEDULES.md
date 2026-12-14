# ./docs/SCHEDULES.md
# Schedules: a schedule builder that replicates between servers (design)

Status: **design accepted by the owner as written, with its recommendations (2026-12-06). SCH-1 (the preview: pure calendar crate, `ScheduleDryRun`, `overseer schedule preview`, a preview-only Schedules tab) was built on 2026-12-06 against fakes; the schedule store, the clock and anything that fires (SCH-2 onward) are not built.** (Drafted 2026-12-04.) Where building SCH-1 made a rule exact, section 2.6 records it; `docs/SCH1_PLAN.md` has the reasoning. This document otherwise still describes the design, not the code. It answers requirements **K5** (schedule builder, enforced by the daemon, honouring busy rules, holds and the
thermal guard) and **K6** (replicate a schedule between servers, as data through typed operations). Owner's words:
"we probably want to have a schedule builder as well that can replicate between servers too."

Legend: **[code]** is something read in this repository on 2026-12-04; **[proposal]** is this design's own choice;
**[inference]** is reasoning about behaviour that was not run or checked. Names in examples are neutral (`alice`,
`builder`, `fileserver`, `spare`, `laptop`); time zones are examples only.

## 0. The decisions in one screen

1. **The clock and the schedule store live in `overseer-exec`** (root, no network), next to the policy and the job
   slot. A schedule fires by calling the same handlers a person's typed operation calls, so every guard on the path is
   the real one. Not systemd timers, not `overseerd` (section 3).
2. **A schedule is data, never a command.** Steps are a closed set: `plan`, `apply`, `restart_services`, `reboot`,
   `task` (a named policy task). When is a typed calendar rule (not a text expression) plus time zone, jitter, a
   maintenance window and blackout dates.
3. **An unattended run has nobody to read a warning, so for scheduled runs a busy rule set to `warn` counts as `block`.**
   Holds, the thermal blocker, the verdict id and "one job at a time" apply unchanged.
4. **Missed runs after downtime:** at most one catch-up, only inside the window and within a grace period (default
   3 h); never a burst. DST: a time inside the spring gap fires at the first instant after the gap; a time that occurs
   twice fires once, on the first occurrence.
5. **Replication is controller-driven.** Templates live in the controller's own config folder, not on a server. A push
   is: diff, host-side dry run, `ScheduleSet` with the revision the diff saw. Servers never talk to each other.
6. **Agents get read tools only** in v1 (list, show, preview, history). A schedule is standing authority, so creating
   or editing one is a person's act, like editing the policy.
7. **Smallest useful slice first:** schedules whose only steps are `plan` and `apply`, on one host, then reboot and
   restart steps, then templates and fleet push (section 8).

Riskiest part: **an unattended reboot or upgrade fired by a clock** (wrong time, wrong host, everything at once).
Everything in sections 5 and 7 exists to bound that. Questions for the owner are in section 9.

### Requirements map (what this design covers)

| Ask | Where | Covered by |
|---|---|---|
| K5 schedule builder, enforced by the daemon | `docs/REQUIREMENTS.md` K5 | sections 2 to 4, 6 |
| K6 replicate between servers, as typed data | K6 | section 5 |
| D1 "replace `unattended-upgrades` with the tool's schedule" | D1, DESIGN 10 (`ScheduleSet`) | a schedule *is* the replacement; the three Ubuntu units are still switched off by the existing `ServiceControl` flow, as a separate, explicit step |
| C4 maintenance windows | C4, DESIGN 6 | per-schedule window (host-local); fleet-wide windows are template data |
| C5 waves / rings | C5 | calendar-offset rings and an optional controller-gated progressive rollout (section 5.5) |
| E2 `auto` mode "limited to a maintenance window" | E2 | not touched; see open question 12 |

## 1. Requirements, non-goals, invariants

### Requirements

- R1 Define when an update run (and optionally a restart or reboot) happens, per host, from the dashboard or CLI.
- R2 The daemon enforces it with nobody connected: the host fires its own schedule; the app can be closed.
- R3 It honours busy rules, queue holds, the thermal blocker, policy holds, the fleet policy and the verdict.
- R4 After downtime it behaves predictably (section 2.5) and says what it did.
- R5 Build once, copy to other servers, see which servers differ, undo (section 5).
- R6 Every fire, skip and refusal is recorded and visible; nothing runs unaudited.
- R7 The person sees, before saving, the next runs and the conflicts (dry run).

### Non-goals (v1)

- No scheduled **shutdown**, `ServiceControl`, `SetOverride`, `SetPolicy`, or arbitrary task. No command text, no new hook
  creation (hooks stay person-installed files that a task names).
- No cross-host coordination by servers ("at most 2 hosts reboot at once" cannot be enforced host-side; it is a planner
  warning in the controller, section 5.5). No server-to-server traffic, no new listener, no network egress from root.
- No email, webhook or phone push from servers. Outcomes are records that the app reads and turns into its own desktop
  notification (H6). Phone push stays deferred (E3).
- No systemd calendar string on the wire, no cron syntax, no sub-minute or per-second precision.
- No replacement of the host's `update-clean` timers: they are neither managed nor depended on (section 3.4).

### Guards that must always hold (a schedule can narrow them, never widen them)

| Guard | How a schedule meets it |
|---|---|
| Busy rules | The run reads the host policy's busy rules (`busy_now`) before **every mutating step**. Scheduled runs treat `warn` as `block`. [proposal] The manual path keeps `warn` for a human. [code: `guard_busy` blocks only on `OnBusy::Block`, and only for restart and reboot] |
| Holds | The queue hold (`held` flag) stops a fire: the scheduler starts jobs through `begin`, which refuses when held, **not** `begin_internal`, which ignores a hold. [code] Package holds (`protect`/`forbid`, held packages) stay in the engine's apply stages. |
| Thermal blocker | A reboot step inherits the verdict's blocker. [code: `thermal_blocker` adds a verdict blocker on a fresh `critical`] For `apply`, the schedule checks the same reading and defers while critical or hot (stale or missing never blocks, as I4). [proposal] |
| Verdict id | A reboot step reads a fresh verdict **after** the apply step, requires `action=reboot` and no blockers, and passes its id to the `Reboot` handler, which re-reads and compares. [code: `reboot` checks `verdict_id` equality] |
| Never SIGKILL `apt`/`dpkg`/`snap` | The scheduler never signals anything. A run that overruns its time limit stops starting **new steps**; it is not interrupted (an automatic interrupt of a running upgrade is worse than a late one). Person-initiated `Interrupt` keeps SIGINT then SIGTERM. |
| No `virsh destroy` | No step can express it. A reboot runs the host's own before-reboot tasks (graceful VM shutdown, never forced). |
| One job at a time | Steps run one at a time through `begin`; a fire that finds the slot taken is "busy" (retry or skip), never queued behind. [code] |
| Nothing unaudited | Each run writes an audit line **before** its first mutating step; if the line cannot be written, the run is refused (the same rule `overseerd` applies). Section 4.3. |
| No Python, no `update-clean` dependence | Rust only. Restart and reboot run in the Rust engine (E3 and E4, 2026-12-04 and 2026-12-06; `require_engine` no longer exists). The schedule, its clock and its history never need `update-clean`. |
| Typed operations only | Section 4. Every new operation is a variant of `Operation` with validated fields and `deny_unknown_fields`. [code] |
| No network listener | Nothing in this design opens one. Fires come from an in-process clock; controllers reach the daemon the way they do today (SSH bridge). |

## 2. The data model

### 2.1 A schedule on a host (version 1)

One host holds up to **16** schedules. Each is one JSON document. Fields marked *daemon* are set by the executor and
replaced if a client sends them.

```json
{
  "id": "nightly-updates",
  "title": "Nightly updates",
  "note": "Patch overnight; reboot only if a new kernel needs it. Owner asked for Tuesday and Thursday.",
  "enabled": true,

  "when": {
    "tz": "America/Chicago",
    "rule": { "kind": "weekly", "on": ["tue", "thu"], "at": ["03:30"] },
    "jitter_secs": 1200,
    "window": { "from": "02:00", "to": "05:00" },
    "blackouts": [ { "from": "2026-12-24", "to": "2026-12-26", "why": "holiday freeze" } ]
  },

  "steps": [
    { "kind": "apply",            "on_refused": "stop" },
    { "kind": "restart_services", "on_refused": "continue" },
    { "kind": "reboot",           "on_refused": "stop" }
  ],

  "limits": {
    "max_start_delay_minutes": 180,
    "max_runtime_minutes": 240,
    "max_reboots_per_7d": 1,
    "min_gap_minutes": 60,
    "pause_after_failures": 3
  },
  "missed": { "mode": "run_once_in_window", "grace_minutes": 180 },
  "retry":  { "every_minutes": 10, "for_minutes": 90 },

  "origin": { "template": "fleet-nightly", "template_revision": 3 },

  "revision": 7,
  "hash": "sha256:9f2c...",
  "edited_by": "alice",
  "edited_at": 1796400000
}
```

`revision`, `hash`, `edited_by` and `edited_at` are the *daemon* fields (shown here as read back; a client may omit
them). `origin` is client-supplied provenance (set by a push), informational, and not part of the content hash.

**What runs** (`steps`, 1 to 6, in order, each with `on_refused`: `stop` ends the run, `continue` goes on):

| `kind` | Does | Notes |
|---|---|---|
| `plan` | The read-only plan; its summary becomes the run's outcome | "Check and tell me" schedules; the safest first schedule on any host. Runs with the options of the schedule's `apply` step when there is one, so the plan describes what the apply will do |
| `apply` | `Apply{All}`: the unattended update run (13 steps, never reboots) | `Packages` scope is not schedulable: names go stale. Carries an optional `options` (the same `RunOptions` as `Apply` and `Plan`, default omitted): a schedule may ask for a safe upgrade or extra skipped stages for its own runs. The device's saved update settings (K7) are **floors**: the run uses them first, then the step's options, so a schedule can only tighten, never loosen, and locks are the device's, never the schedule's |
| `restart_services` | Restart what the fresh verdict lists as restartable (`RestartServices{[]}`) | |
| `reboot` | Fresh verdict, must say `reboot` with no blockers, then `Reboot{verdict_id}` | Last step only; needs a window and `max_reboots_per_7d` |
| `task {id}` | Run one **policy task** by id, standalone | Only kinds `run_hook`, `start_vms`, `start_containers`; the schedule stores the task's content hash (`task_hash`, *daemon*) and refuses to run if the task changed or is disabled, so editing the policy cannot silently change what a schedule does. `shutdown_vms` and `stop_containers` are valid only inside a reboot sequence. |

**When** (`when`):

- `tz`: `"UTC"`, `"host"` (the host's own zone, re-read each tick), or an IANA name present in the host's tz data. Directory entries that are not places (`localtime`, `posixrules`, `Factory`, `Etc/Unknown`, and anything under `posix/` or `right/`) are refused as unknown zones: `localtime` would mean a different zone on each machine and sidestep `host`.
  The builder writes an **explicit zone** by default (filled from the host), so a host whose zone setting changes does
  not silently move its schedule; `"host"` is a deliberate choice for templates that should follow each host's local
  time (section 5.3).
- `rule` (typed; the builder's presets map one to one):

| `kind` | Fields | Builder wording |
|---|---|---|
| `daily` | `at` | Every day at 03:30 |
| `weekly` | `on` (mon..sun), `at` | Tuesdays and Thursdays at 03:30 |
| `monthly` | `days` (each 1..28 or `"last"`, increasing, `last` at the end) **or** `nth` (`1..4`/`"last"`) + `weekday` (both or neither is an error); `at` | The 1st and 15th; the first Sunday; the last day |
| `once` | `on` (date), `at` | One time only (a one-off patch night) |
| `interval` | `every_minutes` (60..10080), `anchor` (local date-time) | Every 6 hours from ...; counted in elapsed time, so DST never shifts it |

  `at` is 1 to 4 `HH:MM` values (minutes precision) that must already be sorted and unique: an unsorted list is **refused** (the builder sorts first), so the content hash has one form. Days 29 to 31 are refused (the builder offers "last
  day"): "the 31st" silently skipping short months is a trap.
- `jitter_secs` (0..21600): a random delay added to each slot. It is **deterministic**: the first 8 bytes of
  SHA-256(`host_salt` ‖ `id` ‖ `slot_key`), big-endian, modulo `jitter+1`. `host_salt` is 16 random bytes made when the
  store is first created. So a restart never re-rolls a slot, a preview can say "between 03:30 and 03:50", and the same
  template spreads differently on each host with no coordination. The hash input is `salt[16] 0x00 id 0x00 slot_key` (separated, so different pairs cannot collide). With a window the cap is `min(jitter, window_end - base - 1)` seconds and never reaches the next slot (`next_slot_base - base - 1`), so jitter alone never pushes a run outside its half-open window or past the following run. The preview has no salt before the store exists, so it shows the **range** `[due, due + cap]`, never an instant.
- `window` (optional, local time, may cross midnight): mutating steps may **start** only inside it. Every `at` must
  lie inside it (validation, a clock-time test that reads a crossing window circularly). A run already started is never stopped at the window's end.
- `blackouts` (0..50 `{from, to, why}` local dates, inclusive, each at most 366 days): a slot whose **nominal local
  date** is blacked out is skipped and recorded (`skipped_blackout`).

**Limits and policy** (all with defaults; the builder shows them in plain words):

| Field | Meaning | Default |
|---|---|---|
| `limits.max_start_delay_minutes` (5..1440) | A slot may start at most this long after it was due (retries and catch-up included) | 180 (owner, 2026-12-06: so the default catch-up, the smaller of this and `grace_minutes`, is the 3 hours the sentence says) |
| `limits.max_runtime_minutes` (30..1440) | After this the run starts no new step; nothing is interrupted | 240 |
| `limits.max_reboots_per_7d` (1..7) | Rolling 7 days, counted from reboots **started by any schedule or run-now**; required with a `reboot` step | none (reboot refused without it) |
| `limits.min_gap_minutes` (5..10080) | Refuse a fire if this schedule's previous run started more recently (the DST and clock-step backstop; run-now exempt) | 60 |
| `limits.pause_after_failures` (0..10, 0 = never) | The host-side circuit breaker: after N consecutive `failed` runs the schedule pauses itself (needs attention) | 3 |
| `missed.mode` | `skip`, `run_once_in_window`, `run_once` (`run_once` is refused when a `reboot` step exists) | `run_once_in_window` |
| `missed.grace_minutes` (15..1440) | How late a catch-up may be | 180 |
| `retry` (`every_minutes` 1..120, `for_minutes` 1..1440, or `null`) | How a **transient refusal** (job running, queue held, busy rule, thermal, package lock held, exit 75) is retried inside `max_start_delay_minutes` | every 10 for 90 when omitted, never longer than `max_start_delay_minutes`; an explicit value is checked strictly; `null` is no retry |

**Overlap rules.** A slot due while this or any other job runs is "busy": retried per `retry`, else
`skipped_busy`. At most **one** pending slot per schedule exists (never a pile-up). Two schedules due together run in id
order, the second waiting on its own `retry`. A run still in flight at the next slot makes that slot `skipped_busy`.

**When a guard refuses.** The step's `on_refused` decides: `stop` ends the run with outcome `refused_guard`, the guard's
reason copied into the record; `continue` records the refusal and moves on (typical for `restart_services` after
`apply`). A *transient* refusal is retried first; a *permanent* one (policy file error, hook missing or changed task,
tool too old, fleet-policy block exit 3) is not retried and sets `needs_attention`. A refusal never counts as a failure for
`pause_after_failures`; a step that **ran and failed** does.

### 2.2 Records the daemon keeps

**Run record** (one per slot that reached evaluation; capped at 500 lines or 1 MiB, then rotated once):

```json
{ "run": "r-1796443800-0", "schedule": "nightly-updates", "revision": 7,
  "slot": "2026-12-08T03:30", "due_utc": 1796718600, "trigger": "calendar",
  "started": 1796719301, "ended": 1796722950,
  "outcome": "ok_rebooted",
  "steps": [ { "kind": "apply", "job": "j1796719302-001", "outcome": "ok" },
             { "kind": "restart_services", "outcome": "refused", "note": "no service needs a restart" },
             { "kind": "reboot", "job": "j1796722900-002", "outcome": "ok", "note": "boot id changed" } ] }
```

`trigger` is `calendar`, `retry`, `catch_up` or `manual`. `outcome` is a closed list: `ok`, `ok_nothing_to_do`,
`ok_rebooted`, `failed`, `interrupted`, `refused_guard`, `refused_audit`, `refused_changed` (a task or schedule changed
under it), `skipped_blackout`, `skipped_window`, `skipped_missed`, `skipped_held`, `skipped_busy`,
`skipped_disabled`, `skipped_clock`, `skipped_gap`. Notes are short fixed phrases plus validated names, never raw tool
output (tool output is untrusted data; the job log already holds it).

**Per-schedule runtime state** (separate from the definition, so editing never resets history):
`last_slot_key`, a ring of the last 64 fired slot keys, `consecutive_failures`, `paused` (reason, since),
`needs_attention`, the in-flight run (step, job id, `boot_id` at the reboot step), and the store's `high_water` wall
time.

### 2.3 Revisions, hash, who edited

- **Per-schedule revision**, a counter that starts at 1 and **never decreases or repeats**, even across remove and
  re-create (a tombstone keeps the last number) and across rollback (a rollback writes a *new* revision with old
  content). Compare-and-set is per schedule: every mutating operation names the revision the client read
  (`expect_revision`, 0 = "create"), exactly as `SetPolicy{expect_revision}` does. [code: policy precedent] Two people
  editing different schedules do not collide; two editing the same one get `Stale` and re-read.
- **Content hash**: `sha256:` plus 64 lowercase hex of the canonical JSON of every client-settable field **except** `origin` and the daemon fields. Canonical means the fully defaulted document (every field written, the effective retry included), keys sorted by the code (not by `serde_json`'s map), no whitespace, integers only, lists in their strict order. So "same content" is decidable across hosts without comparing text, and a template revision bump with
  identical effective content is not drift. `enabled` is content.
- **Who edited**: `edited_by` (the authenticated account name, never client-claimed) and `edited_at` stamped by the
  executor, unchanged when a re-save changes nothing, as `set_policy` does for tasks. [code]
- **History**: the last **10** revisions per schedule are kept (content, `edited_by`, `edited_at`, hash) for diff and rollback.

### 2.4 Validation rules (reported as findings; the protocol enforces only bounds)

Two layers (decided building SCH-1). The protocol's `check_limits` enforces **bounds only** (sizes, counts, `count` 1 to 20, `from` between the years 2000 and 2100), so an oversized request is refused cheaply. A document that is not the right JSON shape (an unknown field, a wrong type, a bad `HH:MM` or date) fails at decode with serde's own message. **Every rule below is a finding** in the reply, with a JSON path, a severity and an exact text, so a draft with mistakes is explained instead of refused. The executor re-checks against live state when a schedule is saved (SCH-2).

1. `id` is a slug (lowercase letters, digits, `-`, up to 40; the same rule as task ids). At most 16 schedules.
2. `title` 1 to 80 plain characters; `note` at most 500, no control characters; unknown fields are errors.
3. `tz` charset checked in the protocol (`A-Za-z0-9_+-/`, at most 64); resolved against the host's tz data in the
   executor; an unknown zone is an error.
4. Rule shape as in the table above; `once` must be strictly after `now` as an instant (not a date; `now` is a parameter); `interval.every_minutes` at least 60.
5. `window.from != window.to`; every resolved `at` is inside the window; a window shorter than 30 minutes is refused
   when a mutating step exists.
6. Steps: 1 to 6; at most one `apply`; at most one `reboot` and only as the last step; `restart_services` is before
   `reboot`; a `reboot` step requires `window` and `limits.max_reboots_per_7d`; `task` ids must exist, be enabled and be
   an allowed kind.
7. `missed.mode = run_once` with a `reboot` step is refused; `retry.for_minutes <= limits.max_start_delay_minutes`.
8. `ScheduleSet` carries `expect_host`, the host's own name, and the executor refuses a mismatch (the same guard as
   `Shutdown{host}`) so a push meant for one server cannot land on another after an address changes hands. [code:
   `shutdown` compares `hostname_path`]
9. Computation is bounded: next-fire search stops after 3660 days or 50,000 candidate slots (every slot examined, listed or skipped); a schedule
   that yields no fire in that span is valid but flagged "never fires" with its reason (`rule_ended`, `blackouts`, `window`, `search_limit`).

### 2.5 Time rules (these are the contract; section 8 pins them with a table)

- **Nominal slot**: the local calendar date and `HH:MM` the rule names. `slot_key` is `YYYY-MM-DDTHH:MM` (interval
  rule: `anchor+k`). A slot fires **at most once**: keys are remembered in the fired ring.
- **Gap** (local time that does not exist, spring forward): the slot fires at the **first valid instant after the gap**.
  Two `at` values that collapse to one instant make one run.
- **Overlap** (local time that occurs twice, fall back): fires once, on the **first** occurrence. The second never fires.
- **Blackout and window** are judged on the nominal local date and the resolved start instant respectively.
- **Missed slots** (the daemon or host was down, or a tick was late): evaluated at start-up and on a clock step. All
  slots in `(last_evaluated, now]` collapse to the **latest** one. It runs as `catch_up` only if `missed.mode`
  allows, `now` is inside the window (when one exists) and within `grace_minutes` of its due time and
  `max_start_delay_minutes`; otherwise `skipped_missed`. Never more than one catch-up per schedule per start.
- **First start with no state** (new install, state wiped): `last_evaluated = now`; nothing is caught up.
- **Clock sanity**: the executor persists a high-water wall time. If `now` is behind it by more than 5 minutes, all
  fires are held (`skipped_clock`) until the clock passes it again. A forward step of more than 36 hours never triggers
  catch-up beyond `grace_minutes`. If the host reports an unsynchronised clock (a readable systemd-timesyncd marker, to be
  verified per host), fires are held. [inference: the marker path and its presence on other NTP clients need checking]

### 2.6 Rules made exact while building SCH-1 (2026-12-06; the code and `tests/golden/schedule_vectors.json` are the reference)

- **Windows** are half-open `[from, to)`; `from == to` is refused; `from > to` crosses midnight. A slot at local `(D, t)` belongs to the
  window that **starts** on `D` when the window does not cross midnight or `t >= from`, else on `D - 1`. The window's edges are resolved
  like any local time (gap and fold rules below). A clock change that leaves a window empty skips that day's slot (`window_empty_day`).
  The window applies to every schedule, plan-only ones included; the 30-minute minimum only when a step changes the server
  (`apply`, `restart_services`, `reboot`, `task`).
- **One resolver for every local time** (`at`, an interval's `anchor`, a window edge): a unique time gives itself; a **gap** gives the
  first instant after the gap (the transition instant: right for a 30-minute gap such as Lord Howe and for a whole skipped day such
  as Apia); a **fold** gives the first occurrence. It never decreases as the local time increases (a property test).
- **"After"**: a run is listed when its **latest possible** instant (`due` plus the delay cap) is strictly after `from`; a skipped slot is
  listed when its `due` is strictly after `from`. With no random delay both mean "strictly after".
- **Jitter** must be shorter than the nominal spacing between runs (`jitter_spacing`), and each slot's cap also stays below the next slot,
  so fire instants strictly increase on every day, clock-change days included. Two `at` values that fall on one instant make one run
  under the earliest key, with a `Merged` note for the others.
- **Interval**: `anchor` is `YYYY-MM-DDTHH:MM` in the schedule's zone; slots are `anchor + k * every_minutes * 60` seconds for `k >= 0`,
  found arithmetically (never walked), key `anchor+k`. Blackouts judge the local date of the slot's instant; a window skips slots outside it.
- **Monthly**: `days` (integers 1 to 28 or the string `last`, increasing, `last` at the end, at most 29 entries) **or** `nth`
  (1 to 4 or `last`) with `weekday`. `[28, "last"]` in February is one date.
- **`once`** is checked as an instant strictly after `now`. A `once` already fired shows no runs and `never_fires.reason = rule_ended`.
  A `once` inside a blackout is valid and "never fires".
- **Time zones**: `UTC` always resolves with no data; `host` means the zone the evaluating computer reports (`--zone` on the CLI supplies
  it); any other name must match the data's canonical case exactly (the library is case-insensitive, so the code compares) and use only
  `A-Za-z0-9_+-/`, at most 64 characters, no empty segment. No alias translation. The preview names where the data came from
  (`system`, `bundled`, or `none` for UTC) and its tzdata version, and says whether the server or the computer asking did the maths.
- **Blackouts**: sorted by `from`, not overlapping, each `from <= to`, at most 366 days, years 2000 to 2099 everywhere. A run that starts on the last evening of 2099 can still finish (its random delay) in 2100; its `local_latest` is then a normal date and time text (`2100-01-01T01:00:00`), never a bare number, and a preview asked for with any `from` (the CLI's `--local` accepts any whole number) returns an answer without panicking.
- **Steps**: `plan` only first; one each of `plan`, `apply`, `restart_services`, `reboot`; `task` ids unique and before `reboot`;
  at most 6; `reboot` last, with a window and `max_reboots_per_7d`.
- **What the preview does not do**: it reads no store, no clock tick and no policy file apart from the server-side checks that a `task`
  step names an existing, enabled task of an allowed kind; conflicts with other schedules and the "right now" guard check belong to SCH-2,
  where the same guard functions the tick loop uses exist. The Schedules tab shows the app's own poll (`held`, busy items) as a "Right now" line.
- **Versioning**: the document has no version field. Capability is `StatusInfo.features` (`schedule-preview/1`); a later field is additive with a
  default, and an older daemon refuses unknown fields, which fails safe.

## 3. Where the timer lives

### 3.1 Candidates, compared honestly

| | A. In `overseer-exec` (store + clock) | B. systemd timers (via units) | C. In `overseerd` (store + clock) |
|---|---|---|---|
| Guards on the path | The fire calls the real handlers (`apply`, `reboot`, `guard_busy`, `begin`) in the same process | A timer starts a service that runs a client, which calls the daemon; guards are the same but evaluated one process hop later | Calls handlers over the executor socket as a client |
| Creates units? | No | **Yes, and the current mechanism cannot.** `SetOverride` needs an existing unit with a file, and its allow-list has no `ExecStart`; so B needs either a new "write a unit" operation (a new root write surface) or shipped template units [code] | No |
| Calendar fidelity | Ours (typed rules), exact in preview | systemd's `OnCalendar` (and `Persistent`, `RandomizedDelaySec`), battle-tested; its time-zone suffix support depends on the systemd version [inference] | Ours |
| Blackouts, windows, missed policy, guards | In the same code as the clock | **Cannot be expressed in a timer**: the unit fires and our code decides to skip, so there are two sources of truth and a preview that must match systemd's calendar maths exactly | In the same code |
| Audit of fires | Needs its own audit file (exec has none today) | Fire appears as a normal client request, audited by `overseerd`, as the service account (indistinguishable from a person using that account) | **Free**: `handle()` already audits before forwarding and refuses if unwritable [code] |
| Survives reboot / restart | Needs our own persisted state (done in 3.3) | systemd owns it (`Persistent=true`) | Needs our own persisted state |
| Root attack surface | **Grows** (calendar maths and a tz database in root) | Grows differently (unit-file writes) | Smallest root; but the unprivileged process that faces the future network listener (S5) gains standing authority |
| Visible to the host admin | Only through Overseer | `systemctl list-timers` | Only through Overseer |
| Replication-friendly | One typed document | Units spread over files; drift = file drift | One typed document |
| Single owner of "one job at a time", `held`, boot id, policy | Yes | No | No (polls) |

### 3.2 Choice: A, with the root-surface cost contained [proposal]

Why: the property that matters is that a fire is *indistinguishable from a person pressing the button, minus the
person*. That is only guaranteed when the fire calls the same handlers inside the process that owns the job slot, the
queue hold, the policy and the boot id. [code: `resume_after_reboot` already starts jobs from inside the executor
through `begin_internal`, with a persisted marker and a boot-id check, so the executor already has this shape.] B cannot
express most of what the owner asked for (blackouts, windows, "honour busy rules") without a second brain. C is the
runner-up (audit comes free), but it puts standing authority in the process that will gain a network listener, and the
executor must still re-validate everything.

Costs, stated plainly: root code grows by a thin driver (tick loop, run state machine, store), and the executor needs
a tz database. Containment:

- The calendar maths is a separate **pure crate** (`overseer-schedule`): no I/O, no `unsafe`, deterministic, with a
  `Clock` trait for tests, shared by the executor (to fire), the CLI and the app's backend (to preview). One
  implementation, so the preview cannot disagree with the fire. [proposal]
- The driver never executes anything itself: it calls existing handlers with `who = "schedule.<id>"`.
- Time zone data: prefer the host's `/usr/share/zoneinfo`, fall back to an embedded database; the dry run reports which
  source it used. A new dependency in the root executor needs the owner's approval and a freshness check at build
  time (open question 8). [proposal]
- A host-local kill switch that needs no app: a root-owned file `/etc/overseer/schedules.disabled` makes every tick
  fire nothing (checked each tick), alongside the existing queue `Hold`. [proposal]

### 3.3 What survives what

| Event | Definitions | Fired-slot memory | A run in flight | Result |
|---|---|---|---|---|
| `overseer-exec` restart (SIGTERM) | kept (`schedules.json`) | kept | stop waits for the job (existing drain); nothing new starts | slots due while down: missed policy at start |
| `overseer-exec` crash / kill | kept (atomic rename) | kept | job record becomes `Interrupted` [code: `recover`]; run becomes `interrupted`; **never resumed** | next slot normal; person may run-now |
| `overseerd` restart | untouched | untouched | untouched | no effect (it holds no schedule state) |
| Reboot started by the schedule | kept | kept | run's reboot step recorded with the pre-reboot `boot_id` | after boot: boot id changed means `ok_rebooted`; same boot id means `failed`. The job store alone is not trusted: it marks any interrupted `reboot*` job `Ok` [code], so the run checks the boot id itself |
| Power loss / host crash | kept | kept | as a crash | start-up catch-up rules |
| Clock steps | kept | kept | none | section 2.5 clock sanity |
| Daemon upgrade while a run is in flight | kept | kept | unit stop drains (up to the unit's 30 min stop timeout) [code] | a slot missed meanwhile follows the missed policy |
| State file torn or unreadable | definitions fall back to the last good copy | rebuilt as "everything before now is fired" | none | no replays; a note is logged and `needs_attention` is set |
| App or controller offline | untouched | untouched | untouched | the host keeps firing its own schedule (R2) |

Persistence (all under the executor's state directory, root only, files 0600, atomic write-then-rename like
`policy.json`) [code: `write_private`]:

```
/var/lib/overseer/schedules/
  schedules.json    definitions, per-schedule revision, 10-revision history, tombstones, host_salt
  state.json        runtime state (section 2.2)
  runs.jsonl        run records (bounded, rotated once)
  audit.jsonl       scheduler audit lines (append-only, bounded, rotated)
```

### 3.4 Neighbours on the same host

- **Ubuntu's `unattended-upgrades` and the `apt-daily*` timers** are untouched by schedules. The builder shows the
  existing "automatic updates are on" notice (`autoUpdateState`) and offers the existing, separately confirmed
  `ServiceControl` steps to switch them off. Two updaters are still safe: the update run takes the shared lock
  (`/run/update-clean.lock`) and a held lock is exit 75, which the schedule treats as a transient refusal (retried).
  [code: ENGINE_PORT E2]
- **`update-clean`'s own timer** (the reference's example `update-clean.timer`: nightly 03:30, 20 min random delay,
  `Persistent=true`) [code] may exist on a host. The builder warns when a `*.timer` named like it is enabled ("two
  schedules will both update this host"). Nothing is read from or written to it.

## 4. Typed operations, audit, approvals, CLI

### 4.1 New `Operation` variants

All are additive; an old daemon answers an unknown `op` with `Invalid` [code: `deny_unknown_fields`; inference that the
message shape is stable]. `StatusInfo` gains `features: Vec<String>` (`#[serde(default)]`), containing `"schedule-preview/1"` since SCH-1 (a later slice adds its own string, e.g. `"schedules/1"`),
so a controller can detect support without parsing an error. [built in SCH-1 for the preview] `PROTOCOL_VERSION` stays 1. [inference]

| Operation | Fields | Mutating | Agent class | Notes |
|---|---|---|---|---|
| `ScheduleList{}` | none | no | read | summaries: id, title, enabled, revision, hash, origin, next fire (UTC and local), last outcome, paused/attention, plus clock info (`now`, host zone, tz source) |
| `ScheduleGet{id, revision?}` | id, optional revision | no | read | full document, or an older revision from history; also the revision list |
| `ScheduleDryRun{target, count, from?}` | `target` is a candidate document **or** a saved id (+ revision); `count` 1..20 | no | read | next fires with notes (DST gap/overlap, jitter range, blackout/window skips), host-side validation findings, conflicts (section 6.3) and a "right now" guard check (held, busy, thermal, hooks, tool, policy). Changes nothing, starts no job |
| `ScheduleSet{id, expect_revision, expect_host, schedule}` | | **yes** | none | create (`expect_revision` 0) or replace; validated; stamps `edited_by/at`; returns the stored document |
| `ScheduleEnable{id, expect_revision, enabled}` | | **yes** | none | one operation for enable and disable (the CLI has both verbs); enabling also clears a breaker pause and `needs_attention` |
| `ScheduleRunNow{id, expect_revision}` | | **yes** | none | runs the **stored** revision now (trigger `manual`): skips calendar, window and blackout (a person chose now), never the guards; counts toward `max_reboots_per_7d` |
| `ScheduleRollback{id, to_revision, expect_revision}` | | **yes** | none | writes a new revision with the old content |
| `ScheduleRemove{id, expect_revision}` | | **yes** | none | leaves a tombstone so an old push cannot resurrect it |
| `ScheduleHistory{id?, limit, from?}` | | no | read | run records, newest first |

Mutating flag. [code] `is_mutating` lists the read-only variants and treats everything else as mutating, so a new
variant is **mutating by default** and the audit-before-forward rule applies without anyone remembering to add it; the
five read variants above must be added to that list and to the existing test that enumerates the sets. `summary()` is
what reaches the audit log and "never contains anything but validated names": it prints ids, revisions, a hash prefix,
step kinds, the tz name and the rule kind, never `title`, `note` or `why`.

### 4.2 What the executor does

- Mutating operations take one mutex, read-modify-write the store, write atomically, and return the stored result.
  They are refused while the executor drains, and `ScheduleSet`/`Rollback` are allowed while a job runs (they change
  data, not the machine), unlike unit overrides. [code: `guard_edit` refuses during a job; schedules deliberately do not,
  because a nightly run would otherwise make the schedule uneditable for hours]
- The tick loop wakes at most every 30 s (a capped sleep, so a clock step is noticed within one tick), re-reads
  `now` each time, and fires nothing when draining, when the disable file exists, or when the clock gate trips.
- A fire starts a **run**: audit line, then steps in order, each by calling the existing handler (`apply`,
  `restart_services`, `reboot`, a task runner) with `who = "schedule.<id>"` and waiting for its job to end before the
  next step. Job records show `requested_by = schedule.nightly-updates`, so the Activity tab already says who.

### 4.3 Audit lines

Executor-side, in `schedules/audit.jsonl`, same shape as the daemon's `AuditLine` plus the slot, written before the
first mutating step and again at the end; the run is refused if the line cannot be written. [code: shape and rule from
`overseerd::audit`; the executor having its own file is the proposal, because fires have no `overseerd` request.]

```json
{"ts":1796719301,"uid":0,"user":"schedule.nightly-updates","op":"run slot 2026-12-08T03:30 rev 7 [apply restart_services reboot]","mutating":true,"outcome":"attempt"}
{"ts":1796722950,"uid":0,"user":"schedule.nightly-updates","op":"run slot 2026-12-08T03:30 rev 7","mutating":true,"outcome":"ok_rebooted"}
```

A person's edit is audited by `overseerd` before forwarding, as every mutating operation is:

```json
{"ts":1796400000,"uid":1000,"user":"alice","op":"set schedule nightly-updates (from revision 6): weekly tue,thu at 03:30 America/Chicago, steps [apply restart_services reboot], hash 9f2c1a","mutating":true,"outcome":"attempt"}
```

### 4.4 Approval modes and agents

- Agents (MCP) get **read tools only** in v1: `schedule_list`, `schedule_show`, `schedule_preview`, `schedule_history`.
  `class_of` returns `None` for every mutating schedule operation, so there is no `request_*` tool for them, the same
  treatment as `SetPolicy`, holds and overrides. [code: `class_of`] Reason: approving "reboot now" is a one-off; a schedule
  is **standing authority** ("reboot every Tuesday"), and an injected agent must not be able to create it even on a host
  set to `auto`.
- The per-host `ask`/`auto` modes govern **agent requests**. They do not gate the scheduler: a schedule is a
  person-authored authorisation, recorded with who and when. This is stated in the app next to the mode switches.
- Honest limit (same as E2): an agent with a shell as the same user can call the CLI. The structural bounds that do not
  depend on identity are the closed step set, required windows and reboot budgets, the audit trail and drift display.
- Later option (not v1): an agent *proposes* a schedule; the proposal lands in the approvals book as a diff against the
  current revision and binds to its hash; only a person applies it (open question 5).

### 4.5 CLI

On the host, or remotely through `ssh host overseer ...`. All accept `--json`.

```bash
overseer schedule list
overseer schedule show nightly-updates [--revision 5]
overseer schedule preview nightly-updates [--count 5]       # or: preview --file draft.json
overseer schedule add nightly-updates --weekly tue,thu --at 03:30 --tz America/Chicago \
      --steps apply,restart-services,reboot --window 02:00-05:00 --jitter 20m --max-reboots 1   # common cases
overseer schedule set --file nightly.json [--expect-revision 6]   # full document; `-` for stdin; create or replace
overseer schedule enable nightly-updates | disable nightly-updates
overseer schedule run nightly-updates --yes                       # run the stored revision now
overseer schedule history [nightly-updates] [--limit 20]
overseer schedule rollback nightly-updates --to 5
overseer schedule remove nightly-updates
overseer schedule export nightly-updates > nightly.json           # a template file (section 5.2)
```

`add` fills the same typed document the builder does and prints the preview before saving; `set --file` is the full
form and the route for scripts and agents-with-shell. A save against an old revision is refused with "the schedule changed
since you read it", as `policy set` is. [code]

## 5. Replication between servers

Controllers push; servers never talk to each other. A replicated schedule is an ordinary host schedule with an
`origin` marker; the host neither knows nor cares that it came from a template.

### 5.1 Where a fleet template is stored (decision)

**In the controller's own config folder**, a new `schedules.yaml` beside `hosts.yaml`, `rules.yaml` and `bulk.json`
under `~/.config/overseer/` (mode 0600, added to the settings backup list). [code: the folder, the file modes and
`BACKUP_FILES` in `bulkstate.rs`] YAML for the same reason `rules.yaml` is: a person can read and diff it.

Why not on a server: it would make one host special (a single point of failure and of authority), force every other
host and controller to reach it, and contradict "servers never talk to each other" and "the laptop is not special"
(DESIGN 3). Why the controller: the push is the controller's act, the inventory (host ids, groups, exclusions) is
already there, and DESIGN 7 makes the admin's inventory the source of truth.

Consequences, accepted: with two controllers, templates diverge until S5 (device sync) exists. Two mitigations that
need no new protocol: `schedule export`/import of the same file format, and **adopt from host**: every pushed schedule
carries `origin`, so any controller can rebuild a template from a host that holds it. Losing the controller loses
convenience, not behaviour (the hosts keep firing).

### 5.2 Templates, overrides, effective schedules

```yaml
templates:
  fleet-nightly:
    revision: 3                       # controller-side counter, bumped on every edit
    base:                             # the schedule document minus id-independent daemon fields
      title: Nightly updates
      enabled: true
      when: { tz: host, rule: { kind: weekly, on: [tue, thu], at: ["03:30"] }, jitter_secs: 1200,
              window: { from: "02:00", to: "05:00" }, blackouts: [] }
      steps: [ { kind: apply, on_refused: stop }, { kind: restart_services, on_refused: continue } ]
      limits: { max_start_delay_minutes: 120, max_runtime_minutes: 240, min_gap_minutes: 60, pause_after_failures: 3 }
      missed: { mode: run_once_in_window, grace_minutes: 180 }
      retry: { every_minutes: 10, for_minutes: 90 }
    schedule_id: nightly-updates      # the id used on every host
    assign: { hosts: [builder, spare, fileserver, laptop] }
    exclude: [laptop]                 # also honours the app's existing "Leave out" list
    min_daemon: "0.3.0"               # hosts older than this are listed "unsupported"
    overrides:                        # per-host exceptions: replace-only, from a closed list of fields
      fileserver: { steps: [ { kind: apply, on_refused: stop } ] }                 # never restart services here
      builder:    { when: { tz: America/Chicago, window: { from: "01:00", to: "04:00" } } }
    rollout: { canary: 1, max_parallel: 4, stop_after: 2 }
```

- **Overridable fields** (closed list): `enabled`, `when.tz`, `when.rule.at`, `when.window`, `when.jitter_secs`,
  `when.blackouts` (replace) and `when.blackouts_add` (append), `steps`, `limits.*`, `missed`, `retry`. The rule's `kind`
  and `on`/`days` are template-only: a host that needs a different *pattern* is a different schedule, not an override.
- **Merge** is replace-only: an override value replaces the whole field. No deep array merging, no string templating
  (nothing to inject). `steps` overrides may only *remove* `restart_services`/`reboot` relative to the template (a host
  can opt out of risk, never opt in to more than the template says), enforced by the controller and visible in the diff.
  [proposal]
- **Effective schedule** for a host = merge(base, overrides[host]) then **host facts** applied by the app before the
  dry run: with `tz: host` the zone name is read from the host's facts and written explicitly (so the pushed document
  never says `host`, and the diff shows the real zone); VM and hook references are checked against the host.
- The **effective hash** (section 2.3) is what drift compares.

### 5.3 Time zones and host-specific values

- `tz: host` in a template means "each host's local clock": hosts in different regions fire at their own 03:30 (a
  natural stagger). A fixed IANA zone in the template means "the same wall time in that zone everywhere". The replicate
  dialog shows, per host, the resolved zone and the UTC instant of the next run, so the owner sees which they chose.
- A host whose zone **later changes** is detected: the next `ScheduleList` shows the host zone differs from the zone the
  pushed schedule resolved, and the fleet view marks it `zone changed` (not drift, a prompt to re-push).
- Windows differ per host through overrides, with the same validation as a local edit (every `at` inside the window).

### 5.4 The push, step by step (and what the bulk runner contributes)

A new `BulkKind = 'schedule'` in `app/src/lib/bulkrun.ts` terms, with `DEFAULTS.schedule = { maxParallel: 4,
stopAfter: 2, canary: 1 }` and its own persisted limits (`bulk_set_limits`). [code: `BulkKind`, `DEFAULTS`,
`execute()` with canary, breaker and stop; `bulkEligibility` gets a `schedule` branch; `makeWork` a `schedule` case]
Per host:

1. **Eligibility.** Left-out hosts (`bulk.json` exclusions) and template `exclude` are listed as *excluded*, never
   failed. Hosts without the daemon, or without `schedules/1`, or below `min_daemon` are *unsupported*. Unreachable hosts
   are *skipped*, not failed.
2. **Read.** `ScheduleList` (hashes and revisions), and `ScheduleGet` for the current revision when it differs.
3. **Classify** (this is the drift state, shown in the fleet view too):

   | State | Meaning |
   |---|---|
   | `in_sync` | host hash equals the effective hash |
   | `behind` | host `origin.template_revision` is older and the host content equals what that revision produced |
   | `edited_locally` | host content differs from what the template last pushed (hash differs, or `edited_by` is not the pusher) |
   | `missing` | no such schedule |
   | `foreign` | a schedule with that id exists and has no `origin` for this template: **never overwritten** without an explicit adopt or overwrite choice |
   | `diverged_on_purpose` | the person marked this host "keep local" (kept in `schedules.yaml`); shown, not nagged |
   | `unsupported`, `unreachable`, `excluded` | as above |
   | `zone_changed` | section 5.3 |

4. **Diff and dry run (before any change).** For each host the dialog shows a field-level diff (current to effective)
   and the host's own `ScheduleDryRun` of the **effective candidate**: validation findings, next five runs, conflicts
   with that host's other schedules, and the "right now" guard check. Nothing is written.
5. **Confirm.** Typed confirmation when the push enables a schedule that contains `apply`, `restart_services` or `reboot`
   on more than one host: the person types the number of hosts (the same style as the reboot confirmations).
   [proposal]
6. **Set.** `ScheduleSet{expect_revision = the revision seen in step 2, expect_host = the host's reported name}`. A
   `Stale` reply means someone edited it between diff and push: the host becomes `edited_locally` with a 3-way view
   (base = the revision the template last pushed, fetched by `ScheduleGet{revision}`; theirs = now; ours = effective).
7. **Verify.** `ScheduleGet` and compare the stored hash to the effective hash; a mismatch is a failure. Only then the
   step is `ok`.

**Canary and breaker.** With `canary: 1` the first host is pushed and verified alone; the rest start only if it
succeeds; `stop_after` stops new pushes after N failures, exactly as for updates. [code] A push is cheap and reversible,
so the *push* canary mostly checks that the host accepts and previews the document; the real canary for a schedule is
its **first fire** (5.5).

**Conflicts with a locally edited host**, per host, chosen in the dialog: *keep local* (mark diverged on purpose),
*overwrite* (typed host name; the old revision stays in the host's history), or *adopt into the template* as an
override when the difference lies only in overridable fields (the dialog computes the override and shows it). Anything
else is *keep local* until the person edits the template.

**Rollback.** Every push is recorded in the app's run history (in the app's database, bounded 200) with, per host, the
revision before and after. "Undo this push" calls `ScheduleRollback{to_revision = before, expect_revision = after}`
per host: if the host moved on since, the revision check fails and that host is reported, not overwritten. For a host
that had no schedule before, undo is `ScheduleRemove`. A removed template does not touch hosts: its schedules become
`orphaned` in the fleet view with an explicit "remove from hosts" action (the same push machinery).

### 5.5 Staggering across the fleet

Two different things, both needed:

- **Fire-time staggering (runtime, needs no controller).** Three data-only tools, strongest first:
  1. *Calendar rings*: template overrides give the canary ring Tuesday 03:30 and the next ring Thursday 03:30 (the
     builder's "rings" panel writes these overrides). A bad schedule hurts the canary first with no controller present
     at fire time. **Recommended default for anything with a reboot.**
  2. *Spread assistant*: for N hosts in one ring, assign `at = start + i * gap` inside the window and show the timeline.
  3. *Per-host jitter*: deterministic, salted per host (section 2.1), so identical templates still spread.
- **Rollout gating (controller-driven, optional).** "Enable ring 2 only after ring 1's first run was `ok`": the
  controller pushes later rings with `enabled: false`, watches `ScheduleHistory` on ring 1, then enables ring 2 with
  `ScheduleEnable`. It needs the controller to be online between rings, so it is optional and labelled as such
  ("a wave stranded by a closed laptop" is the known risk, DESIGN 13).
- **Fleet-wide emergency pause**: "Pause all schedules" runs `ScheduleEnable{enabled:false}` on every host through the
  same bulk runner (parallel 8, breaker off), and each host also honours `Hold` and the disable file locally.
- **Honest limit**: a cap such as "no more than 2 hosts reboot in the same hour" cannot be enforced by servers that do
  not talk. The planner computes the next runs of every host's reboot-capable schedules, flags more than a threshold
  inside one 30-minute span (default: more than 25% of hosts or more than 2), and **blocks the push until the person
  confirms or spreads them**.

### 5.6 Version skew

The template pins `min_daemon`; the controller never pushes a document the host's version cannot parse. If a host holds
a schedule with fields the controller does not know (a newer daemon than the app), the controller reads it as raw JSON,
compares hashes only, shows "newer than this app" and offers no overwrite.

## 6. The dashboard schedule builder

All new components follow the project rule: no CSS inside components and none in this document. Styling uses the
existing tokens in `app/src/styles/tokens.css` only (`--ok`, `--updates`, `--restart`, `--down`, `--loading`, `--muted`,
`--surface`, `--surface-2`, `--border`). New tokens, if ever needed, are named in review and added to that one file. All rules live under `app/src/styles` (classes prefixed `sch-` for schedules).

### 6.1 Screens

1. **Host > Schedules** (new tab, after Rules): the list, then the builder.
2. **Builder** (a panel on that tab, also reached from the Rules tab's reboot section and the Services tab's
   automatic-updates notice).
3. **Fleet > Schedules** (new view): hosts against templates, with drift.
4. **Replicate** (dialog from a host's schedule or a template): targets, per-host diff, dry run, rollout, push.

### 6.2 Host > Schedules

```
 Schedules on builder                                          [ New schedule ]
 ----------------------------------------------------------------------------
  Name              When                          Next run (local / UTC)   State
  Nightly updates   Tue, Thu ~03:30 Chicago       Tue 08 Dec 03:30-03:50   On
                    window 02:00-05:00            09:30-09:50 UTC          In sync with
                                                                           "fleet-nightly" r3
  Weekly check      Sun 06:00 (plan only)         Sun 13 Dec 06:00         Paused: 3 failures
                                                                           [ Resume ] [ Why? ]
  ! Ubuntu automatic updates are also on for this host.  [ See Services ]
 ----------------------------------------------------------------------------
  Last runs: 03 Dec  ok, rebooted 3h 02m | 01 Dec  skipped: blackout | ...   [ History ]
```

Each row has Edit, Run now (typed confirmation when it contains a reboot), Enable/Disable, History, Rollback and
Replicate. A banner shows when the schedule store is unreadable, or the clock gate is holding fires.

### 6.3 Builder

Four sections on one page, **a plain-language sentence at the top that is regenerated from the data on every change**
(the same sentence the CLI prints, produced by the shared crate, so it is tested):

> Every Tuesday and Thursday around 03:30 (up to 20 minutes later), America/Chicago, only between 02:00 and 05:00.
> It installs updates, restarts services that run old code, and reboots only if a reboot is advised and nothing is
> busy, at most once a week. If the server was off, it catches up once, inside the window, within 3 hours (the smaller of the grace and the longest start delay, both 180 minutes by default). Skips
> 24 to 26 December.

```
 [1 What runs]  [x] Check for updates (plan)      read-only, always safe
                [x] Install updates               never reboots by itself
                [x] Restart services that run old code      uses the restart verdict
                [ ] Reboot if needed   (needs a window and a weekly limit; blocked while busy,
                                        hot, or when a guest is still running)
                [ ] Run a saved task   [ choose ... ]       only hooks and "start" tasks
 [2 When]       ( ) Every day  (o) Selected weekdays [M][T*][W][T*][F][S][S]  ( ) Monthly  ( ) Once  ( ) Every N hours
                At [03:30] [+ add time]    Time zone [America/Chicago v] (this server's: America/Chicago)
                Random delay up to [20] minutes     Only between [02:00] and [05:00]
                Skip these dates: [24 Dec 2026 - 26 Dec 2026  holiday freeze] [+ add]
 [3 Safety]     If something is busy: retry every [10] min for [90] min, then skip
                If the server was off: ( ) skip  (o) run once if still inside the window, up to [3] h late
                Stop after [3] failed runs in a row.   Never more than [1] reboot per 7 days.
 [4 Check]      Next 5 runs
                  #  Local                      UTC               Note
                  1  Tue 08 Dec 03:30-03:50     09:30-09:50       
                  2  Thu 10 Dec 03:30-03:50     09:30-09:50       
                  ...
                  7  Sun 08 Mar 2027: not run (blackout)         
                Warnings
                  ! 03:30 on Sun 14 Mar 2027 does not exist (clocks change): it will run at 03:00 CDT.
                  ! "Weekly check" is due 20 min before this one; the second will wait (retry) or be skipped.
                  ! This host has an enabled update-clean timer: two schedules will update it.
                Right now: queue not held, host not busy, no thermal alarm, tool ok.
                                                              [ Cancel ] [ Save as new revision ]
```

- **Preview** comes from `ScheduleDryRun` (host authoritative) and, for an unsaved draft on a host that cannot be
  reached, from the shared crate in the app backend, labelled "computed here, not by the server".
- **Conflict warnings** (all from the dry run): spring-gap and fall-back slots, another schedule within 30 minutes of
  a fire, a window that excludes a time, a reboot step without a budget, a missing hook or changed task, an enabled
  `update-clean` or apt timer, a host-zone mismatch, and "never fires".
- **Save** shows the same diff the Rules tab shows for policy ("what will change"), then `ScheduleSet` with the
  revision read; on `Stale` it offers to reload. The saved sentence and diff are what a second editor sees.
- **Presets** at the top of section 2: "Replace Ubuntu automatic updates" (daily plan + apply, 03:30, jitter 20 min,
  window 02:00 to 05:00; saves a schedule only, and says the three Ubuntu units are switched off separately),
  "Weekly patch night with reboot", "Check only".

### 6.4 Fleet > Schedules

```
 Schedules across the fleet                    [ New template ]  [ Pause all schedules ]
 ------------------------------------------------------------------------------------
  Template: fleet-nightly (revision 3)                            [ Edit ] [ Replicate ]
   Host         State                  Host rev  Next run (local)       Last run
   builder      In sync                7         Tue 03:30              ok
   spare        Behind (r2)            5         Tue 03:30              ok
   fileserver   Edited locally  [Diff] 9         Thu 04:10              ok_nothing_to_do
   laptop       Excluded (left out)    -         -                      -
   ...          Unsupported: daemon 0.2.1 is older than 0.3.0
  Orphans (schedules on hosts without a template)    nightly-extra on spare   [ Adopt ] [ Ignore ]
  Timeline (next 7 days, all hosts)   Tue |..B...S....|  Thu |....F........|   ! 3 hosts within 20 min
```

State is a word plus an icon and uses the existing tone tokens (in sync `--ok`, behind `--updates`, edited locally
`--restart`, unsupported or excluded `--loading`, unreachable or failed `--down`); colour is never the only signal.

### 6.5 Replicate dialog

```
 Replicate "Nightly updates" to other servers
 Targets:  [x] builder  [x] spare  [x] fileserver  [ ] laptop (left out of bulk actions)   [select group v]
 Per host (expand a row):
   spare       Behind r2 -> r3          zone America/Chicago (from host)    next: Tue 03:30 CST (09:30 UTC)
               - when.rule.on: [tue]   + when.rule.on: [tue, thu]
               Host check: ok.  Conflicts: none.
   fileserver  Edited locally (rev 9 by alice, 2 days ago)    ( ) keep local  ( ) overwrite  ( ) adopt as override
   [ Host-specific values ]  zone [host's v]  window [ ... ]  steps [ ] no restart on this host
 Rollout:  canary [1] host first, then up to [4] at once, stop after [2] failures
           [ ] Enable later rings only after the first ring's first run succeeds (needs this app running)
 This will enable a schedule that installs updates and may reboot 3 servers.  Type 3 to confirm: [   ]
                                                                      [ Cancel ]  [ Push to 3 servers ]
```

Progress and results use the existing bulk run panel, history and "retry what did not finish" (`unfinishedHosts`).

### 6.6 Accessibility

- Every control has a visible label and a programmatic name; weekday toggles are a labelled group of real buttons with
  `aria-pressed` and keyboard operation, not a canvas.
- Times use native time inputs with a text fallback and **always show the UTC equivalent as text** in the preview; the
  preview is a real `<table>` with a caption and header cells, announced politely (`aria-live=polite`) when it updates,
  and the plain-language sentence is the screen-reader summary.
- Warnings and drift states are text plus icon, never colour alone; errors are summarised at the top with links to the
  fields; dialogs reuse the existing confirm dialog's focus trap and return focus.
- Nothing depends on hover; targets meet the app's existing minimum size; the timeline has a table alternative; motion
  respects `prefers-reduced-motion`.

## 7. Security and red team

Threat actors considered: a mistake by the owner, a buggy template, a stolen controller, a compromised service account,
a prompt-injected agent with MCP tools only, and one with a shell as the same user.

| # | Failure or attack | Mitigation |
|---|---|---|
| 1 | One template makes **every host reboot at once** | Reboot step needs window + `max_reboots_per_7d`; deterministic per-host jitter; calendar rings recommended; spread assistant; planner flags > 25% or > 2 hosts within 30 minutes and blocks the push until confirmed; typed host-count confirmation; canary push; fleet-wide pause; each reboot still passes verdict, busy, thermal and the before-reboot tasks. Honest limit: no host-side fleet cap |
| 2 | **Clock skew or jump** (wrong RTC, NTP step, VM resume) | Persisted high-water mark holds fires after a backward step; forward steps cannot trigger more than one grace-bounded catch-up; unsynchronised-clock hold where detectable; `min_gap_minutes`; every hold is a recorded outcome |
| 3 | **DST double run or skipped run** | Slot keys and the fired ring (fall-back fires once), gap rule (fires after the gap), `min_gap`, interval rules in elapsed time, a conformance table with both transitions (section 8) |
| 4 | **Edit races** (two editors; diff then push) | Per-schedule `expect_revision` on every mutation; the push uses the revision it diffed; one mutex around read-modify-write; atomic file replace |
| 5 | **Who may edit** | Any allowed caller is an admin (DESIGN 5, one human level); exec re-validates; content cannot carry commands; agents cannot create, edit, enable or run schedules; honest limit: a same-user shell agent can use the CLI, so the bounds are the closed step set, required reboot budgets, audit and drift display |
| 6 | **Indirection**: editing a policy task or hook changes what a schedule does | `task` steps store the task hash and refuse to run if it changed or the task is disabled (`refused_changed`, needs attention). Hook file contents remain a person's responsibility (root-owned, checked at run time as today) |
| 7 | **Replay of an old push** | Revisions never repeat, tombstones on remove, `expect_revision` fails on any replay; `expect_host` stops a push reaching the wrong machine; signed envelopes with nonce and expiry arrive with S4/S5 (DESIGN 6) and wrap the same operations |
| 8 | **Wrong target** (DHCP address reused by another host) | `expect_host` equals the host's own name, as `Shutdown` requires |
| 9 | A **stolen or tampered controller** pushes a hostile template | Same blast radius as today's bulk reboot; mitigated by the closed step set, reboot budgets, the diff and typed confirmation, host-side validation, and fleet drift display catching local deviations. Not claimed to defend against a controller that holds admin keys |
| 10 | A **compromised service account** plants a persistent schedule | It can already send any typed operation; the schedule adds persistence only. Its edit and every fire are audited; fleet drift (`edited_by`, hash vs template) exposes it |
| 11 | **Resource exhaustion** (huge documents, pathological specs, history growth) | 16 schedules, 6 steps, 50 blackouts, frame cap (1 MiB, existing), bounded next-fire search, capped run and audit logs, preview count 20 |
| 12 | **Audit gap** (a fire with no record) | Audit line before the first mutating step; run refused if it cannot be written; scheduler audit readable through `ScheduleHistory` |
| 13 | **Fire during maintenance by a person** (a manual update running, queue held) | `begin` refuses; transient refusal retried or skipped and recorded; never queued behind, never forced |
| 14 | **Upgrade while the machine is hot or busy** | `warn` is `block` for scheduled runs; thermal check before apply; deferral per `retry`; no automatic interrupt |
| 15 | A bug in the **scheduler loop** fires wrongly | The loop only calls existing handlers; handlers' guards run; `min_gap`, reboot budget and breaker bound the damage; file-based disable switch and `Hold` stop it without the app; the pure crate is fuzzed |
| 16 | **Time-zone data stale or absent** | Host data preferred, embedded fallback, source reported in dry run; a zone that fails to resolve at fire time is `skipped_clock`-style refusal with `needs_attention`, never a guess |
| 17 | **Template removal or rename strands hosts** | Hosts keep their schedules; shown as orphans; removal from hosts is an explicit push |
| 18 | **Secrets** | A schedule holds none; notes are plain text a person reads, so the builder warns "do not put secrets in notes" |
| 19 | **Tool output as instructions** | Records store fixed phrases and validated names; job logs stay logs; agents see schedule text as untrusted data |
| 20 | A schedule runs the host into the **P40/driver hazard** | The fleet policy rule (`block-unattended-full-if-pci`) stays inside the engine's apply; a block (exit 3) is `refused_guard`, permanent, needs attention |

## 8. Test plan and phased slices

### 8.1 Tests

**Fake clock.** The pure crate and the executor take a `Clock` (`now_utc`, `monotonic`) and a stand-in tz source. Tests
advance it explicitly, including steps backward and forward, and never sleep. The executor tests run on a fixture host
(as the existing tests do with `FixtureHost`) so a fire exercises the real handlers without touching a machine. [code:
the current exec tests use a fixture host]

**Conformance table for next-fire computation.** The table below is the reference; the crate ships it as data
(`tests/golden/schedule_vectors.json`) and the executor, CLI and app backend must all produce it. Rows marked **h** were worked out by hand and were **confirmed** on 2026-12-06 against `zdump -v` and the crate's results from both the system tz data and the bundled copy (tzdata 2026f); the shipped vector file is the reference. Dates: 2026-12-04 is a
Friday; 2026-03-08 and 2026-11-01 are Sundays; 2026-03-29 and 2026-10-25 are Sundays.

| # | Rule and zone | After | Expected next fires (UTC unless stated) |
|---|---|---|---|
| 1 | daily 03:30, UTC | 2026-12-04T12:00Z | 12-05 03:30, 12-06 03:30, 12-07 03:30 |
| 2 | weekly tue,thu 03:30, UTC | 2026-12-04T12:00Z | 12-08 03:30, 12-10 03:30, 12-15 03:30 |
| 3 | weekly sun 03:30, America/Chicago (the day clocks change; 03:30 exists) | 2026-03-07T00:00Z | 03-08 **08:30Z** (03:30 CDT is UTC-5) (**h**); then 03-15 08:30Z |
| 4 | daily 02:30, America/Chicago (spring gap) | 2026-03-07T12:00Z | 03-08 **08:00Z** (02:30 does not exist; first instant after the gap, 03:00 CDT) (**h**); 03-09 07:30Z (**h**) |
| 5 | daily 01:30, America/Chicago (fall overlap) | 2026-10-31T12:00Z | 11-01 **06:30Z** (first 01:30, CDT) and **not** 07:30Z (**h**); 11-02 07:30Z (**h**) |
| 6 | daily 01:30, Europe/London (spring gap) | 2026-03-28T12:00Z | 03-29 **01:00Z** (02:00 BST, first instant after the gap) (**h**) |
| 7 | daily 01:30, Europe/London (fall overlap) | 2026-10-24T12:00Z | 10-25 **00:30Z** (first 01:30, BST); no second fire at 01:30Z (**h**) |
| 8 | daily 02:15 and 02:45, America/Chicago, spring day | 2026-03-07T12:00Z | 03-08 **08:00Z once** (both collapse to one instant) (**h**) |
| 9 | monthly last day 23:30, UTC | 2028-01-31T23:31Z | 2028-02-29 23:30Z (leap year), then 03-31 |
| 10 | monthly days [1,15] 04:00, UTC | 2026-12-04T12:00Z | 12-15, 2027-01-01, 01-15 (each 04:00Z) |
| 11 | monthly nth 1st sunday 05:00, UTC | 2026-12-04T12:00Z | 12-06, 2027-01-03, 02-07 (each 05:00Z) |
| 12 | once 2026-12-24 22:00, UTC | 2026-12-04T12:00Z | 12-24 22:00Z, then no more |
| 13 | interval 6 h from anchor 2026-03-07 22:00, America/Chicago | 2026-03-08T07:00Z | counted in elapsed time: steps of exactly 21600 s across the DST change (no local-time shift) |
| 14 | daily 03:30, UTC, blackout 12-24..12-26 | 2026-12-23T12:00Z | 12-23 03:30 is past; 12-24, 12-25, 12-26 skipped (`skipped_blackout`); next fire 12-27 03:30Z |
| 15 | daily 03:30, UTC, window 03:00-05:00, jitter 7200 s | any | jitter cap is **5399 s** (window end minus `at`, minus one second, because the window is half-open): every fire is in [03:30, 05:00); same salt and slot give the same instant; different salts differ for most slots (property test, not fixed values) |
| 16 | daily 03:30, UTC, window 04:00-06:00 | save | rejected: `at` outside the window |
| 17 | feb 30 style (monthly day 30) | save | rejected: days 29 to 31 not allowed; use `last` |
| 18 | missed: due 03:30Z, window 02:00-05:00Z, grace 180 min, mode `run_once_in_window`; daemon back at 04:10Z | | one `catch_up` at 04:10Z |
| 19 | same, daemon back at 09:00Z | | `skipped_missed` (outside the window and beyond grace) |
| 20 | down 5 days (5 due slots) | | exactly one catch-up (the latest) or none; never five |
| 21 | clock steps back 1 h after a fire at 03:30Z | | no second fire for the same slot; `skipped_clock` until time passes the high-water mark |
| 22 | clock jumps forward 30 days | | no catch-up older than `grace_minutes`; only slots inside grace can run |
| 23 | `once` in the past at save | | rejected |
| 24 | rule that never matches | | valid, flagged "never fires" after the bounded search |

**Property and fuzz tests.** The next-fire function never panics and always returns strictly increasing instants,
for arbitrary valid documents and arbitrary zones; the document parser is fuzzed like the operation parser (DESIGN 12,
P2).

**Executor and crash/restart cases** (fake clock, fixture host):

- fire runs `plan`, `apply`; a failed apply; apply that finishes with problems (exit 4); fleet-policy block (exit 3).
- every guard refusal: held queue, a busy rule set to `warn` (must block when scheduled), a running job, package lock
  held (exit 75, retried), thermal critical, a hook missing, a changed `task_hash`, a disabled task.
- reboot: verdict changed between apply and reboot (stale), blockers present, no reboot advised (`ok_nothing_to_do`),
  `max_reboots_per_7d` reached, tool too old; after-reboot tasks still run (existing path) and the run ends `ok_rebooted`
  only when the boot id changed.
- crash between steps; crash mid-apply (interrupted, not resumed); crash after the reboot command but before the host
  went down (same boot id: `failed`, not `ok`); crash during `schedules.json` write (old or new document, never partial);
  state file torn (no replays); state file absent (no catch-up).
- audit unwritable: no fire. Drain on SIGTERM: no new fires, running job completes. Disable file: no fires.
- two schedules due together; a slot due during a person's job; an `Interrupt` during a scheduled apply (run is
  `interrupted`, later steps never start).
- operations: `expect_revision` conflicts; revision never repeats across remove/create/rollback; `expect_host` mismatch;
  `is_mutating` classification test updated for every new variant; the 16-schedule and size limits; old-daemon error
  handling in the controller.

**Replication tests (app, no host needed).** Merge and override rules (replace-only, steps may only remove risk);
drift classification table (each state); diff rendering; push worker against scripted fakes for every reply (`Stale`,
unsupported, unreachable, host mismatch); canary and breaker through the existing runner tests; undo with a moved host;
the planner's overlap warning; template file round trip (export, import, backup). Real hosts: read-only
`ScheduleList` against a daemon build with a fake engine first.

**Builder tests.** The plain-language sentence for every rule kind; time-zone display; keyboard-only completion of a
schedule; the preview table markup (caption, headers); no inline CSS (the existing check that components carry none).

### 8.2 Phased slices (each usable alone, each with an exit; real hosts only with explicit authorisation)

| Slice | Delivers | Exit criteria |
|---|---|---|
| **SCH-1 Preview** (built 2026-12-06, against fakes) | pure `overseer-schedule` crate (rules, tz, DST, jitter, window, blackouts, sentence, bounded search); `ScheduleDryRun` for **candidates** only (read-only, no store); `overseer schedule preview --file`; app builder shows the preview | table rows 1 to 17 and 23 to 24 pass; property tests and a fuzz target run clean; preview in the app equals the CLI for the same file; no executor state changed |
| **SCH-2 Plan/apply schedules on one host** | executor store, tick loop, run state machine, audit file, `plan` and `apply` steps only; `ScheduleList/Get/Set/Enable/RunNow/Rollback/Remove/History`; CLI; Host > Schedules tab with the builder; missed-run and clock rules | rows 18 to 22 and every executor case for plan/apply pass on the fixture host; **first real use is a `plan`-only schedule on the canary host** (zero mutation risk) firing every few minutes for a day; then one nightly `apply` on that host with the owner's authorisation; an interrupt and a daemon restart rehearsed on a disposable guest |
| **SCH-3 Restart and reboot steps, task steps** | `restart_services`, `reboot` (budget, window, verdict-after-apply, boot-id finalisation), `task`; runs on the Rust engine (E3 and E4 are done) | reboot crash cases pass; a scheduled reboot on a disposable guest with its before/after tasks verified; never run on the VM host until the owner says so |
| **SCH-4 Templates and fleet push** | `schedules.yaml`, merge/overrides, drift view, diff, dry run, push as `BulkKind 'schedule'`, undo, adopt-from-host, `features` in `Status` | replication tests pass; push to two disposable hosts including a locally edited one and an old-daemon one; undo restores both; settings backup includes the file |
| **SCH-5 Fleet planner** | spread assistant, overlap warning, calendar rings in the builder, optional controller-gated rollout, pause-all | planner tests; a staged two-ring rollout on disposable hosts; pause-all stops fires on all hosts |
| **SCH-6 Agent reads** | MCP read tools (`schedule_list/show/preview/history`) | agent cannot reach any mutating schedule operation (the E1 style injected-instruction test) |

Each slice updates `README.md`, `docs/REQUIREMENTS.md` (K5, K6 statuses), `docs/DESIGN.md` (replace the `ScheduleSet`
sketch in section 4 with the real operation list) and `MEMORY.md` in the same cycle, per `AGENTS.md`.

## 9. Open questions for the owner (with a recommendation each)

1. **Where does the clock live?** Recommend the root executor (section 3), with the calendar maths in a pure shared
   crate and a disable file for emergencies. The alternative that costs less root code but more everything else is
   systemd timers; it cannot express blackouts, windows or busy rules without a second brain.
2. **May a schedule reboot a host in v1?** Recommend plan and apply first (SCH-2), reboot only in SCH-3 after a disposable-guest
   rehearsal, and never enabled by a preset. Reboot steps always require a window and a weekly limit.
3. **Time zone default?** Recommend an explicit IANA zone written at creation (filled from the host); `host` only for
   templates that should follow each machine's local clock.
4. **Missed-run default?** Recommend `run_once_in_window` with a 3 h grace (`max_start_delay_minutes` default is 180 as well, owner 2026-12-06); `skip` for anything with a reboot step.
5. **Should an agent ever propose a schedule?** Recommend not in v1. Later: a proposal that lands in the approvals book as a
   diff bound to the current revision, applied only by a person.
6. **Scheduled shutdown or VM shutdown (for example nightly power saving)?** Recommend no. It is a different risk class
   (guests, power) and was not asked for; reconsider with its own design.
7. **Template storage in the controller's config folder, adoptable from hosts?** Recommend yes (section 5.1); accept that
   two controllers diverge until device sync (S5).
8. **A new dependency in the root executor for time zones** (**answered 2026-12-06: approved.** `jiff` 1.x, version 1.1.0 as built, with the host's tz data first and a bundled copy as the fallback; it is linked into the root executor as well as the CLI and the app. Freshness: `cargo update -p jiff` and `docs/BUILD.md`.) (and its freshness check at build time). Recommend the host's
   tz data first with an embedded fallback, adding one well-maintained time-zone crate behind the pure crate only after
   you approve it. Without it the only zones available would be `UTC` and fixed offsets, which is wrong for DST.
9. **Does installing the "replace Ubuntu automatic updates" preset also switch the three Ubuntu units off?** Recommend no:
   two explicit steps, the second reversible, with the notice in the builder. Two updaters are safe because of the lock.
10. **Fleet-wide concurrency cap** ("at most two hosts reboot per hour")? Recommend planner warning plus a blocking
    confirmation, because servers cannot coordinate; say so in the app rather than imply enforcement.
11. **Outcome notifications.** Recommend the app's desktop notification (H6) now and phone push when E3 push exists; no
    email or webhook from servers.
12. **Should the agent `auto` mode's optional maintenance window reuse a schedule's window?** Recommend a later,
    separate decision; nothing here changes `auto`.
13. **Default numbers** (16 schedules, 10 revisions, 500 run records, retry 10 min for 90 min, grace 3 h, breaker at 3,
    25% fleet overlap threshold): recommend accepting as written; they are one constants file.
14. **Scheduled `plan` as the first real-host trial** (zero mutation, proves the clock, store and audit): recommend yes,
    as the exit criterion of SCH-2, on the canary host, with your go-ahead.

## 10. Evidence behind the **[code]** claims (what was read)

- `crates/overseer-proto/src/lib.rs`: the closed `Operation` enum with `deny_unknown_fields`; `is_mutating` as a negative
  list; `summary()` restricted to validated names; `check_limits`; `StatusInfo` without a feature list (SCH-1 added `features`); `PROTOCOL_VERSION = 1`;
  the unit-override allow-list (timer keys such as `OnCalendar`, `RandomizedDelaySec`, `Persistent`; no `ExecStart`).
- `crates/overseer-proto/src/policy.rs`, `crates/overseer-exec/src/ops/tasks.rs`: policy document, task kinds and
  validation; `policy.json` with a revision and `expect_revision` compare-and-set; `write_private` atomic writes; task
  author stamping; `Marker`, `resume_after_reboot`, boot-id comparison; `begin_internal`.
- `crates/overseer-exec/src/ops.rs`, `store.rs`: `begin` (refuses when held, draining or busy), `execute`, the handlers
  `apply`, `restart_services`, `reboot`, `shutdown` (host-name guard), `guard_busy`, `guard_edit`, `set_override` (needs a
  unit file); `JobStore::recover`.
- `crates/overseerd/src/lib.rs`: audit before forward, refusal when the audit log cannot be written, authenticated
  caller name; `crates/overseer-proto/src/approvals.rs` and `crates/overseer/src/mcp.rs`: `class_of` (policy edits are not
  agent-requestable), gateway-only enforcement and its stated limit.
- `crates/overseer-engine/src/verdict.rs` (`thermal_blocker`), `docs/ENGINE_PORT.md` (shared lock, exit codes, E3).
- `deploy/overseer-exec.service.in`, `overseerd.service.in`: no listener, light sandbox for the executor, drain on stop,
  hard sandbox for the daemon.
- `app/src/lib/bulkrun.ts`, `bulkwork.ts`, `derive.ts` (`BulkKind`, `DEFAULTS`, canary, breaker, `unfinishedHosts`,
  `autoUpdateState`), `app/src-tauri/src/bulkstate.rs` (config folder, exclusions, backup list), `app/src/styles/tokens.css` (tokens).
- The former Python reference's `examples/systemd/update-clean.timer` and `docs/SCHEDULING.md` (removed 2026-12-06; in git history): the old timer shape.
- Before SCH-1 the workspace had no calendar or time-zone crate. It now has `crates/overseer-schedule` and `jiff` 1.1.0 (only `zone_jiff.rs` names it; a test greps the rest).
