# ./docs/SETTINGS_COPY.md
# Copy a device's update settings and locks to other devices (design)

Status: **built against fakes, 2026-12-06 (phases C0 to C6; C7 and C8 are not built).** Requirement K8. Decisions taken for the open questions (section 7): add-only by default with an explicit "Make identical", flagged locks unticked, `GetPackageStates` added, one-shot copy, one acknowledgment per run for the old tool's words, agents never write. Not tried in the real window or on any real host. Differences from this text: the "safe would keep back N packages" count (section 5, row 4) is a plain warning instead of two plan reads; the canary note now names the failed canary; an undo that finds the settings moved on is a *skipped* step (not a failure) so it does not trip the breaker; the undo run has its own typed phrase (`undo settings copy on N servers`). Original proposal text follows. Written without changing code. It extends
requirement **K7** (per-device update settings and application locks, built against fakes) with the part K7 left open:
"copying settings between devices". It is the sibling of `docs/SCHEDULES.md` section 5 (replication between servers)
and reuses its words and machinery: source, targets, diff, canary, breaker, per-host result, retry the unfinished,
undo through a revision check.

Legend: **[code]** was read in this repository on 2026-12-06 (section 8 lists where); **[proposal]** is this design's
choice; **[inference]** is reasoning about behaviour that was not run. Host names in examples are neutral (`builder`,
`spare`, `fileserver`, `laptop`).

## 0. The decisions in one screen

1. **One-shot copy now, stored templates later.** The input is "this device's saved settings", read at the moment you
   copy. Nothing is stored or kept in sync. K7 says copying "rides on the schedule templates"; those do not exist
   (K5 and K6 are unbuilt), so waiting would block a small useful thing. The merge logic takes a settings document,
   not a host, so a template can be the source later without redesign (open question 4).
2. **Four fields can be copied; nothing else ever is.** Upgrade mode, cache mode, skipped stages, and locks **by package
   name only**. Each target stamps its own version and date. Hand-written policy rules, `version`, `since`, the revision,
   the file path and the source's name are never sent.
3. **Scalars are overwritten; sets are added to by default.** Upgrade and cache mode become the source's. Skipped
   stages and locks are **added** to the target's, never removed, unless the person ticks "Make identical", which names
   every lock and stage it would release. Removing a lock or a skip is the one change whose harm is delayed and silent
   (a package pinned for a reason is upgraded at 03:00 by something else).
4. **A per-target preview is the unit of consent.** For each target the exact resulting settings, in the same sentences
   the card already uses (`settingsChanges`), plus warnings. Nothing is written until the person confirms that preview.
5. **It is a new bulk kind, `settings`, on the existing runner** (parallel 4, stop after 2 failures, canary 1). No
   second scheduler. Each host is one `GetUpdateSettings` and at most one `SetUpdateSettings` carrying the revision the
   preview saw; a stale revision is reported, never retried silently.
6. **Locks that cannot be honest are held back for a tick.** A lock whose package is not installed on the target is
   skipped (never sent). A lock whose package has a pending **security** update on the target, or whose installed
   version differs from the source's, is unticked by default with the reason shown.
7. **Undo is recorded before the first write** (write-ahead, in the run history) and applies per host only if the
   host still holds what the copy wrote. A host that moved on is reported, not overwritten.
8. **Agents never write.** MCP keeps its existing read of one host's settings and gains nothing; the CLI keeps `show`
   and `set` for one host. The honest description of "copy" on the CLI is "read one host's `show --json`, replay it
   with `set` on another", one host per socket.
9. **One new read operation is recommended** (`GetPackageStates`, up to 256 names, read-only) so the preview can say
   "not installed here" and "installed version differs" before anything changes. Without it the copy still works but
   those two checks happen only after the fact.

Riskiest part: **a lock list that freezes security updates fleet-wide**, from a mistake or a compromised source.
Everything in sections 1, 5 and 6 exists to make that visible per host before it happens.

### Requirements map (what this design covers)

| Ask | Where | Covered by |
|---|---|---|
| K7 "per-device settings ... set per device in a clear GUI" | `docs/REQUIREMENTS.md` K7 | already built; this adds the "copy" the row lists as not done |
| K6 "replicate ... as data pushed through typed operations, never by editing files over SSH" | K6 | same principle: only `SetUpdateSettings` is used; no file is touched by the app |
| K4 "every native capability reachable and adjustable from the dashboard" | K4 | the copy dialog (section 2) |
| "Nothing unaudited, one human level, agents separate" | `AGENTS.md` rule 5 | sections 2 and 5 |

Proposed requirements edit (to be made with the build, not now): add row **K8** "Copy one device's update settings and
locks to others, previewed per device, undoable", and change K7's last sentence from "rides on the schedule templates"
to "one-shot copy is K8; stored templates ride on K6".

## 1. What is copied and what never is

### 1.1 Items

| Item | Copied? | How | Reason |
|---|---|---|---|
| Upgrade mode (`full`/`safe`) | yes | overwrite | It is a single choice; merging has no meaning. |
| Cache mode (`all`/`obsolete`) | yes | overwrite | Same. |
| Skipped stages (`skip`) | yes | add (default) or make identical | A set; see 1.2. |
| Locks | yes, **name only** | add (default) or make identical | A set; see 1.2 and 1.3. |
| Lock `version` and `since` | **never** | the target stamps both | They describe the source machine. The executor fills a new lock's version from `dpkg-query` and its date from the target's clock, and keeps an existing lock's record when none is sent. [code: `plan_change`] A lying or stale source cannot stamp a target. |
| Hand-written rules in the policy file (`hold` globs, `skip-stage`, `require-service`, `@host` rules, notes, forbid, protect...) | **never** | not read into the copy | They are the owner's text on that machine and the settings API never edits them. [code: `FileRules` is "shown, never edited here"; the managed block is the only thing rewritten] |
| The policy file path, revision, `locks_applied`, `writable`, notes | never | not settings | Per-machine facts. |
| Busy rules, before/after reboot tasks, unit overrides | never | different operations | Out of scope; `SetPolicy` and `SetOverride` stay separate acts. |
| The source's name | never | not sent, not written | Section 5, privacy. |

**What the copy cannot make equal.** If the source behaves a certain way because of its hand-written rules (a
`hold nvidia-*` glob, a `skip-stage firmware`), the target will not. The dialog says so on the source line, from
the source's `file` rules: "builder also has rules written by hand that are not copied: ..." (the card already prints
these as `byHand` lines). Likewise, if the **target's** hand-written rules force a floor (for example `upgrade-mode safe`),
copying `full` changes nothing in effect; the preview says "forced by this server's own rules" using the existing
`deviceFloors` helper. [code: `deviceFloors`, `FileRules`]

### 1.2 Replace or merge, per field

| Field | Default | Optional | What each does |
|---|---|---|---|
| Upgrade mode | overwrite | tick the field off to leave it alone | Target's mode becomes the source's. |
| Cache mode | overwrite | same | Same. |
| Skipped stages | **add**: target skips (its own stages) + (source's stages) | **Make identical**: target skips exactly the source's | Make identical un-skips stages the target had skipped; the preview lists each as "X will run again". |
| Locks | **add**: target locks + source locks (that qualify, 1.3) | **Make identical**: target locks exactly the source's qualifying locks | Make identical releases target-only locks (`apt-mark unhold`); the preview lists each by name. A release never undoes a hold the owner wrote by hand. [code: `plan_change` filters `own_policy.is_held`] |

Each field has a checkbox ("Copy: [x] upgrade mode [x] cache mode [x] skipped stages [x] locks"); an unticked field
is left exactly as the target has it. The strategy (add or make identical) is chosen once per run for sets, not per
host; a host that needs different handling is left out of that run and copied separately.

**Why add-only is the default [proposal].** Adding a lock or a skip can only make the target do *less*. Removing one makes
it do *more*, later, without anyone looking. The person who copies from a "good" device usually wants the target to gain
that device's protections, not to lose its own. Make identical exists because "make these three servers the same" is a
real wish, and is gated by naming what it releases (section 3, confirmation). Open question 1.

### 1.3 Locks, case by case

| Case on a target | Preview shows | Sent? |
|---|---|---|
| Package installed, same version as the source's recorded lock (or the source records none) | "Lock `libfoo` at 1.2-3" | yes, ticked |
| Package installed, **different** version than the source's record | "Source holds 1.2-3; this server has 1.4-1, so the lock pins 1.4-1" | yes only if the person ticks it (default unticked) |
| Package installed and has a **pending security update** on the target | "Locking leaves the security update to 1.4-2 uninstalled" (red) | yes only if ticked (default unticked) |
| Package **not installed** | "Not installed here; skipped" | never |
| Package unknown to apt on the target | same line, "not known to apt here" | never |
| Package already locked on the target by this tool | "Already locked" | no change |
| Package already held by a hand-written rule on the target | "Already held by this server's own rules; a lock is added to the managed list as well" | yes (apt-mark hold is repeatable, the entry is a record; no harm) |
| Name cannot be a package name | refused when the source is read (it cannot even parse) | never |

"Not installed" is skipped rather than held because a hold on something that is not there pins whatever is installed
later and its behaviour for a package that is only available is not something this design has verified [inference: I did not
find a check or a test in the executor; `plan_change` simply calls `apt-mark hold`]. The target can have an entirely
different package set (different release, a headless box): the preview lists the skipped locks per target, and a target
where **every** lock is skipped is shown "nothing to lock here". Names are never matched fuzzily (`nvidia-driver-590` is
not `nvidia-driver-580`).

### 1.4 The per-target preview (exact result)

For each target the app computes `result = apply(strategy, source, target_before)` with a pure function (section 6,
phase C1) and shows:

- the sentences from `settingsChanges(target_before, result)` (reused, [code: it already phrases each lock, unlock, mode
  and stage change]), and for every lock "held at the version installed now, at once";
- the **final** settings list (what the card will show afterwards), so nothing depends on understanding a diff;
- warnings (sections 1.3 and 5), each tied to a lock or a field;
- for a target going from `full` to `safe`: how much `safe` would keep back (section 5, item 5).

The host is the authority: after each write the reply's settings are compared with `result` (names, modes, stages,
ignoring stamps). A difference is a failure ("the host wrote something different"), which catches any divergence between
the app's preview and the executor. [proposal]

## 2. Surfaces

| Surface | What it gets | Why |
|---|---|---|
| **Update settings card** (one device) | A **Copy to...** button in the footer, beside Save. Source = this device **as saved** (the unsaved edits are not copied; the button is disabled while there are unsaved changes, with the reason). | The natural place: you just set one device up. |
| **Fleet page** | **Copy update settings...** among the bulk actions: choose the source (a dropdown of reachable devices that support settings), tick the targets (the existing selection and "Leave out" list apply). | Fixing a fleet; the existing chips ("With updates", groups) select targets. |
| **Run history** | Each copy run lists per-host results; **Undo this copy** and **Retry the N that did not finish** (existing `onretry`). | Section 4. |
| **CLI** | No new command in v1. `overseer settings show --json` on host A and `overseer settings set --upgrade-mode ... --skip ... --lock ...` on host B reproduce a copy one host at a time, each with its own `--socket`/SSH bridge. An optional later `settings set --from-file <show --json output>` is phase C7. | The CLI talks to **one** daemon socket and knows no fleet [code: `--socket`; `overseer bridge` over SSH]. A fan-out command would need the app's host list and would be a second implementation of the preview and of undo. Saying "the CLI copies" for a fleet would be false. |
| **MCP (agents)** | Nothing new. `get_update_settings{host}` already lets an agent read every host and tell the person what differs. There is no tool and no approval class for settings. | Agents never write settings. [code: `class_of` returns `None` for `SetUpdateSettings`, and a test asserts that even a hand-built request is refused in `auto` mode] A "propose a copy" tool is not in v1 (question 6). |

**Surfaces that must not exist:** a scheduled or automatic copy; an MCP or approval-book path; a "sync always" switch.
All three would turn a one-time human choice into standing authority over upgrade behaviour.

## 3. The steps

The copy is `BulkKind = 'settings'`. [proposal; the runner's `execute()`, canary, breaker, stop, history and retry are
reused unchanged; see 3.5.]

### 3.1 Reading and classifying (before the dialog offers Confirm)

1. **Source read.** A fresh `get_update_settings` on the source (not the cached `view.settings`). If the source's file
   does not parse or its block is damaged, the host answers an error and the copy cannot start ("fix the source
   first"). The source's settings are kept as a document in memory for this dialog.
2. **Target reads.** For every ticked target, in parallel (at most 8 at a time), a fresh `get_update_settings` with a 20 s
   limit; its **revision** is kept. If the dialog is going to flag locks, one `GetPackageStates` (recommended read, 9
   in section 0) for the source's lock names, per target. Rows appear as answers arrive.
3. **Classify** each target:

   | State | How it is known | Default |
   |---|---|---|
   | `ready` | reads fine, writable, result differs from now | included |
   | `in_sync` ("Already identical") | result equals current, ignoring `version`/`since` | skipped, **no write** (no needless rewrite or backup) |
   | `read_only` | reply `writable == false`; the card's `note` says why (not owned by the trusted account, writable by others, a link) | excluded; cannot be forced from here |
   | `file_problem` | read fails with the daemon's "could not compute the update settings" text (policy file does not parse, damaged marker block) | excluded, message shown |
   | `unsupported` ("old daemon without settings") | the daemon answers `invalid` to the read | excluded; offers the existing "update the daemon" action |
   | `unreachable` | no daemon answer, bridge or SSH failure, or timeout | skipped (not failed), retried later |
   | `busy` | status says a job is running, or the write answers Busy | skipped with "Not started: a job is running on this server"; **not counted** as a failure; retried later |
   | `excluded` | on the "Leave out of bulk actions" list | excluded, as for every bulk kind |
   | `source` | it is the source | not a target |

   [code: a daemon without the operation answers `invalid`, and the app already turns that into `settingsSupported=false`;
   `writable`/`note` exist on `SettingsInfo`; an engine error is returned as `unavailable` with a sentence; `Busy` is
   returned when a job runs.] The device the app runs on may be a target: the generic bulk rule that refuses it
   (`bulkEligibility` returns "This is the device the app runs on" for every kind) exists, I infer, because a restart or
   an install would cut the app off; a settings write has no such hazard, so the `settings` branch is placed before that check.
4. **Preview and options** are shown (section 1.4). Hosts with warnings are expanded.

### 3.2 Confirmation

- The dialog states the totals: "Write on 4 servers, 1 already identical, 2 cannot be changed, 1 unreachable."
- **Typed confirmation** (the existing `ConfirmDialog.typeToConfirm`, [code]): required when the run will write on **more
  than 3 servers**, or when **any** target will release a lock or a skipped stage, loosen `safe` to `full`, or carry a
  ticked red warning. The phrase is `copy settings to 5 servers` (the count of servers that will be written). [proposal; 3 is a
  judgement, not a measured number]
- Installing updates has no typed confirmation today; copying settings is stricter only because its effect is delayed and
  a person will not see it happen.
- The preview is **valid for 10 minutes**; after that the dialog re-reads everything before it enables Confirm.

### 3.3 Running

Defaults `DEFAULTS.settings = { maxParallel: 4, stopAfter: 2, canary: 1 }`, saved per kind like the others
(`bulk_set_limits`). A copy is cheap and reversible, so the canary mainly proves the shape on the first host: the
daemon accepts it, `apt-mark` works there, and the reply equals the preview. Ordering [proposal]: targets that **gain**
a lock go first, those with a pending update for a locked package before the rest (the lock matters to them now); targets that
only **release** go last; ties by name. A failed target is shown "not protected: can still upgrade X".

Per host, in the worker:

1. `get_update_settings` again; if the revision is not the one the preview saw, stop with "Changed since you looked at it
   (someone edited the policy file); preview again." `Stale` from the host means the same. No automatic re-diff and write:
   what was confirmed is what is written.
2. `set_update_settings { expect_revision, settings: result }` with `version`/`since` omitted for new locks and the target's own
   record kept for locks that stay. The daemon refuses if a job runs, the file is untrusted or does not parse, or the
   revision is stale; it applies new holds first and undoes them if a later step fails. [code]
3. Verify: the reply's settings equal `result` (ignoring stamps) and every new lock appears in `locks_applied`. A mismatch
   fails the step with the difference.
4. Record the target's new revision in the step (needed for undo).

### 3.4 Failure, retry and ambiguity

- A step that fails shows the host's own sentence. `stopAfter: 2` stops starting new servers after two failures;
  `busy` and `unreachable` are skips, so a busy fleet does not trip the breaker. A canary failure ends the run. [code:
  `execute()`; a thrown error is a failure, a resolved `'skipped'` is not]
- **Retry the N that did not finish** (existing `unfinishedHosts`) selects failed, unknown and "Not started" targets and
  opens the dialog again with a **fresh read and fresh preview**, so a host that moved on shows its new state.
- **Ambiguity.** The app's call limit is 300 s [code: `CALL_LIMIT`]; a reply can be lost after the host applied the
  change. Unlike the Actiontec reboot (never resent), resending here is safe because the write is a compare-and-set of a
  complete document: the worker first **re-reads** the host. Equal to `result`: the step is `ok` ("applied; the reply was
  lost"). Equal to the saved `before`: `failed`, nothing applied. Anything else, or the re-read also fails: step text
  "Unknown result: ..." (counted as a failure); a retry reads first. No blind resend.
- The app closing mid-run turns running steps into `unknown` with the existing "check the server" text. [code:
  `history_load`] Because `before` was saved at the start (4.1), the host can be inspected and undone.

### 3.5 How it composes with the bulk runner

| Piece | Change | Notes |
|---|---|---|
| `BulkKind` in `derive.ts` | add `'settings'`; a `settings` branch in `bulkEligibility` (needs the daemon ready; not excluded; no job running) and in `GROUP_LABEL` | The `Record<BulkKind, ...>` types in `derive.ts`, `bulk.svelte.ts` and `FleetDashboard.svelte` make the compiler list every place. [code] |
| `DEFAULTS` and `clampSettings` in `bulkrun.ts` | add `settings` | |
| `makeWork` in `bulkwork.ts` | add `case 'settings'` using `Env.call` (exists) | Per-host data travels in `Item.meta` (new optional field: `settings: { expectRevision, before, result }`). |
| `Step` | optional `undo` record (4.1) | The history file stores a run as opaque JSON; the backend only needs an id, a kind, a start time and under 96 KiB. [code: `valid_run`] |
| `bulkstate.rs::set_limits` | accept kind `settings` | It currently rejects any other kind. [code] |
| Notification text | title is generic ("Copy update settings"); counts only | The source host's name is not shown in an OS notification. Section 5. |

## 4. Undo

### 4.1 What is recorded, and when

Before the first write the run is saved with, per target: `before` (the target's full managed settings as read),
`result` (what will be written), `revision_before`, and after each write `revision_after`. The run is saved at start by
`execute()` already [code: `save()` runs before `runAll`], so a crash between the host write and the history save cannot lose the
`before`. [proposal: write-ahead]

**Size.** A run record is rejected by the backend above 96 KiB and a failed history save is swallowed by the runner [code]. That would
silently remove undo. A settings document is at most 256 locks, about 15 KB worst case; typical is under 1 KB. Rule: the
dialog computes the record size first; above 80 KiB it refuses with "Too much to record for undo; copy to fewer servers at once".
Only names, modes and stages are stored (no hand-written rules, no host files).

### 4.2 The undo run

**Undo this copy** (on the run, while it is in history) opens the same dialog with the previous values as the "result",
as a new `settings` run, and shows per host:

| Host state now | Undo |
|---|---|
| Revision equals `revision_after` | Undo, with that revision. |
| Revision differs, but the managed settings still equal `result` (someone edited another part of the file) | Listed "File changed elsewhere; settings still as copied". **Not selected by default**; a tick allows it, using a fresh revision. |
| Managed settings differ from `result` (someone changed them since) | **Reported as "moved on", never overwritten.** No override in v1. |
| Host was never written (skipped, failed, in sync) | Nothing to undo; not listed. |
| Unreachable, busy, old daemon | As for any run: skipped, retry later. |

The revision covers the whole policy file text, so an edit anywhere in it changes it [code: `text_revision` of the whole file;
`SetUpdateSettings` compares it]. That is why the second row exists: strict, but not stuck on an unrelated edit.

**What undo does to locks.** Locks the copy added are released (`apt-mark unhold`). Locks the copy removed (only in Make
identical) are held again **at the version installed now**, with today's date, not the recorded version: the package may have
been upgraded since the release, and recording the old version would be false. The undo preview says so. [code: new locks are
stamped from the machine; an existing lock keeps its record] An undo run is itself undoable, which gives redo.

## 5. Safety and red team

| # | Failure or attack | What happens, and the mitigation |
|---|---|---|
| 1 | **Partial failure** (3 of 5 hosts done) | The run shows per-host results; failed hosts say "not protected: can still upgrade X". Retry rereads; undo works on the hosts that changed. No cross-host transaction is claimed. |
| 2 | **`apt-mark hold` on a host that is mid-upgrade** | The daemon refuses while one of its own jobs runs [code]. Two gaps: (a) an apt run **not** started by Overseer (a person, the distribution's own timer) is invisible to that check; `apt-mark` may then fail or wait, the daemon reports `Refused`, and it undoes any holds already made [code; the lock behaviour of `apt-mark` is **inference**]. (b) **`begin()` does not check `settings_busy`** [code: only `settings.rs` mentions it], so a job can start while a settings change is between its `apt-mark` calls (up to 90 s each). Fix before this feature is used on many hosts: `begin` refuses with Busy while a settings change runs (one line, with a test). Section 8. |
| 3 | **Locking a package a target needs for a security fix** | Preview compares the lock names against the target's pending updates (`status.updates`, `isSecurityRepo`); a match is red, unticked, and counts toward typed confirmation. A lock is the person's explicit wish once ticked. This does not detect a future advisory; locks show "since" and the card lists them. |
| 4 | **Copying `safe` onto a host that needs a removal-requiring upgrade** | `safe` never removes a package, so a transition that needs removals keeps those packages back. For targets going `full` to `safe`, the preview reads `Plan` twice (default options, and `safe_upgrade`) and lists the packages only the full plan upgrades: "safe would keep back 4 packages a full upgrade installs". [inference: depends on the plan rows differing by those packages; the row `kind` values for removals were not verified] Shown as a warning, not a block: a person may want exactly that. |
| 5 | **Ordering of lock holds across hosts** | There is no atomicity across hosts; order is by exposure (3.3). A host that fails stays unprotected and says so. A copy must not be assumed to have completed before a scheduled run (K5, unbuilt): the schedule design must treat a running settings write as busy. |
| 6 | **Stale revisions** | Every write carries the revision read for the preview; stale is reported, not retried (3.3). Undo uses the table in 4.2. |
| 7 | **Injected package name** (source, file, typed text, a request from outside) | Three layers: the app's `lockProblem`; the protocol type `PackageName`, which rejects anything that is not a Debian package name when the request is parsed (no `*`, space, `;`, leading `-`), then `deny_unknown_fields`; and the executor passes names as argv to `apt-mark`/`dpkg-query`, never through a shell. [code] A name that is valid but unintended is exactly the case the per-target list of names is for. A valid name containing `.` or `+` being treated as a pattern by `apt-mark` is **inference, unverified**; a test on the fake apt should pin the argv. |
| 8 | **Compromised or edited source host** | The copy can only carry **valid but wrong** settings: lock `openssl`, skip every stage, `safe`. It cannot carry rules, versions, dates, commands or another host's data. The preview lists every lock per target, flags pending-security locks, flags a lock count above 25, and typed confirmation applies. The source's `version`/`since` are never trusted or sent. A source that lies about nothing can still be a mistake; the diff is the defence. |
| 9 | **Old Python tool rejecting the new words** | The grammar words `upgrade-mode` and `cache-clean` are rejected by the former reference tool, and the docs say a host still running it must not receive them. [code: `docs/ENGINE_PORT.md`] A copy writes those words only when a mode is not the default. The executor no longer looks for the old tool, so the app **cannot detect** it. Mitigation: when a copy would add `upgrade-mode` or `cache-clean` to a block that has none, the dialog shows a one-time notice per run, "this writes words the old Python tool rejects; fine if it no longer runs there", with an acknowledgment. `hold` and `skip-stage` are older grammar and need no notice. Question 5. |
| 10 | **Privacy: host names in the audit** | The target's audit line is `set update settings (from revision R): upgrade ..., locked [...]`: names of packages only, no source. [code: `summary()`] The controller's run history names source and targets; it is a 0600 file under `~/.config/overseer/` and part of the app's own settings backup [code: `BACKUP_FILES`]. **No provenance is written to hosts** (no "copied from builder" comment): the policy file is world-readable by default (mode kept from the existing file or 0644 [code: `replace_policy_file`]), it would publish the fleet's shape, and the block is re-rendered on every save, so comments inside it would be lost anyway. Notifications carry counts only. |
| 11 | **Crash between `apt-mark` and the file write** | The daemon holds first and writes the file last. A crash between the two leaves a hold the file does not record; it is not detectable by this tool (`locks_applied` is read only for recorded locks) [code: order of steps in `apply_settings_change`]. Existing behaviour, made slightly likelier by volume; the verify step checks `locks_applied` after every write. |
| 12 | **Too many or too big** | 256 locks per device, 5 stages, per-run record cap (4.1), parallel limit 8, 20 s read limit; a host receiving more than 20 new locks shows "each takes an `apt-mark` call; this may take a while" (the 300 s call limit applies). |
| 13 | **Wrong target** (an address reused by another machine) | The existing `expect_host`-style guard is for shutdown only; for a settings write the check is the revision read just before it, which a different machine will not match. A stale answer is reported. The preview shows the name the daemon reports for itself next to the app's name for it. |
| 14 | **Agent with a shell as the same user** | It can use the CLI like the person. Same bound as the schedules design: nothing here widens what the CLI already allows; every write is audited on the host. |

## 6. Test plan and phased build

### 6.1 Tests (exact expectations)

Pure function `planCopy` (`app/src/lib/settingscopy.test.ts`, new). Strategy columns: sets "add" unless noted.

| # | Case | Expectation |
|---|---|---|
| 1 | Source `{safe, obsolete, skip [firmware], locks [a,b]}`, target defaults | Result equals the source with lock stamps absent; sentences: safe, obsolete, firmware off, lock a, lock b |
| 2 | Same, target already identical except `since` dates | `in_sync`; no write planned; text "Already identical" |
| 3 | Target has locks [c], source [a], add | Result locks `[a, c]`; no release sentence |
| 4 | Same, make identical | Result `[a]`; sentence "Unlock c"; flagged as releasing; typed confirmation required |
| 5 | Target skip [snap-prune], source skip [firmware], add | `[snap-prune, firmware]` in run order |
| 6 | Same, make identical | `[firmware]`; sentence "Remove old snap revisions will run again" |
| 7 | Source locks `[a]` not installed on target | Lock a skipped, listed "Not installed here"; result locks unchanged; if it was the only change, `in_sync` |
| 8 | Lock installed with a different version than the source's record | Warning with both versions; unticked; unticked means not in the result |
| 9 | Locked package has a pending security update on target | Red, unticked, typed confirmation required once ticked |
| 10 | Lock name already held by a hand-written rule on target | Included; note shown |
| 11 | Field unticked (upgrade mode off) | Result keeps the target's mode |
| 12 | Target hand rules force `safe`, source `full` | Result `full`, note "forced by this server's own rules" |
| 13 | Source with hand rules | Source line lists them as not copied; the result contains none |
| 14 | Order of locks in the source differs | Same result (names sorted by `normalizeSettings`) |
| 15 | `PackageStates` absent (old daemon or error) | No not-installed or version checks; lock rows say "not checked"; no lock is dropped silently |
| 16 | Targets: 3 write, no flags | No typed confirmation; 4 write: `copy settings to 4 servers` required |
| 17 | Record size for 8 targets with 256 locks each | Refused before start with the "too much to record" text |

Runner (`app/src/lib/bulk.test.ts`, extended; scripted fake `Env`).

| # | Case | Expectation |
|---|---|---|
| 18 | Canary 1, canary fails | No other host written; run state `breaker`; note names the canary |
| 19 | Two failures with `stopAfter: 2` | Remaining hosts `Not started`; state `breaker` |
| 20 | Host busy at write | Step `skipped` with "Not started: a job is running"; failure count unchanged; included by `unfinishedHosts` |
| 21 | Host's revision differs from preview | Step failed "Changed since you looked"; nothing sent |
| 22 | Reply lost, re-read equals result | Step `ok`, text "applied; the reply was lost"; no second write |
| 23 | Reply lost, re-read equals before | Step failed, no second write |
| 24 | Reply lost, re-read fails | Step failed "Unknown result", retry offered, no write attempted by the worker |
| 25 | Reply differs from result (host wrote something else) | Step failed with the difference |
| 26 | `before` saved at start | Run saved with every `before` before the first `call` |
| 27 | Undo: revision equals `revision_after` | One write with that revision; undone |
| 28 | Undo: settings changed since | Step reported "moved on"; no `set` call is made |
| 29 | Undo: revision differs, settings equal | Not selected by default; with the tick, one write with a fresh revision |
| 30 | Undo restoring a removed lock | Sent without version/date; text says re-locked at today's installed version |

Daemon side (`crates/overseer-exec/tests/exec_flow.rs`, `crates/overseer/src/mcp.rs`, `crates/overseer-proto/src/lib.rs`).

| # | Case | Expectation |
|---|---|---|
| 31 | `apply` requested while a settings change is mid-`apt-mark` | Refused with Busy (new test; fixes the gap in section 5, row 2) |
| 32 | `GetPackageStates` with 3 names (installed, not installed, unknown) | Three states, no write; 257 names refused by `check_limits`; invalid name fails to parse |
| 33 | `GetPackageStates` is classed read-only | `is_mutating()` is false; present in no MCP tool list; `class_of` is `None` |
| 34 | Set with a lock for a not-installed package on the fake apt | Pins the executor's current behaviour (passes `apt-mark hold`), documented in the test |
| 35 | Agent request for settings in `auto` mode | Still refused (existing test stays green) |
| 36 | Fake apt records argv for a name containing `.` and `+` | Exactly one argv element per name, no shell |

Real hosts: **none in this design.** A first real use is a copy between two disposable hosts, with the owner's authorization
per host (`AGENTS.md` rule 1), recorded under `docs/rollouts/`.

### 6.2 Phased build (each usable alone; sizes are rough: S under 80 lines, M under 300, L above)

| Phase | Delivers | Files touched | Size |
|---|---|---|---|
| **C0 Gap fix** | `begin()` refuses while a settings change runs | `crates/overseer-exec/src/ops.rs`, test in `crates/overseer-exec/tests/exec_flow.rs` | S |
| **C1 Pure core** | `planCopy`, classification, warnings, size check, `sameSettings` ignoring stamps | new `app/src/lib/settingscopy.ts` and `settingscopy.test.ts`; no edit to `derive.ts` (it is reused) | M |
| **C2 Package states read** (recommended) | `GetPackageStates`, executor read via the existing `dpkg-query` path, TS type, preview wiring | `crates/overseer-proto/src/lib.rs`, `crates/overseer-exec/src/ops.rs` and `ops/settings.rs` (or a new `ops/packages.rs`), `app/src/lib/types.ts`, `app/src/lib/daemon.svelte.ts` | M |
| **C3 Runner** | kind `settings`, work, write-ahead record, verify, ambiguity handling | `app/src/lib/derive.ts`, `bulkrun.ts`, `bulkwork.ts`, `bulk.svelte.ts`, `bulk.test.ts`, `app/src-tauri/src/bulkstate.rs` (accept kind, test), `FleetDashboard.svelte` (title table) | M |
| **C4 Dialog** | "Copy to..." on the card, fleet entry, preview rows, typed confirmation | new `CopySettingsDialog.svelte`, `UpdateSettingsCard.svelte`, `FleetDashboard.svelte`, a new `app/src/styles/components/copy-settings.css` (CSS only there) | L |
| **C5 Undo** | "Undo this copy" with the three row table | `RunPanel.svelte`, `bulkwork.ts`, `bulk.test.ts`, the dialog | M |
| **C6 Docs** | `README.md`, `app/README.md`, `docs/REQUIREMENTS.md` (K7 text, new K8), `docs/UPDATE_CLEAN_PARITY.md` control 7 note, `MEMORY.md` (private) | docs | S |
| **C7 CLI file import** (optional) | `overseer settings set --from-file` with the same field and strategy flags; tests in `crates/overseer/tests/cli.rs` | `crates/overseer/src/main.rs`, `crates/overseer/src/lib.rs` | S to M |
| **C8 Templates** (later, with SCH-4) | a stored settings document as the source | with `schedules.yaml` | not sized |

Exit for C1 to C5: tests 1 to 30 pass (`pnpm test`, `pnpm run check`); 31 to 36 pass with `cargo test --workspace`; the dialog works
against the fake daemon with a canary, a busy host, an old daemon, a read-only host and an undo. Then, only with
authorization, two disposable hosts. `scripts/check-private.sh` before any commit; no real names in tests.

## 7. Open questions for the owner (with a recommendation)

1. **Default for locks and skipped stages: add-only or make identical?** Recommend **add-only**, with "Make identical" as
   an explicit tick that names each release and needs typed confirmation. Reason: releasing a lock or a skip is silent and
   delayed; adding is not.
2. **A lock on a package with a pending security update, or at a different version than the source's: warn or require a tick?**
   Recommend **unticked by default, one tick to allow**. Reason: the lock is exactly what stops that fix.
3. **Add the small read `GetPackageStates` to the root executor now?** Recommend **yes** (up to 256 names, `dpkg-query`
   only, read-only, no new privilege class). It is the only way to say "not installed here" before writing. Without it,
   the rest works and those two checks say "not checked".
4. **One-shot copy now, or wait for stored templates (K7 says "rides on the schedule templates")?** Recommend **one-shot now**,
   with the pure core taking a settings document so a template can be the source later (C8).
5. **The old Python tool rejects `upgrade-mode` and `cache-clean`: acknowledge once per run, or block copying those modes?**
   Recommend **acknowledge once per run** (the app cannot see whether the old tool is still there). If you want certainty,
   say which hosts still run it and they can be excluded.
6. **May an agent ever propose a copy for a person to approve?** Recommend **no in v1** (same answer as schedules question 5);
   an agent can read every host with `get_update_settings` and describe the differences.

## 8. Evidence behind the **[code]** claims (what was read, 2026-12-06)

- `crates/overseer-proto/src/settings.rs`: `UpdateSettings`, `PackageLock`, `validate`, `describe`, `SettingsInfo`, `text_revision`
  (a hash of the **whole** file text); `crates/overseer-proto/src/lib.rs`: `SkipStage`, `Operation::{Get,Set}UpdateSettings`,
  `is_mutating`, `summary()` (names only), `check_limits` (revision hex, duplicates, 256 locks), `PackageName` parsing (`check_package`).
- `crates/overseer-exec/src/ops/settings.rs`: file trust check, `Stale` on revision mismatch, `Busy` while a job runs or
  another change runs, `plan_change` (new locks stamped from `dpkg-query` and the clock, existing records kept, hand-held
  packages not released), holds first then the file, undo of marks on failure, 20 kept backups, `MARK_TIMEOUT` 90 s;
  `crates/overseer-exec/src/ops.rs`: `begin()` (no `settings_busy` check), engine errors returned as `unavailable`.
- `crates/overseer-engine/src/settings.rs`: the marked block, strict reader, `render_block` (comments are not preserved), `describe`.
- `crates/overseer/src/main.rs` (`settings show|set`, single `--socket`), `crates/overseer/src/mcp.rs` (read tool with `host`,
  no write tool; test that a hand-built request is refused), `crates/overseer-proto/src/approvals.rs` (`class_of`).
- `app/src/lib/bulkrun.ts` (`execute`, canary, breaker, `unfinishedHosts`, `DEFAULTS`), `bulkwork.ts` (`makeWork`, `Env`),
  `bulk.svelte.ts`, `derive.ts` (`BulkKind`, `bulkEligibility`, `settingsChanges`, `normalizeSettings`, `deviceFloors`,
  `lockProblem`), `UpdateSettingsCard.svelte`, `daemon.svelte.ts` (`loadSettings`, `saveSettings`, `invalid` means old daemon),
  `FleetDashboard.svelte` (typed confirmation only for restart and shutdown), `RunPanel.svelte` (retry);
  `app/src-tauri/src/bulkstate.rs` (history as opaque JSON, 200 runs, 96 KiB each, kinds accepted by `set_limits`, backup list),
  `app/src-tauri/src/daemon.rs` (`CALL_LIMIT` 300 s).
- `docs/ENGINE_PORT.md` line about the reference tool rejecting `upgrade-mode` and `cache-clean`; `docs/SCHEDULES.md` sections 5.4
  and 6.5 (vocabulary and machinery reused); `docs/REQUIREMENTS.md` K4, K6, K7.

**Findings in existing code, for whoever owns it** (nothing was edited): `begin()` ignores `settings_busy` (section 5, row 2); the run
history silently drops a record above 96 KiB and the runner swallows that (section 4.1); the hold-then-write order leaves an
unrecorded hold after a crash (row 11).

**Not verified:** how `apt-mark hold` behaves for a package that is not installed or for a name with `.`/`+` as a pattern; the
`kind` strings of removal rows in a plan; whether a real unattended `apt` blocks `apt-mark`. No real host was touched and nothing was run.
