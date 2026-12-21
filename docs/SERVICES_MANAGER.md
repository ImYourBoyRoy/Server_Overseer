# ./docs/SERVICES_MANAGER.md
# Service manager: one vocabulary across the app, the CLI and MCP (design)

Status: **S0 to S5 built 2026-12-10 to 2026-12-14, against fakes; the CLI path was rehearsed once on one real lab host on 2026-12-15 (below).** S4 (fleet bulk, section 13.1) and the S5 closeout were built 2026-12-14; see "13.1 as built" for the deviations. **Proven once on one real lab host (2026-12-15, owner-authorised, over the CLI):** `service list`, `service show` (read-only), an ordinary `restart` of `cron.service` (new process, active, read-back agreed) and a guarded `restart` of `ssh.service` with `--yes` (preflight, rescue timer armed, restart in under a second, timer cancelled; the host journal shows the order and nothing was left armed). **Also proven once on that host (2026-12-15):** the bulk-run code (preview, write-ahead record, typed operation, job follow, read-back, stop and its undo, and the refusal of guarded and Overseer's own units) ran against its real daemon, one server, through a Node harness that reused the app's own planner and runner (the window itself was not driven). **Unproven:** the guarded restart of `tailscaled`, a failed or slow guarded restart (the rescue timer firing), enable, disable and overrides on a real host, the bulk run on more than one server (canary, breaker, a failing server) and every app screen on a real fleet; the typed confirmation phrase has only run against fakes, the dialog was looked at in a throwaway mock window (dark at 800 px, light at 390 px, a keyboard pass) and not driven by a person, the Services-tab entry ("Do this on other servers...") was checked by type-checking only, and a rehearsal on a disposable guest (H3) is still to do. The proposal was written 2026-12-08 by a
design agent without changing code. Built: the parity skeleton (capability table, wording table with reason ids, generated snapshot
`app/src/lib/generated/service-table.json`, the parity tests of section 12), protection v2 (`resolve_protection` with its fuzz
tests), the S0 reads (`ListUnits`, the extended `ReadUnit`, `ReadJournal`), the S1 actions (start, restart, reload, reset-failed),
and in S2 and S3 stop, enable and disable (also `--now`), the **guarded restart** of `ssh*` and `tailscaled` (`sshd -t` preflight for
ssh, lifeline snapshot and collateral check, a transient `systemd-run` rescue timer armed before the restart and cancelled after the
verified one, `resume_service_guards` at executor start), the approval classes `service` and `critical`, the owner's protection rules
(`Policy.services.protect`, `overseer service protect list|add|remove`, the Rules-tab card), `RestartServices []` classification, and
override editing on every surface (`overseer service override set|remove`, the MCP tools `request_set_override` and
`request_remove_override`, the drawer's Settings tab with the shared wording; agents are refused `infinity` start and stop timeouts).
`StatusInfo.features` carries `services/1`, `services/2` and `services/3`. **Only the one CLI rehearsal above ran on a real host**: every test uses the fake
`systemctl`, `journalctl`, `docker`, `sshd`, `systemd-run` and a fixture `/proc`; the guarded restart of ssh ran once on a real lab host (2026-12-15) and the
failure paths (a restart that does not come back, so the rescue timer fires) must still be rehearsed on a disposable guest (section 18, H3). No window was driven by a person (the changed app screens were looked at
in the built-in browser against a throwaway mock backend). Owner decisions of 2026-12-10 that this build follows: ssh* and
tailscaled may be restarted with the guard; **no typed confirmation phrase anywhere for services** (CLI `--yes`, the app's plain
confirm dialog, an MCP request waits for a person); three approval classes (`restart`, `service`, `critical`, the last with no auto
mode); the other open questions keep the defaults of section 19.

Deviations from this design, all deliberate: (1) there is no `confirm` field and no phrase: `ActionState.confirm` is `none` or
`explicit` (a plain yes), and `confirm_needed`, `confirm_wrong` and 11.3's phrase do not exist; (2) the daemon's own two units, dbus,
logind, journald, networkd, resolved and the firewall, networking, ipmi and fan units stay **blocked**, stop and disable of ssh* and
tailscaled stay blocked, and a guarded unit offers only start, restart, reload and reset-failed; (3) a trigger or dependent note at
level guarded or blocked makes the unit blocked, except for units of the same family (same stem: `ssh.service`, `ssh.socket`, the
`sshd` alias), otherwise ssh could never restart itself; (4) when an owner rule and a built-in entry tie in level the built-in one is
shown, an owner rule can only raise a level, and a pattern needs at least three characters that are not stars; (5) the `owner`
sentence's parameter is `via` (the rule's own words), not `why`; (6) the guard record is `<state_dir>/guards/<jobid>.json` (0600) and
the timer is `overseer-guard-<jobid>`; `Config` gained `sshd` and `guard_rescue_secs` (90); a failed restart leaves the timer armed
and a second guarded restart of the same unit is refused as busy until it fires or the record is tidied; (7) disruptive requests fail
closed (`Unavailable`) when the saved policy file is damaged, reads and gentle verbs do not; (8) the gateway expands
`RestartServices []` into the verdict's explicit unit list and files the request in the strictest class among them, and an unreadable or
empty verdict is an error; (9) the legacy MCP tool `request_service_control` is removed (`read_unit` stays as an alias of `show_service`);
(10) per host at most 10 waiting service requests and 20 per minute including auto-run ones; (11) the app offers the `--now` forms as
their own menu entries from the host's allowed list, not as a checkbox; (12) `ufw` stays blocked; (13) `explain.ts` keeps its own
"job already running" sentence because a test pins it. **Tightening to know about:** a host that set `restart = auto` no longer lets an
agent restart a careful or guarded service, touch a unit the update rules require, or edit an override without a person: those are
class `critical`, which has no auto mode; stop, enable and disable moved to the new `service` class, which starts as `ask` on every host.
Not built: the schedules step (13.2).
It answers the owner's request of 2026-12-08: "it would be VERY useful to be able
to modify all of these services easily from the utility too ... make sure it ensures full continuity between UI, CLI, and MCP."
It extends requirement **D1** (control services) and **D3** (read and edit units) in `docs/REQUIREMENTS.md`, which are today
partial: only the app can edit a unit, and only a few allow-listed settings.

Legend: **[code]** was read in this repository (symbols are cited, not line numbers, because other sessions edit the files);
**[proposal]** is this design's choice; **[inference]** is reasoning about behaviour that was not run (systemd behaviour above all:
every such claim must be checked read-only on a lab host in S0, see section 17). Host names are neutral (`builder`, `spare`,
`fileserver`, `alice`). Nothing in this file names a real host, user or private unit (`AGENTS.md` rule 7); owner-specific
protections are data on the host (section 5.6), never source.

## 0. The decisions in one screen

1. **One closed vocabulary, written once, in `overseer-proto`.** A capability table (`service_capabilities()`), a wording table
   (action names, effect sentences, refusal reasons, confirmation phrases) and the protection table live in one new module
   `crates/overseer-proto/src/services/`. The executor, the CLI, the MCP server and (through a generated, checked-in snapshot)
   the app all read them. A Rust test and a TS test fail CI when any surface drifts (section 12).
2. **The host decides, the surfaces only render.** The executor computes, for every unit, what may be done to it now, in which
   approval class, whether a typed confirmation is needed, and why not otherwise (`UnitRow.allowed`, `UnitInfo.actions`).
   The app greys buttons from that answer, the CLI refuses with that sentence, the gateway files requests in that class. No surface
   keeps its own copy of the rules. Today the app asks a compiled-in table (`service_protection` over `overseer_proto::protection`)
   and the gateway classifies by name only (`class_of`) [code]; both are too weak once aliases, sockets and host rules exist.
3. **Protection is a level plus a reason, keyed on the unit's stem, aliases and relatives**, not on exact strings. Four levels:
   `blocked` (read only), `guarded` (restart only, with a plain yes and a rescue timer), `warn` (allowed, always asks a
   person), none. Built-in lists cover Overseer itself, the machine's core, the lifelines (ssh, tailscaled) and what the owner put
   out of scope (firewall, networking, fan control, hardware management). The owner extends them per host in the typed policy
   (`services.protect`), and extensions can only add protection, never remove a built-in entry.
4. **Three approval classes for services** (section 7): `restart` (start, restart, reload, reset-failed of ordinary units; ask by
   default, may be `auto`), a new `service` class (stop, enable, disable and their `--now` forms; ask by default, may be `auto`) and a new
   **`critical` class that has no auto mode**, like `access` today (restart of a warn-level or guarded unit, every action on a unit
   the fleet policy requires, every override edit). This tightens today, where every service action is class `restart`.
5. **Every state-changing action stays a job** (`Reply::Accepted`), as `ServiceControl` is today, so the Activity tab, `--detach`,
   follow, `approval_status` and the bulk runner keep working. The job's last step reads the unit back and fails the job if the
   result is not the one asked for.
6. **A restart from the manager goes through the same pipeline as the verdict's restart** (run lock, busy rules, `graceful docker`,
   `require-service` re-check). Today `ServiceControl` does none of that [code: `Executor::service_control` calls only `begin`].
7. **The lifelines are never cut off silently.** Guarded restarts arm a transient `systemd-run` timer that starts the unit again,
   run a preflight (`sshd -t` for ssh), and verify; every stop or restart snapshots the lifeline units and starts any that went down
   as a side effect. The account switch's self-undoing design is the precedent [code: `ops/accounts.rs`, `systemd_run`,
   `resume_account_switch`].
8. **Parity is a test, not a promise.** `service_capabilities()` lists each capability with its operation (and action), CLI
   subcommand, MCP tool and app function; `cargo test` and `pnpm test` check every row both ways (section 12). The test lands in S0
   and grows with each phase.
9. **Phases** S0 to S5 (section 18), each usable alone: S0 read-only list, detail and journal on all three surfaces; S1 start,
   restart, reload, reset-failed and the new protection; S2 stop, enable, disable, `--now`, new classes, guarded restart; S3 override
   editing on CLI and MCP (the app has it); S4 fleet bulk; S5 closeout.

## 1. What the owner asked for, and where it is answered

| Ask (2026-12-08) | Answered in |
|---|---|
| List all services, timers, sockets with state, enablement, description, since, PID, memory, CPU, file path, override, failed, "needs restart" | 4.2 (`UnitRow`), 6.1 (how it is read) |
| Unit detail: read-only unit text, recent journal lines, bounded | 4.3, 4.4 |
| Actions: start, stop, restart, reload, enable, disable (now or not), reset-failed, override editing | 4.5, 6, 8 to 10 |
| Closed typed operations, no command strings, no `systemctl kill`, no SIGKILL, validated `UnitName` | 4.1, 6.5, 14.3 |
| Privilege split, audit of every state-changing request | 6, 14.1 |
| Approval classes and default modes; should a "critical" class never be automatable | 7 |
| Out-of-scope units visible but not controllable; lifelines protected; owner can extend; plain-language refusals | 5 |
| Interaction with update-run busy rules and the run lock; `require-service`; the restart verdict; scheduled work; docker and libvirt graceful rules | 6.3, 6.4, 13.2 |
| Continuity: proto, CLI, MCP, app, parity test, one wording table | 4, 8 to 12 |
| Bulk and fleet, audit and privacy, limits, performance, old daemons, red team, test plan, phases, risks, open questions | 13 to 20 |

Proposed requirements rows (to add to `docs/REQUIREMENTS.md` when the owner accepts the scope; AGENTS.md says no slice is built
before the owner sees it against that list): **D5** service manager (this document); **D1** and **D3** point to it.

## 2. What exists today [code], and what is wrong with it

### 2.1 The pieces

| Piece | Where | Behaviour |
|---|---|---|
| `Operation::{ServiceControl, ReadUnit, SetOverride, RemoveOverride}` | `overseer-proto/src/lib.rs` | Unit names are `ControllableUnit`: only `.service` and `.timer`, charset `[A-Za-z0-9:_.\-@\\]`, 256 bytes, no leading `-`. Actions: `start stop restart enable disable`. |
| `UnitName` | same | `.service` only; used by `RestartServices`. |
| Protection | `overseer_proto::protection()`: `BLOCKED_EXACT`, `BLOCKED_PREFIX`, `WARN_EXACT`, and `*fan-controller.service` | Exact string and prefix match on the **requested** name. `Blocked` refuses everything but reads; `Warn` only adds text in the app. |
| Executor handlers | `overseer-exec/src/ops.rs`: `service_control`, `read_unit`, `set_override`, `remove_override`, `guard_edit` | `service_control` refuses blocked units, then `begin()` (one job at a time, refuses when held), then one `systemctl <verb> -- <unit>`. Overrides write `<unit_dir>/<unit>.d/overseer.conf`, `daemon-reload`, read back, undo on failure; refuse foreign drop-ins and symlinks. |
| Approvals | `overseer-proto/src/approvals.rs`: `Class::{Apply, Restart, Access}`, `class_of` | `ServiceControl` is class `Restart` for all five actions. `SetOverride` and `RemoveOverride` have **no class**, so agents cannot ask for them. `Access` has no auto mode. |
| Daemon | `overseerd/src/lib.rs` | There is **no per-operation allow list** in the daemon: `authorize()` allows callers (users and groups from the install record), `handle()` audits every `is_mutating()` request **before** forwarding and refuses if the audit log cannot be written. The only allow lists on this path are the protection tables in `overseer-proto`, enforced by the executor. |
| CLI | `overseer/src/main.rs`: `Cmd::Service { action, unit, detach }` | `overseer service <start|stop|restart|enable|disable> UNIT`. **No list, no show, no journal, no reload, no override.** |
| MCP | `overseer/src/mcp.rs`: `tools()` | `read_unit` (free) and one `request_service_control` with an action enum. **No list, no journal, no override.** |
| App | `ServicesPanel.svelte`, `UnitDialog.svelte`, `HostDetail.svelte`, `daemon.svelte.ts`, `derive.ts` | The list comes from the **read-only SSH probe**, not the daemon, and is cut by `head -n 600` (services), `900` (unit files), `100` (timers) in `probe.rs`. Actions and their sentences (`VERB`, `EFFECT`) live in `HostDetail.svelte`. The dialog edits overrides over `read_unit` / `set_override` / `remove_override`. |
| Fake host for tests | `overseer-exec/tests/fixtures/fake-systemctl.sh` | Stateless: records every call; answers `show` (one unit), `cat`, `is-active`, `try-restart`, `reboot`, `daemon-reload`; every other verb exits 0. |

### 2.2 Defects found while reading (each is closed by this design)

| # | Defect | Evidence | Closed in |
|---|---|---|---|
| G1 | A service action skips the run lock, the busy rules, `graceful docker` and the `require-service` re-check that a verdict restart applies. A person (or an `auto` agent) can restart `docker.service` and kill the containers with no graceful stop. | `service_control` vs `restart_services` / `take_run_lock` / `guard_busy` / `DOCKER_UNITS` in `ops/restart.rs` | 6.3 |
| G2 | Protection is an exact-string match on the requested name. `ssh@x.service`, `SSH.service`, an alias, `dbus.socket` (sockets are not accepted by the parser today, but will be) and a service whose socket is protected are not covered. | `protection()`; `check_controllable` | 5.2 |
| G3 | `ufw.service` is only `Warn`, but `AGENTS.md` rule 6 puts UFW out of scope. `tailscaled.service` is `Blocked` outright although the owner's brief wants a guarded restart. | `WARN_EXACT`, `BLOCKED_EXACT` | 5.1, open question 2 and 1 |
| G4 | The CLI cannot read a unit or edit an override; MCP cannot edit an override; the CLI and MCP cannot list services. Continuity is broken today. | `Cmd` enum; `tools()` | 8, 9 |
| G5 | The same sentence exists three times: the executor's refusal, the app's `EFFECT` map, and MCP descriptions. | `HostDetail.svelte`, `ops.rs`, `mcp.rs` | 11 |
| G6 | The app's list is truncated at 600 and has no PID, memory, override flag or restart flag. | `probe.rs` script | 6.1 |
| G7 | The app's `Operation` union in `types.ts` is hand-copied from the Rust enum; nothing checks them against each other. | `types.ts` | 12 |
| G8 | The gateway classes a request by the unit **name** only; an alias or a host rule it cannot see can lower the class. | `class_of` | 7.3 |
| G9 | Every action writes a job record and a log that are never removed; the job-retention decision is open. A busy service manager grows that directory. | `docs/DESIGN.md` section 14, "Job and log retention" | risk R3, open question 6 |
| G10 | `RestartServices` with an empty list restarts everything the verdict calls restartable, including `docker.service`, in class `restart` (auto-able). | `class_of`, `services_plan` | 7.4 |

## 3. Vocabulary (one set of words on every surface)

| Term | Meaning | Wire form |
|---|---|---|
| **unit** | a systemd unit this tool can show | a validated `ControllableUnit` |
| **kind** | `service`, `timer`, `socket`, `path` (the four kinds that can be started and stopped; targets, mounts, slices, scopes and devices are not listed) | `UnitKind`, snake_case |
| **state** | systemd's `ActiveState` and `SubState` words, unchanged | strings |
| **running / active / failed / stopped** | the four list filters, exactly as `matchesFilter` defines them today: running = active and sub `running`; active = active; failed = failed; stopped = inactive | `StateFilter` |
| **at boot** | systemd's `UnitFileState`: `enabled`, `disabled`, `masked`, `static`, `indirect`, `generated`, `transient`, `alias`, `linked`, `enabled-runtime`, `bad` | string, `enablement` |
| **action** | what a person can ask for | `ServiceAction`, kebab-case on the CLI, snake_case on the wire |
| **protected** | cannot be changed here, or only with care | `ProtectionNote { level, reason, via }` |
| **override** | the one drop-in file this tool owns, `<unit>.d/overseer.conf` | existing |
| **needs a restart** | the restart verdict lists it as running old code | `needs_restart` |
| **class** | who may approve (section 7) | `Class` |

The existing sentences are kept where they exist (see 11) so nothing a person has learned changes.

## 4. Protocol: operations, replies, limits, audit text

All additions are additive on the wire: new optional request fields use `skip_serializing_if`, new reply fields use
`#[serde(default)]`, as the `package` field of `UnitInfo` did [code: test `a_unit_reply_from_an_older_daemon_without_package_still_reads`].
Requests keep `deny_unknown_fields`, so an old daemon refuses what it does not know (fails closed); clients therefore gate on the
`features` string (section 15).

### 4.1 Names

[proposal] `ControllableUnit` is widened to `.service`, `.timer`, `.socket`, `.path` (same charset, length and `-` rule; the type name
stays so no call site changes; its doc comment and error text change to "service, timer, socket or path unit name"). `UnitName`
(`.service` only, used by `RestartServices`) is untouched. A name is a name, never a path or a pattern: `/`, `*`, `?`, `[`, spaces
and non-ASCII are not in the charset, so `systemctl enable /tmp/x.service` and glob arguments are unrepresentable. Every
`systemctl` argument list ends options with `--` before the name [code: `service_control`].

### 4.2 `ListUnits` and `Reply::Units`

```rust
Operation::ListUnits { filter: UnitFilter }          // read-only; not audited (section 14.1)

pub struct UnitFilter {                               // every field optional; the default lists everything, newest 500
    pub kinds: Vec<UnitKind>,                         // empty = all four
    pub state: StateFilter,                           // all | running | active | failed | inactive   (default all)
    pub enablement: Option<EnableFilter>,             // enabled | disabled | masked | static
    pub query: String,                                // case-insensitive ASCII substring of name or description
    pub needs_restart: bool,                          // only units the verdict lists (this also reads the verdict)
    pub restart_flags: bool,                          // fill UnitRow.needs_restart without filtering (reads the verdict; the app sets it)
    pub overridden: bool,                             // only units with this tool's override
    pub protected: bool,                              // only units with a ProtectionNote
    pub limit: u16,                                   // 0 = 500; most 1500
}

Reply::Units { units: Vec<UnitRow>, total: u32, truncated: bool, notes: Vec<String>, taken_at: u64 }

pub struct UnitRow {
    pub name: String,            pub kind: UnitKind,
    pub load: String,            // loaded | masked | not-found | error
    pub active: String,          pub sub: String,
    pub enablement: String,      // see section 3
    pub description: String,     // at most 120 characters, control characters removed
    pub since: Option<u64>,      // unix seconds it last became active
    pub main_pid: Option<u32>,
    pub memory_bytes: Option<u64>,   pub cpu_secs: Option<u64>,   // only when systemd accounts them
    pub fragment: String,        // unit file path, at most 160 characters, empty when generated or temporary
    pub has_override: bool,      pub other_dropins: bool,
    pub failed: bool,            pub result: String,   // systemd's Result word when failed (exit-code, timeout, signal ...)
    pub needs_restart: Option<bool>,   // None: not asked, or the verdict could not be read (a note says which)
    pub template: bool,          pub transient: bool,
    pub protection: Option<ProtectionNote>,
    pub allowed: Vec<ServiceAction>,   // what the host would accept for this unit right now
}
pub struct ProtectionNote { pub level: ProtectionLevel, pub reason: ReasonCode, pub via: Option<String> }
```

`ProtectionLevel` becomes `blocked | guarded | warn` (the existing enum has `Blocked` and `Warn` and is serialised only; adding a
variant is compatible [code: `ProtectionLevel` derives `Serialize` only, so the app's `Protection` TS type must learn `guarded`]).
`ReasonCode` is the stable id of a sentence in the wording table (section 11): rows carry the id, not the sentence, so a list of 1,500
units is small and every client renders the same text from the same table.

Size: about 330 bytes per row, so 1,500 rows is about 500 KB, under `MAX_FRAME_BYTES` (1 MiB) [code]. The executor stops adding rows at
1,500 rows or 700 KB, sets `truncated`, and reports `total`. The default `limit` 500 is for agents and the CLI; the app asks for 1,500.

`needs_restart` is filled only when the filter sets `restart_flags` or `needs_restart` (the app sets `restart_flags`): the executor then runs the existing verdict
(`verdict_json`, bounded to 60 s for this purpose) and marks the units it lists. A timeout or error leaves `None` and adds a note
("restart flags unavailable: ..."), it never fails the list.

### 4.3 `ReadUnit` (exists) and `UnitInfo` (extended)

`ReadUnit` and `Reply::Unit` stay the one detail read (CLI `show`, MCP `show_service`, the drawer). New `#[serde(default)]` fields:
`kind`, `since_unix`, `main_pid`, `memory_bytes`, `cpu_secs`, `n_restarts`, `result`, `aliases` (systemd `Names`), `requires`,
`required_by`, `wanted_by` (each at most 32 names), `need_daemon_reload`, `can_reload`, `template`, `transient`, `needs_restart`,
`protection: Option<ProtectionNote>`, `policy_notes: Vec<PolicyNote>` (for example `required_service`, from the fleet policy's
`require-service`), and **`actions: Vec<ActionState>`**:

```rust
pub struct ActionState {
    pub action: ActionKey,               // the nine ServiceActions plus override_set and override_remove
    pub allowed: bool,
    pub class: Class,                    // restart | service | critical (section 7)
    pub confirm: Confirm,                // none | explicit  (as built: a plain yes, never a phrase)
    pub reason: Option<ReasonCode>,      // why not allowed, or why it needs care
    pub via: Option<String>,             // the protected unit the reason traces to (alias, trigger, dependent)
}
```

`actions` is computed by one function, `services::action_state(&Resolved, ServiceAction, &HostRules)`, that the executor also calls
when it enforces the action (6.2): what the screen offers and what the host accepts cannot differ. `override_*`, `editable`, `edit_note` and `allowed`
(the settings allow-list) keep their meaning; the two override capabilities also appear in `actions` as `override_set` and `override_remove`
(`ActionKey` is the nine `ServiceAction` values plus those two, so `UnitRow.allowed`, which lists only control actions, stays a
`Vec<ServiceAction>`).

### 4.4 `ReadJournal` and `Reply::Journal`

```rust
Operation::ReadJournal { unit: ControllableUnit, lines: u16, errors_only: bool }   // lines 1..=200 (0 = 50); read-only, audited
Reply::Journal { unit: String, lines: Vec<JournalLine>, truncated: bool }
pub struct JournalLine { pub at: u64, pub prio: u8, pub who: String, pub text: String }   // who: identifier[pid], at most 48 characters
```

The executor runs one fixed command, `journalctl --no-pager -o json -u <unit> -n <lines> [-p warning]` with a fixed program path,
cleared environment and 15 s limit (SIGINT then SIGTERM, never SIGKILL) [code: `run::capture`]. It builds each line itself from the JSON
fields `__REALTIME_TIMESTAMP`, `PRIORITY`, `SYSLOG_IDENTIFIER`, `_PID`, `MESSAGE`; a message that is not text becomes
`[binary data, N bytes]`; control characters including ESC are replaced; a newline inside a message becomes ` / `; one line is at
most 500 characters and the reply at most 64 KiB (then `truncated`). Values after `password`, `passwd`, `passphrase`, `token`, `secret`,
`api key` (also `api_key`, `api-key`, `apikey`), `private key`, `authorization` or `bearer` followed by `=` or `:` are replaced by
`[redacted]` (a quoted value up to its closing quote) [proposal; the same rule as the
`ReadFile` redaction in DESIGN 10; it is a heuristic and the docs say so]. This is the only operation here that returns text a
host process wrote, so it is the injection surface (section 16, row 12).

### 4.5 `ServiceControl` (extended)

```rust
Operation::ServiceControl { unit: ControllableUnit, action: ServiceAction,
                            #[serde(default, skip_serializing_if = "Option::is_none")] confirm: Option<String> }

pub enum ServiceAction { Start, Stop, Restart, Reload, ResetFailed, Enable, EnableNow, Disable, DisableNow }
```

`ServiceAction::ALL` (a `const` array, new) is the single list the tests walk. Wire names are snake_case (`reset_failed`,
`enable_now`); CLI names are kebab-case (`reset-failed`, `enable --now`). The first five wire names that exist today are unchanged.
(As built there is no `confirm` field and no typed phrase: see the status line.) Separate
actions instead of a `now: bool` keep every combination a single, nameable, classifiable capability and make "disable now"
impossible to attach to the wrong verb.

Override operations are unchanged on the wire (`SetOverride`, `RemoveOverride`); in the capability table and in `ActionState` they are the
`ActionKey` values `override_set` and `override_remove`. In S1 the new `ServiceAction` variants (`reload`, `reset_failed`, `enable_now`,
`disable_now`) are all added to the wire at once, because protection v2 and the post-conditions are shared; the CLI, MCP and app
surfaces for the `--now` forms arrived in S2.

Owner extension (5.6) rides on `GetPolicy` / `SetPolicy`: `Policy` gains `#[serde(default, skip_serializing_if = "ServiceRules::is_empty")]
pub services: ServiceRules { protect: Vec<ProtectRule> }`, `ProtectRule { pattern, level, why }`. Writing the key only when non-empty
keeps a downgrade safe, because `Policy` is `deny_unknown_fields` [code] and an old daemon would otherwise refuse a policy file
that has the key.

### 4.6 `check_limits` additions

| Rule | Error text |
|---|---|
| `ListUnits.filter.limit > 1500` | `ask for at most 1500 units at a time` |
| `ListUnits.filter.query` over 64 bytes or any control character | `the search text must be at most 64 plain characters` |
| `ListUnits.filter.kinds` longer than 4 or with repeats | `kinds are listed once each` |
| `ReadJournal.lines` over 200 | `ask for at most 200 journal lines` |
| `ServiceControl.confirm` over 160 bytes or any control character, or present with an action other than `restart` | `a confirmation is only used for a restart` |
| `ProtectRule.pattern`: 1 to 64 bytes, `[A-Za-z0-9:_.@\\*-]` only, at most one `*` per 8 characters, must end in `.service`, `.timer`, `.socket`, `.path` or `*` | `that is not a unit name pattern` |
| `ProtectRule.why`: 0 to 80 plain characters; at most 64 rules | existing `Policy::validate` style |

### 4.7 `summary()` text (the audit line; validated names and fixed words only)

| Operation | Summary |
|---|---|
| `ListUnits` | `list units (failed, service)`: enum words only, never the `query` text |
| `ReadUnit` | `read unit cups.service` (exists) |
| `ReadJournal` | `read journal cups.service (50 lines)` or `... errors only` |
| `ServiceControl` | `service start cups.service`, `service reset-failed cups.service`, `service enable --now cups.service`, `service restart ssh.service (typed confirmation)`; **the phrase itself is never written** |
| `SetOverride` / `RemoveOverride` | unchanged [code] |
| `SetPolicy` | extended with `protect rules N` |

`is_mutating()` stays `false` for the three reads. [proposal] A new `Operation::audits_read()` is true for `ReadJournal` only, and
`overseerd::handle` audits any request where `is_mutating() || audits_read()` (journal text can hold secrets, so who read what is
recorded; the content never is).

## 5. Protection: levels, matching, guard, owner rules, reasons

### 5.1 Levels and the built-in table

| Level | Allowed | Refused |
|---|---|---|
| `blocked` | reads only | every action and every override |
| `guarded` | `start`, `reload`, `reset-failed`, and **`restart` with a plain yes** after a preflight and with a rescue timer | `stop`, `disable`, `enable`, `*-now`, overrides |
| `warn` | everything, but `restart`, `stop`, `enable`, `disable` and overrides are class `critical` (a person always approves) and the surface shows the unit's sentence first | nothing |
| (none) | everything | nothing |

The built-in table is keyed on the **stem** (the name without its suffix) so a service, its socket, its timer and its path unit share
one entry. Matching is ASCII case-insensitive (fail closed). Texts for entries that exist today are kept word for word [code].

| Stem or pattern | Level | Reason id | Sentence (the `Protection.text` of today) |
|---|---|---|---|
| `overseerd`, `overseer-exec`, any stem starting `overseer` | blocked | `self` | This is Server Overseer itself. |
| `dbus`, `dbus-broker`, `polkit`, any stem starting `systemd-` (journald, logind, networkd, resolved, udevd ...), `user@`, `user-runtime-dir@`, `getty@`, `serial-getty@`, `container-getty@`, `autovt@`, `console-getty`, `debug-shell`, `emergency`, `rescue` | blocked | `core` | A core part of the system: it is restarted only by a reboot. (today: "A core systemd service: it is restarted only by a reboot.", "The system message bus: ...", "A login console.", ...; the sentence is chosen per entry as today) |
| `ufw`, `nftables`, `netfilter-persistent`, `iptables`, `NetworkManager*`, `networking`, `networkd-dispatcher`, `netplan-*`, `ifup@`, `wpa_supplicant`, `*fan-controller` (any vendor prefix), `openipmi`, `ipmievd`, `libvirt-guests` | blocked | `out_of_scope` | Managed elsewhere and out of scope here: firewall, networking, fan control, hardware management and the virtual machines' shutdown. [proposal: `ufw` moves from warn to blocked (G3); `nftables`, `netfilter-persistent`, `iptables`, `netplan-*`, `networkd-dispatcher`, `ifup@`, `openipmi`, `ipmievd` are new; the ipmi names are an [inference] about Debian and Ubuntu package unit names and must be confirmed on a host] |
| `ssh`, `sshd` (the Ubuntu alias), `tailscaled` | guarded | `lifeline` | This is how you reach the host. It cannot be stopped, disabled or edited from here; a restart needs a typed confirmation. [proposal: today all three are blocked outright; see open question 1] |
| `docker`, `containerd`, `libvirtd`, `virt*d` (modular libvirt daemons, an [inference] about newer Ubuntu), `smbd`, `nmbd`, `ollama`, `nvidia-persistenced` | warn | per entry | The existing sentences: "Stopping or restarting Docker stops every container on this host.", "File shares disconnect for everyone using them.", and so on [code: `WARN_EXACT`]. `docker.socket` is added next to `docker.service`. |
| any unit the fleet policy lists in `require-service` | warn | `required_service` | This host's update rules require it to be running. Stopping or disabling it makes the next update report a failed health check. [code: `Policy.require_services`; `plan.rs` reports `required_services_down`] |
| a unit with a process that listens on port 9105, 9106, 9110 or 9292 (5.5) | blocked, except container runtimes (docker, containerd, podman): warn | `reserved_port` | It serves port N, which is reserved for another project. |
| owner rules (5.6) | as written | `owner` | The owner's own sentence (`why`), prefixed by "This host's rule: ". |

### 5.2 Matching algorithm (closes G2)

`services::resolve_protection(request_name, systemd_facts, rules) -> Option<ProtectionNote>`; **the strongest level wins**, ties go
to the first reason found, and the check runs on all of:

1. **The requested name**, normalised: lowercased, suffix removed, and for a template instance (`ssh@x`, `getty@tty1`) both the
   instance name and its base (`ssh@`, `getty@`) are looked up, and the base without `@` is also matched against exact stems
   (`ssh@x.service` is protected as `ssh`). No legitimate service is called `ssh@x`; failing closed here costs nothing.
2. **The canonical `Id` and every name in `Names`** from one `systemctl show -p Id,Names,...` (aliases such as `sshd.service`, a
   symlinked unit file, a name the owner linked). The verb is later run on the canonical `Id`, so the unit that was checked is the unit
   that is acted on (the TOCTOU defence of 16, row 6).
3. **One hop of triggers**: `Triggers` and `TriggeredBy` (a socket whose service is protected, a timer or path unit that starts a
   protected service): reason `via_trigger`, `via` names the protected unit.
4. **The reverse-dependency closure, only for `stop`, `restart`, `disable --now` and `stop`-like effects**: the set of units that
   would be stopped or restarted along with this one, from `RequiredBy`, `RequisiteOf`, `BoundBy` and `ConsistsOf`, followed for at
   most 4 rounds and 256 units, one batched `systemctl show` per round (3 s each). If any member is `blocked` or `guarded`, or the
   bound is hit, the action is refused (`via_dependents`; hitting the bound fails closed). `PartOf` and `Wants` do not propagate a
   stop and are not followed. [inference: this matches systemd's documented propagation of `Requires=`, `BindsTo=` and `PartOf=`;
   verify with the fake and then read-only on a lab host.]
5. **The reserved-port net** (5.5) and **owner rules** (5.6).

A unit that is `masked`, a template, or transient is classified by the same rules; it additionally gets the structural refusals in 11.2
(`masked`, `template`, `transient`, `static`).

### 5.3 Collateral check (the unknown-unknowns net)

Before any `stop`, `restart` or `disable --now`, the executor snapshots `is-active` of the **lifeline set**: `overseerd.service`,
`overseer-exec.service`, `ssh.service`, `ssh.socket`, `tailscaled.service`, `dbus.service`, `systemd-logind.service` (the ones that
exist), in one call. After the verb it reads them again. Any unit that was active and no longer is gets one `systemctl start`, the job
fails with `collateral` ("Stopping X also stopped Y. Y was started again."), and the audit line records the outcome. This catches
dependency effects the closure check did not predict, when the executor survives. When the executor itself is taken down, only the
rescue timer of 5.4 helps, and only for guarded restarts; that residual risk is stated in section 16 and 19.

### 5.4 Guarded restart: typed phrase, preflight, rescue timer, verify

> **Decided 2026-12-10 (owner), as built:** there is no typed phrase for services. Where this section says phrase, read: CLI `--yes` (or an interactive "Continue? [y/N]"), the app's one-click confirm dialog that states what happens and how it recovers, and, for an agent, a person's approval of the request. The rest of the section (preflight, rescue timer, verification) is as built.


[proposal; the pattern is the account switch's: write-ahead record, `systemd-run --on-active`, verify on start, undo on failure
[code: `ops/accounts.rs`]]

1. **Phrase.** The request must carry `confirm == confirm_phrase(restart, unit, own_hostname)` (11.3). The executor compares with its
   own host name (`cfg.hostname_path`), as `Shutdown { host }` does [code], so a request meant for `builder` cannot restart `spare`'s
   ssh. Mismatch: `Refused`, reason `confirm_wrong`, nothing is recorded.
2. **Preflight.** A per-unit registry runs a fixed check: for `ssh.service`, `ssh.socket` and `sshd.service`, `sshd -t` (fixed path in
   `Config.sshd`, no other arguments). A non-zero exit refuses the restart with `preflight_failed` and the first line of its output
   (`restarting it could lock you out`). `tailscaled` has no preflight.
3. **Rescue timer.** Write `<state_dir>/guards/<id>.json` (unit, previous `is-active`, deadline), then
   `systemd-run --on-active=90s --unit=overseer-guard-<id> --collect <systemctl> start -- <unit>` (the same program path the account switch
   uses, `AccountConfig.systemd_run`). If arming fails the restart is refused (`guard_failed`). `start` of a running unit is a
   no-op, so a rescue that fires needlessly is harmless.
4. **Restart**, 60 s limit, then poll `is-active` for up to 30 s. Success: stop the transient timer, delete the record. Failure: leave
   the timer armed (it starts the unit again), fail the job, say so.
5. **On executor start** (`resume_service_guards`, called next to `resume_account_switch`): any guard record whose unit is inactive is
   started once; stale records are removed.

What this does not do: it does not repair a unit that fails to start for a reason `start` would not fix, and it cannot help when the
whole host is down. It exists to turn "restart ssh and hope" into "restart ssh, and the host puts it back if it does not return".
Client note: a guarded restart can drop the connection the request came in on; the app and the CLI treat a lost connection during
the job as "reconnecting" and read the job record afterwards (the account switch already works this way [code: `Reply::Switching`,
the app's polling]); the CLI prints the same words.

### 5.5 Reserved ports

Ports 9105, 9106, 9110 and 9292 are the owner's (`AGENTS.md` rule 6, tracked). For a **mutating** request the executor reads, as root
and without any command, `/proc/net/tcp` and `/proc/net/tcp6` for LISTEN sockets on those ports, maps the socket inodes to processes
through `/proc/<pid>/fd` for the pids in the target unit's cgroup (`ControlGroup` from `show`, then `cgroup.procs`), and classifies
the unit as `reserved_port`. Bounded to 512 pids and 1 s; a read error means "unknown" and falls back to names only (a stopped unit
cannot be matched by its sockets; it is covered by name or owner rule). Container runtimes keep `warn` with the port named, because
their `docker-proxy` processes live in their cgroup and blocking them would make Docker unmanageable on any host that publishes a
reserved port. [inference: the cgroup and fd path is standard Linux; check on a lab host in S1. Fake: a `proc_dir` fixture tree.]
`Config` gains `proc_dir` (default `/proc`).

### 5.6 The owner's extension (closes the "extend the protected list" ask)

[proposal] `Policy.services.protect: [{ pattern, level, why }]`, edited by `SetPolicy` with its revision check, so it is admin only
(agents cannot call `SetPolicy`: `class_of` returns `None` [code]), audited, and shown in the app's Rules tab. Patterns match stems
with `*` as in 4.6. Rules can **add** protection or **raise** a level; a rule can never lower or remove a built-in entry (the merge
takes the maximum). Owner-specific unit names (the network supervisor's, the dashboards', the storage monitor's) are entered here on
the host, never in source. A seed list is documented in `docs/rollouts/` (private), and the installer does not write one.
The fleet policy's `require-service` list is read automatically (5.1) and needs no second entry.

Why not the text policy file (`/etc/update-clean/policy.conf`, the engine's grammar): it is shared with the legacy Bash tool, whose
parser may reject an unknown keyword, and the typed policy already has revisions, validation, audit and an editor [code:
`SetPolicy`, `GetPolicy`, REQUIREMENTS D4]. The cost is that `Policy` is `deny_unknown_fields`: see 4.5 for the downgrade rule.

### 5.7 Refusal reasons

Every refusal is `Refused` (or `Busy`/`Held` for the two queue cases) with one sentence from the wording table (11.2). The current shape
is kept: `"{unit} cannot be controlled from here. {sentence}"` for actions and `"... cannot be changed from here. {sentence}"` for
overrides [code], so the existing tests that look for those phrases keep passing, and the app's `Protection.text` is the sentence.

## 6. Execution (the executor, `overseer-exec`)

New code goes in `crates/overseer-exec/src/ops/services.rs`; `ops.rs` only dispatches. `Config` gains `journalctl`, `sshd`, `proc_dir`,
`uptime_path`; `AccountConfig.systemd_run` is reused.

### 6.1 Reading the list (performance, bounds)

At most **two** `systemctl` calls for the whole list, never one per unit:

1. `systemctl show '*.service' '*.timer' '*.socket' '*.path' --no-pager -p Id,Names,LoadState,ActiveState,SubState,UnitFileState,Description,FragmentPath,DropInPaths,MainPID,MemoryCurrent,CPUUsageNSec,ActiveEnterTimestampMonotonic,Result,NRestarts,CanReload,Transient`: every **loaded** unit, blocks separated by blank lines.
2. `systemctl list-unit-files --type=service,timer,socket,path --no-legend --plain --no-pager`: the unit files that are **not loaded**
   (disabled or never started) and their boot state. Rows are merged by name.

Both with a 30 s limit (SIGINT, then SIGTERM after 10 s, never SIGKILL [code: `run::capture`, `CAPTURE_GRACE`]) and the existing 4 MiB capture cap
(`MAX_CAPTURE_BYTES`). `since` is `now - (uptime - ActiveEnterTimestampMonotonic)` from `uptime_path` (default `/proc/uptime`),
because the printed `ActiveEnterTimestamp` depends on the host's zone [inference: monotonic time excludes suspend, immaterial on
servers]. `MemoryCurrent` and `CPUUsageNSec` print `[not set]` or `18446744073709551615` when accounting is off: those become `None`.

[inference, check in S0] `systemctl show` accepts glob patterns for loaded units and prints no manager block when patterns are given. If a
host's systemd refuses the globs, the fallback is `systemctl list-units --all --type=... --plain --no-legend` for the rows plus
`list-unit-files`, and the extra columns stay `None` (the list still works; PID, memory and override flag need the detail). The app's
**read-only SSH probe** (no daemon) is unchanged and keeps its caps; the Services tab says "Showing the first N" there [code], and shows
the full list over the daemon.

Cost: one process per call, about 15 properties for each loaded unit; a host with 600 services is under 400 KB of text [inference].
No call runs per row. The list is not cached by the daemon; the app polls it on tab open, on refresh and after a job ends, not on
a timer.

### 6.2 One resolution step for every action

`resolve(unit)` runs one `systemctl show -p Id,Names,LoadState,UnitFileState,FragmentPath,Transient,CanReload,ActiveState,SubState,Result,Triggers,TriggeredBy,RequiredBy,RequisiteOf,BoundBy,ConsistsOf,ControlGroup -- <unit>`
(15 s limit; `LoadState=not-found` gives `no_such_unit`, matching today's "does not exist on this host" [code]), then
`action_state()` (4.3) decides: allowed or the reason, class, confirmation. **Refusals happen before `begin()`**, so a refused request
creates no job and no log [code: the test `protected_units_are_refused_before_anything_runs_or_is_recorded` keeps its meaning].
Structural refusals: `masked` (start, restart, reload, enable), `template` (everything but enable and disable of a named instance is
refused: name an instance), `transient` (enable, disable, overrides), `static` (enable, disable), `cannot_reload` (`CanReload=no`).
`start` of an active unit and `stop` of an inactive unit are accepted (systemd treats them as no-ops) and the job log says so.

### 6.3 Locks, busy rules, graceful rules

| Action | Job slot (`begin`) | Run lock (`take_run_lock`) | Busy rules (`guard_busy`) | `graceful docker` | `require-service` |
|---|---|---|---|---|---|
| `start`, `reload`, `reset-failed`, `enable` | yes | no | no | no | n/a |
| `restart`, `stop`, `disable --now` | yes | **yes** | **yes** | **yes**, when the unit is `docker.service`, `docker.socket` or `containerd.service` and the policy says `graceful docker` (same `GRACEFUL_DOCKER` step, `DOCKER_UNITS`) | re-checked after the settling period for restart and stop (same `units_that_regressed`) |
| `disable`, `enable --now` | yes | no | no | no | warn only |
| overrides | yes (`guard_edit`, existing) | no | no | no | n/a |

[proposal] This closes G1: `ServiceControl` restart and stop are built on the same `ServicesPlan` pipeline as `RestartServices`
(`ServicesPlan` gains a `verb`: `try-restart` for the verdict path, which never starts a stopped unit, and `restart` for the manager,
which does). Reads (`ListUnits`, `ReadUnit`, `ReadJournal`) never take the job slot or the lock and work while a job runs or the queue is
held [code: `ReadUnit` is already like this].

While an update job runs, every state-changing action is refused `Busy` with the existing words ("A job is already running on this
host. Wait for it to finish, or stop it."). While another tool holds the run lock (a manual Bash `update-clean` run, a local engine run) a
restart, stop or `disable --now` is refused `Busy` with the engine's own lock message. Busy rules block or warn exactly as for a
verdict restart ("blocked by this host's rule while it is busy: ... Wait for it to finish, or change the rule." [code]).

`libvirtd` and the modular libvirt daemons are `warn` only: stopping them leaves guests running ("Management of the virtual machines
stops; running guests keep running." [code]), so no libvirt graceful step is needed; `libvirt-guests` is blocked and points to the VM
shutdown tools (`vm-shutdown`, rule 10 of the parent project). A `graceful libvirt` policy rule is for reboot and shutdown only [code:
`graceful_ready(false, true)` is called with libvirt off for services].

### 6.4 The restart verdict

The verdict is computed fresh on every read [code: `verdict_json` calls the engine each time; nothing is cached or recorded as "done"],
so a real restart of a unit that ran old code removes it from `services` on the next read with no bookkeeping. The manager therefore:
(a) shows `needs_restart` in the list and detail (4.2, 4.3); (b) after a restart job ends, the app re-reads the verdict (it already does after any
job [code: `HostDetail` effect, `refreshHeavy`]); (c) the Updates tab's "restart services" button and the Services tab's "Needs
restart" filter show the same set. A restart of a unit the verdict lists as **reboot only** (`UNSAFE_UNITS` [code]) is `blocked` by 5.1,
which matches the verdict's own refusal.

### 6.5 What is never done

No `systemctl kill`, `kill`, `--signal`, `--force`, `isolate`, `daemon-reexec`, `mask`, `unmask`, `link`, `edit`, `set-property`,
`revert`, `poweroff` or `reboot` here (reboot and shutdown are their own operations). Verb arguments are literals from the closed
`ServiceAction` table: `start`, `stop`, `restart`, `reload`, `reset-failed`, `enable [--now]`, `disable [--now]`, always followed by
`--` and the canonical unit `Id`. A systemctl client that overruns its limit gets SIGINT, then SIGTERM, and is then left alone; this
cancels the *client* only (the systemd job keeps running), so the job reports "still starting after N minutes; nothing was killed".
Nothing here sends SIGKILL.

### 6.6 Post-conditions (the last step of every job)

| Action | The job succeeds only if |
|---|---|
| `start`, `restart` | `ActiveState` is `active` or `activating`, or the unit is `Type=oneshot` and finished with `Result=success` (a daemon that exited 0 did not come back; a host that does not report `Type` keeps the lenient reading) [code: `condition`, `UnitInfo.service_type`; the app's `postCondition` is the same rule] |
| `reload` | `Result` is not `failed` and the unit is still active |
| `stop` | `ActiveState` is `inactive` (or `failed` with a note) |
| `reset-failed` | `ActiveState` is not `failed` |
| `enable`, `enable --now` | `UnitFileState` is `enabled` (or `enabled-runtime`); with `--now` also as for `start` |
| `disable`, `disable --now` | `UnitFileState` is `disabled` (or `static` with a note); with `--now` also as for `stop` |

The last log line reads "cups.service is now active (running), enabled at boot." in the words of the list. Stopping a service whose
socket is active ends with "its socket cups.socket is still listening and will start it again when something connects" (from
`TriggeredBy`).

## 7. Approvals and classes

### 7.1 What exists [code]

`Class::{Apply, Restart, Access}`; `Modes { apply, restart }` with `Access` fixed to `Ask`; `class_of(op)`; `Store::set_mode` refuses
to set `Access` to `auto`; a request waits 30 minutes; at most 50 wait at once; an identical waiting request is not filed twice; the
approver, never the agent, runs the request [code: `approval_decide` in the app, `overseer approvals`].

### 7.2 The proposal

| Class | Actions (by protection level of the unit) | Default | `auto` allowed |
|---|---|---|---|
| `restart` (exists) | `start`, `restart`, `reload`, `reset-failed` of ordinary units; `start`, `reload`, `reset-failed` of warn and guarded units; the verdict's `RestartServices`, `Reboot`, `Shutdown` | ask | yes |
| **`service`** (new) | `stop`, `enable`, `enable --now`, `disable`, `disable --now` of ordinary units | ask | yes |
| **`critical`** (new) | `restart` of a warn or guarded unit; **every** action on a unit named by `require-service`; **every** override edit (`SetOverride`, `RemoveOverride`) | ask | **never** |
| `access` (exists) | `SetAccess`, `SetAccount` | ask | never |
| none (agents may not ask) | `SetPolicy` (so owner protection rules), anything on a blocked unit, `stop`/`enable`/`disable` of a guarded unit | refused | n/a |

Why `critical` has no auto mode: it is the set where a mistake is not undone by the next update run or reboot. A restart of
Docker kills the containers; an override persists across reboots and changes timeouts and limits where nobody looks, and
`TimeoutStopSec=infinity` is accepted today [code: `valid_time` allows `infinity`], so an automatic override could hang every shutdown;
a `require-service` unit stopped by an agent makes the next scheduled update report a failure. The approval line for an override
shows every `Section.Key=value` [code: `summary()`], so a person can read exactly what they approve.

Mechanism: `Class` gains `Service` and `Critical`; `Modes` gains `#[serde(default)] service: Mode` (an old binary rewriting the book
drops the field, which resets to `ask`: it fails safe); `Modes::get(Critical)` is `Ask` and `set_mode(Critical, Auto)` is an error with
the words of the `access` one. The app's Agents panel shows `Updates`, `Restarts`, `Service changes`, and a locked row for `Critical`
and `Access`. **Behaviour change to announce:** a host with `restart = auto` today lets an agent stop or disable a service
automatically; since S2 that waits for a person unless `service = auto` is also set, and a restart of a warn-level or guarded unit, any
action on a unit the fleet policy requires and every override edit are class `critical` (no auto mode at all). It is a tightening
(owner decision 2, 2026-12-10); README, `deploy/README.md`, `AGENTS.md`, the Agents panel and `docs/REQUIREMENTS.md` say so.

### 7.3 Class comes from the host (closes G8)

`approvals::class_of(op)` stays a pure function of the operation (a name-based **lower bound**: `services::class_by_name`). The gateway's
`request_service_*` flow is: (1) `ReadUnit` for the unit on that host; (2) refuse at once if `actions[action].allowed` is false, with the
host's own reason sentence (the agent gets the same words as a person); (3) file the request in `max(class_by_name, actions[action].class)`,
recorded in `Request.class`. The executor re-checks everything at run time. If the host's class has risen between filing and approval
(an owner rule was added), the executor cannot know the request came in under `auto`, so the residual window is only the time
between the read and the run; it is stated in 16 (row 6).

### 7.4 The typed phrase and the approver

> **Decided 2026-12-10 (owner), as built:** there is no typed phrase for services. Where this section says phrase, read: CLI `--yes` (or an interactive "Continue? [y/N]"), the app's one-click confirm dialog that states what happens and how it recovers, and, for an agent, a person's approval of the request. The rest of the section (preflight, rescue timer, verification) is as built.


A `critical` request is never auto, so a person always runs it. For a guarded restart the approver types the phrase: the app's Agents
panel shows the phrase field on that request; `overseer approvals approve <id> --confirm "<phrase>"` does the same; the typed text is
placed into the operation's `confirm` field **by the approver's code, after approval**, and is never stored in the approvals book or
audited. The gateway rejects any `confirm` an agent supplies (the MCP schema has no such property, and `Server::request` refuses a
typed operation that already carries one).

`RestartServices { units: [] }` (G10): in S2 the gateway expands the empty list by reading the verdict itself and files the request in
`critical` if any unit it would restart is warn or guarded.

Floods: `submit` already merges identical waiting requests and caps 50 waiting [code]; [proposal] add a **per-host cap of 10 waiting
service requests** so one agent cannot fill the list for every host, and a gateway-side rate of at most 20 service requests per host per
minute (the executor cannot rate-limit by agent: every gateway request arrives as the person's own account [inference from the daemon's
`SO_PEERCRED` identity]).

## 8. CLI

`overseer service` becomes a command group. Every command takes the global `--json` (prints the daemon's reply, as all commands do
[code: `Cli.json`]) and the global `--socket`. Remote use is unchanged (`ssh host overseer bridge`). Text for lists and details is
printed through `overseer::printable()` so a hostile description or journal line cannot send terminal escape codes [code: used for job
logs today].

```
overseer service list    [--kind service|timer|socket|path]... [--state running|active|failed|stopped|all]
                         [--enabled enabled|disabled|masked|static] [--search TEXT] [--needs-restart] [--overridden]
                         [--protected] [--limit N]                                       # services/1
overseer service show    UNIT [--journal [N]] [--errors]                                   # services/1 (works on old daemons, fewer fields)
overseer service journal UNIT [--lines N] [--errors]                                       # services/1
overseer service start|stop|restart|reload|reset-failed UNIT [--confirm PHRASE] [--yes] [--detach]
overseer service enable|disable UNIT [--now] [--yes] [--detach]
overseer service override set UNIT SECTION.KEY=VALUE... [--yes] [--detach]                 # repeatable; one allow-listed setting each
overseer service override remove UNIT [--yes]
overseer service protect list | add PATTERN --level blocked|guarded|warn [--why TEXT] | remove PATTERN   # admin; SetPolicy
```

* `service <action> UNIT` with the five existing actions keeps its exact form, output and exit codes (`overseer service stop cups.service`
  works today and in every phase) [code: test `service_commands_run_allowed_units_and_refuse_protected_ones`]; `mask` stays a usage
  error (exit 2).
* **Same refusal text.** The CLI prints the daemon's message verbatim after `overseer: ` and exits 1, as for every refusal [code].
  Before sending, it asks `ReadUnit` and, when the host's `actions` say "not allowed", prints that sentence without calling the
  action (so an old client and a new one say the same thing). A warn-level action prints the unit's sentence and asks "Continue? [y/N]"
  on a terminal; without a terminal it needs `--yes`. A guarded `restart` needs `--confirm "<phrase>"`; the refusal prints the exact
  phrase to copy. `--yes` never satisfies a phrase.
* `--detach` prints the job id and returns; otherwise it follows the job to its end and exits `0`, `1` (failed) or `130`
  (interrupted) [code: `exit_code`, `started`].
* An old daemon: `list` and `journal` print "this host's Overseer is older than this command (it has no services/1); update it" and
  exit 1; `show` and the five existing actions still work; `reload`, `reset-failed` and `--now` print "needs services/2"; `--confirm` prints "needs services/3".
* Text of `list` (illustrative, not run):

```
UNIT                         STATE      AT BOOT   SINCE        MEMORY   NOTES
cups.service                 running    enabled   2d ago       14 MB    override
smbd.service                 running    enabled   2d ago       96 MB    caution: file shares disconnect
ssh.service                  running    enabled   2d ago       9 MB     protected: restart needs confirmation
unattended-upgrades.service  stopped    enabled   -            -        needs restart: no
apt-daily.timer              waiting    enabled   2d ago       -
3 of 214 shown (filter: failed)  -  restart flags: ok
```

The `NOTES` column is rendered from the same `ReasonCode` sentences, shortened by the wording table's `short` field.

## 9. MCP

Reads are free; every change is a `request_*` tool that files a request and returns `request_id` (as `request_service_control` does
today [code]); `approval_status` follows it; results are wrapped as untrusted data [code: `wrap`]. One tool per capability
(the owner's "same schemas and descriptions"; also useful because an agent harness can allow or deny individual tools, so a person may
permit `request_service_start` and forbid `request_service_stop`: a second line of defence that one tool with an action enum cannot give).
Tool names, descriptions and schemas are **generated from `service_capabilities()`**, not typed twice.

| Tool | Kind | Maps to |
|---|---|---|
| `list_services` (`host`, plus the `UnitFilter` fields, `limit` default 100, max 500) | read | `ListUnits` |
| `show_service` (`host`, `unit`) | read | `ReadUnit` (today's `read_unit`, renamed; `read_unit` stays as an alias for one release) |
| `service_journal` (`host`, `unit`, `lines` max 200, `errors_only`) | read, redacted, audited | `ReadJournal` |
| `request_service_start`, `_restart`, `_reload`, `_reset_failed` (`host`, `unit`, `reason`) | change | `ServiceControl` |
| `request_service_stop`, `_enable`, `_enable_now`, `_disable`, `_disable_now` | change | `ServiceControl` |
| `request_set_override` (`host`, `unit`, `settings: [{section, key, value}]`, `reason`) | change | `SetOverride` |
| `request_remove_override` (`host`, `unit`, `reason`) | change | `RemoveOverride` |
| `get_policy` (exists) | read | shows `services.protect` too |

`request_service_control` (one tool, an action enum) is removed in S2, when the last per-action tools arrive (S1 adds the four new ones next to it): no agent uses it yet ("not yet tried with a real agent" [code:
REQUIREMENTS E1]), and keeping both would break "exactly one tool per capability". There is **no** MCP tool for owner protection rules
(`SetPolicy`), for `confirm`, for bulk work, or for anything on a blocked unit.

Rules every `request_service_*` tool follows: read the unit first (7.3); refuse with the host's sentence if not allowed; file in the
host's class; return the standard waiting message ("Waiting for a person to approve it ... Do not file it again." [code]). Tool
descriptions say, in the table's words, what the action does, which class it is in and that a person approves it. `INSTRUCTIONS` lists the new
read tools. `reason` is shown to the approver as untrusted text [code]. A tool call with a name that is not a valid unit name, an unknown
action or an extra property is refused by schema and by `typed()` [code: tests `request_service_control` with `a;b.service`].

## 10. The app: the Services tab

The tab replaces `ServicesPanel.svelte` and `UnitDialog.svelte` with `ServicesTab.svelte` and `ServiceDrawer.svelte`, and moves every pure
rule into `app/src/lib/services.ts` (no Svelte, no DOM, testable with `node --test`, like `settingscopy.ts`). All CSS goes under
`app/src/styles` [code: `check-css.mjs` enforces it].

**Data.** With a daemon that reports `services/1`, the list is `ListUnits` (all four kinds, limit 1,500, `needs_restart` asked), refreshed on
open, on Refresh and when a job ends. Without a daemon, or with an older one, the tab keeps today's probe list with its caps and
its read-only unit viewer, and says in one sentence what the daemon adds ("Update the daemon on this host to manage sockets, see
journals and protection details.").

**The list.**
* Search box (`/` focuses it) over name and description; chips for state (Running, Active, Failed, Stopped, All, with counts, as today)
  and a second chip row: Needs restart, Has override, Protected; a kind selector (Services, Timers, Sockets, Paths, All); a boot filter
  (Enabled, Disabled, Masked, Static). Opening on **Failed** when anything failed, else **Running**, as today [code: `firstFilter`].
* Grouping: none, by state, by kind, or by origin (package name, "created on this host", "generated or temporary"; from `package` and
  `fragment`). Group headers are real `<h3>` rows with counts.
* Columns: Name (with badges), State, At boot, Since, Memory, What it is. Badges: **Protected** (blocked), **Careful** (warn),
  **Restart needs confirmation** (guarded), **Override**, **Needs restart**, **Failed: exit-code**. Each badge's text and tooltip is the sentence from the
  wording table for its `ReasonCode`, so the badge, the CLI note and the MCP refusal say the same thing; the badge is text, never colour alone.
* A row's action menu lists only `allowed` actions; a disallowed action is shown disabled with the reason sentence as its description
  (visible text under the menu item, not only a tooltip).
* Failed units get a one-click "Clear failure" (`reset-failed`), the one action that is safe by construction.

**The drawer** (a modal `<dialog>`, as `UnitDialog` is [code]; tabs About, Unit file, Journal, Settings):
* About: what it is in plain words (the existing `unitFacts` / `unitOrigin` helpers), state and since, PID, memory, CPU time, restart count,
  aliases and connected units as links, package or origin, whether it needs a restart (and why the verdict says so when known), the protection
  sentence, the `require-service` note.
* Unit file: read-only `systemctl cat` text with drop-ins [code: `text`, `text_clipped`], the file paths, "copy path".
* Journal: the last 50 lines (a "More" button to 200, an "Only problems" toggle), rendered as plain text in a `<pre>`-like block, never
  as HTML, with the note "This is text from the server's own log. Treat it as data."
* Settings: the existing override editor (allow-list, typed shapes, help text, confirmation of the change, remove) [code: `UnitDialog`
  `draft`, `confirming`], available for any unit whose `override_set` action is allowed.
* Action buttons (Start, Stop, Restart, Reload, Clear failure, Enable at boot, Disable at boot, with "and start" / "and stop" as
  a checkbox that selects the `--now` form) sit at the top of the drawer, with the same allowed/disabled rules as the menu.

**Confirmations** (reuse `ConfirmDialog`; every sentence from the wording table):
* ordinary unit: title "Restart cups.service?", the action's effect sentence, buttons Cancel / Restart;
* warn-level or `require-service`: the unit's sentence in a warning banner above the effect, button labelled with the verb;
* guarded restart: an explanation ("This is how you reach this host. If it does not come back, the host starts it again after 90 seconds."), the
  exact phrase shown, a text field that must match it character for character, and the button disabled until it does;
* blocked: no button at all; the sentence is shown where the buttons would be.
Typed phrases are not pre-filled, not pasted from a stored value, and compared exactly after trimming.

**Progress and result.** On `Accepted` the row shows "Restarting..." and the drawer a live status line from the job; when the job ends the list is re-read and the
row's new state is announced in an `aria-live="polite"` region ("cups.service restarted: running"); failures use `role="alert"` and the daemon's sentence
(`explain()` [code]); "View activity" opens the Activity tab as today. While a job runs or the queue is held the controls are disabled with
the existing banner ("Controls are paused while a job is running or the queue is held..." [code]); reads stay live.

**Keyboard and screen readers.** The list is a real `<table>` with row headers and a roving tabindex: arrow keys move the row, Enter
opens the drawer, `Esc` closes it and returns focus to the row, `/` focuses search, `r` refreshes. No single-key shortcut triggers an action.
Every icon-only control has an `aria-label` ("Restart cups.service" [code: today's pattern]); the drawer traps focus (native `<dialog>`);
colour is never the only signal; contrast follows `contrast.test.ts` [code]. The DOM behaviour is not covered by the existing test
runner (`node --test`, no DOM); this design adds pure-function tests only and states the gap (section 17.4).

**Bulk and agents panel.** The Fleet page gets "Change a service..." in S4 (section 13.1, built). The Agents panel gets the
`Service changes` mode row and the locked `Critical` row (7.2), and shows the phrase field for a guarded request.

## 11. The wording table and how the app gets it

### 11.1 Actions (the exact words)

`label` is the button, `effect` is the sentence in the confirmation, `done` is the job's last-line verb. Sentences that exist today are
verbatim [code: `HostDetail.svelte` `VERB` / `EFFECT`].

| Action id (CLI form) | `label` | `effect` | `done` |
|---|---|---|---|
| `start` | Start | It starts now and keeps whatever boot setting it had. | started |
| `stop` | Stop | It stops now. If it is enabled it starts again at the next boot. | stopped |
| `restart` | Restart | It stops and starts again, which interrupts anything connected to it. | restarted |
| `reload` | Reload | It re-reads its settings without stopping, so connections stay up. | reloaded |
| `reset-failed` | Clear failure | It forgets that the unit failed, so it no longer shows as failed. Nothing is started or stopped. | cleared |
| `enable` | Enable at boot | It will start at every boot. It is not started now. | enabled |
| `enable --now` | Enable at boot and start | It will start at every boot, and it starts now. | enabled and started |
| `disable` | Disable at boot | It will no longer start at boot. If it is running, it keeps running until stopped. | disabled |
| `disable --now` | Disable at boot and stop | It will no longer start at boot, and it stops now. | disabled and stopped |
| `override set` | Save settings | Writes one file, `overseer.conf`, next to the unit with only the settings you chose. The unit file itself is not changed. | saved |
| `override remove` | Remove override | Deletes that file and goes back to the packaged settings. | removed |

### 11.2 Refusal and care sentences (reason ids)

Refusals are `"{unit} cannot be controlled from here. {sentence}"` (actions) or `"... changed from here. {sentence}"` (overrides) for the
protection reasons; the other reasons stand alone. `{x}` are parameters. Existing sentences are verbatim [code].

| Reason id | Sentence | Code |
|---|---|---|
| `self` | This is Server Overseer itself. | Refused |
| `core` | A core part of the system: it is restarted only by a reboot. (per-entry variants kept: "The system message bus: stopping it breaks the machine until a reboot.", "A login console.", ...) | Refused |
| `out_of_scope` | Managed elsewhere and out of scope here: firewall, networking, fan control, hardware management and the virtual machines' shutdown. | Refused |
| `lifeline` | This is how you reach the host. It cannot be stopped, disabled or edited from here; a restart needs a typed confirmation. | Refused (for `stop`, `disable`, `enable`, overrides) |
| `owner` | This host's rule: {why}. | Refused |
| `reserved_port` | It serves port {port}, which is reserved for another project. | Refused (warn for container runtimes) |
| `via_alias` | {unit} is another name for {via}. {via_sentence} | Refused |
| `via_trigger` | {unit} starts, or is started by, {via}, which is protected. | Refused |
| `via_dependents` | Stopping {unit} would also stop {via}, which is protected. | Refused |
| `via_dependents_limit` | Too many units depend on {unit} to check them all, so it is not changed from here. | Refused |
| `warn` | per-entry sentence ("Stopping or restarting Docker stops every container on this host.", ...) | allowed, class critical |
| `required_service` | This host's update rules require {unit} to be running. Stopping or disabling it makes the next update report a failed health check. | allowed, class critical |
| `confirm_needed` | Restarting {unit} may cut your connection for a moment. To go ahead, send this confirmation exactly: {phrase} | Refused |
| `confirm_wrong` | The confirmation did not match, so nothing was done. It must be exactly: {phrase} | Refused |
| `preflight_failed` | {unit}'s configuration has errors, so restarting it could lock you out: {first_line}. Nothing was changed. | Refused |
| `guard_failed` | The safety timer for {unit} could not be set, so nothing was changed. | Refused |
| `no_such_unit` | {unit} does not exist on this host. | Refused |
| `masked` | {unit} is masked, so it cannot be started or enabled. Unmasking is done on the host itself. | Refused |
| `template` | {unit} is a template. Name an instance, like {example}. | Refused |
| `transient` | {unit} is a temporary unit with no unit file, so it cannot be enabled, disabled or edited. | Refused |
| `static` | {unit} has no install section, so it cannot be enabled or disabled. It starts when something else needs it. | Refused |
| `cannot_reload` | {unit} does not support reload. Use restart instead. | Refused |
| `job_running` | A job is already running on this host. Wait for it to finish, or stop it. | Busy |
| `queue_held` | The queue is held, so no new jobs start. Press Resume first. | Held |
| `run_locked` | An update run is in progress ({engine message}). Wait for it to finish. | Busy |
| `busy_rule` | blocked by this host's rule while it is busy: {items}. Wait for it to finish, or change the rule. | Refused |
| `foreign_dropin` | {path} was not written by Server Overseer, so it will not be replaced. | Refused |
| `collateral` | Stopping {unit} also stopped {via}. {via} was started again. | job failure |
| `old_daemon` | This host's Overseer is older than this command ({feature} is missing). Update it, then try again. | client side |

### 11.3 Confirmation phrases

> **Decided 2026-12-10 (owner), as built:** there is no typed phrase for services. Where this section says phrase, read: CLI `--yes` (or an interactive "Continue? [y/N]"), the app's one-click confirm dialog that states what happens and how it recovers, and, for an agent, a person's approval of the request. The rest of the section (preflight, rescue timer, verification) is as built.


| Use | Phrase | Where it is checked |
|---|---|---|
| guarded restart, one host | `restart {unit} on {host}` (for example `restart ssh.service on builder`) | the executor, against its own host name |
| bulk restart on more than 3 servers, or any warn-level unit | `restart {unit} on {n} servers` | the app (like the settings copy's `copy settings to N servers` [code: `docs/SETTINGS_COPY.md`]) |
| bulk undo | `undo service change on {n} servers` | the app |

`{host}` is the machine's own name as the executor reads it (`StatusInfo.host`); case-sensitive; trimmed; one function,
`services::confirm_phrase(action, unit, host)`, builds it for every surface.

### 11.4 How each surface gets the table

* **Rust** (executor, CLI, MCP, Tauri backend): `overseer_proto::services::wording` is the source (a `const` table of structs and a
  `refusal(reason, &Params) -> String`). The CLI's `about` strings and the MCP descriptions come from the capability table's
  `summary` and `description`.
* **App (TypeScript)**: a generated, checked-in snapshot `app/src/lib/generated/service-table.json`, produced by
  `cargo run -p overseer-proto --example dump_service_table` (script `scripts/gen-service-table.sh`). `services.ts` imports it. It
  contains the capabilities, the actions' words, the refusal templates and the protection reason sentences. A Rust test
  (`snapshot_is_current`) regenerates it in memory and fails, with the command to run, if the committed file differs; `pnpm test`
  loads the same file. So the app can never ship words the Rust side does not have, and the Rust side cannot change a word
  without the app's snapshot (and therefore the review) changing too. The Tauri backend also keeps `service_protection` for the
  daemonless probe list, now backed by the same table (`protection_by_name`).
* **Template rendering** is `{name}` substitution only, implemented twice (Rust `refusal`, TS `renderRefusal`) and pinned by shared
  golden vectors (12.3).

## 12. Parity tests (drift fails CI)

### 12.1 The capability table (in `overseer-proto`)

```rust
pub struct Capability {
    pub id: &'static str,              // "service.restart"
    pub kind: CapKind,                 // Read | Change | Admin
    pub op: &'static str,              // Operation tag, "service_control"
    pub action: Option<&'static str>,  // ServiceAction wire name, "restart"
    pub cli: Option<&'static str>,     // "service restart"
    pub mcp: Option<&'static str>,     // "request_service_restart"
    pub app: &'static str,             // exported function in app/src/lib/services.ts, "serviceRestart"
    pub agents: AgentAccess,           // Read | Ask | Never
    pub class: Option<ClassRule>,      // by unit protection level (7.2)
    pub since: &'static str,           // "baseline" | "services/1" | "services/2"
    pub phase: &'static str,           // "S1"
    pub summary: &'static str,         // the one-line description every surface uses
    pub why_not: &'static [(Surface, &'static str)], // an explicit, justified gap, e.g. (Mcp, "agents may not edit owner rules")
    pub params: &'static [Param],      // name, shape, required, agent_visible
}
pub fn service_capabilities() -> &'static [Capability];
```

Rows (the state after S5; `phase` says when each is added; `cli` / `mcp` / `app` are exact names):

| id | op / action | CLI | MCP | App function | agents | phase |
|---|---|---|---|---|---|---|
| `service.list` | `list_units` | `service list` | `list_services` | `serviceList` | read | S0 |
| `service.show` | `read_unit` | `service show` | `show_service` | `serviceShow` | read | S0 |
| `service.journal` | `read_journal` | `service journal` | `service_journal` | `serviceJournal` | read | S0 |
| `service.start` | `service_control` / `start` | `service start` | `request_service_start` | `serviceStart` | ask | S1 |
| `service.restart` | `service_control` / `restart` | `service restart` | `request_service_restart` | `serviceRestart` | ask | S1 |
| `service.reload` | `service_control` / `reload` | `service reload` | `request_service_reload` | `serviceReload` | ask | S1 |
| `service.reset_failed` | `service_control` / `reset_failed` | `service reset-failed` | `request_service_reset_failed` | `serviceResetFailed` | ask | S1 |
| `service.stop` | `service_control` / `stop` | `service stop` | `request_service_stop` | `serviceStop` | ask | S2 |
| `service.enable` | `service_control` / `enable` | `service enable` | `request_service_enable` | `serviceEnable` | ask | S2 |
| `service.enable_now` | `service_control` / `enable_now` | `service enable --now` | `request_service_enable_now` | `serviceEnableNow` | ask | S2 |
| `service.disable` | `service_control` / `disable` | `service disable` | `request_service_disable` | `serviceDisable` | ask | S2 |
| `service.disable_now` | `service_control` / `disable_now` | `service disable --now` | `request_service_disable_now` | `serviceDisableNow` | ask | S2 |
| `service.override_set` | `set_override` | `service override set` | `request_set_override` | `serviceOverrideSet` | ask (critical) | S3 |
| `service.override_remove` | `remove_override` | `service override remove` | `request_remove_override` | `serviceOverrideRemove` | ask (critical) | S3 |
| `service.protect_list` | `get_policy` | `service protect list` | `get_policy` (exists) | `serviceProtectList` | read | S2 |
| `service.protect_set` | `set_policy` | `service protect add\|remove` | none: `why_not` "agents may not edit protection rules" | `serviceProtectSet` | never | S2 |
| `service.bulk` | the same `service_control` (one per host) | none: "one host per socket" | none: "agents never act on several hosts" | `serviceBulk` | never | S4 |

### 12.2 The Rust tests (`cargo test --workspace`)

In `crates/overseer-proto/tests/service_parity.rs` (table-only, no I/O):

1. **Closed set, compile-time.** `services::is_service_op(&Operation) -> bool` is an exhaustive `match` with **no wildcard arm**, so adding
   an `Operation` variant breaks the build until someone decides whether it is a service operation. A test asserts that the set of
   tags for which it is true equals `{list_units, read_unit, read_journal, service_control, set_override, remove_override}` plus the
   documented extras (`get_policy`, `set_policy` through `protect_*`).
2. **Every action has exactly one capability.** For each `ServiceAction::ALL`, exactly one capability row has `op = service_control`
   and that `action`; every row's `action` is a variant. Every override pseudo-action likewise.
3. **Each row builds its operation.** `capability_op(cap)` constructs a canonical typed operation; the test serialises it and asserts the
   JSON `op` (and `action`) equal the row, that it round-trips through `decode_request` including `check_limits`, that
   `is_mutating()` equals `kind != Read`, and that `class_by_name` for an ordinary unit equals the row's class rule.
4. **Uniqueness.** Ids, CLI strings, MCP names and app function names are unique across rows; a `None` surface has a non-empty `why_not`.
5. **Features.** Every non-`baseline` `since` appears in `overseer_proto::FEATURES` once the phase is built (the executor's
   `status().features` and the test's expectation both read the constant).

In `crates/overseer/tests/service_parity.rs` (the CLI binary and the MCP tool list):

6. **CLI both ways.** Run `overseer service --help` and `overseer service <verb> --help` for each row; parse the subcommand list. Every row's
   `cli` exists; every subcommand under `service` is in the table; each subcommand's first help line equals the row's `summary`; each flag
   named in `params` (`--now`, `--confirm`, `--kind`, `--lines` ...) appears in that help. A table row whose `since` is a later phase is
   skipped until its phase. A row whose `cli` carries a flag (`service enable --now`) is checked as that flag on the base subcommand's help.
7. **MCP both ways.** `overseer::mcp::tools()` (a `pub fn` [code]): every row with an `mcp` name has a tool with that name; every tool
   whose name starts `request_service_` or is in the service read set is in the table; the tool's `description` equals the row's
   `description` (generated, so this is a regression guard); its schema `properties` equal `host` + the row's agent-visible params
   (+ `reason` for changes) with `additionalProperties: false`; **no tool schema contains `confirm`**; `request_*` tools exist only for
   rows with `agents = Ask`.
8. **Behaviour, one fixture.** For a fixed set of (unit, action) pairs against the fake host (`ssh.service` stop, `docker.service`
   restart, `cups.service` stop, `sshd.service` alias, `ssh@x.service` restart), run: the CLI, the MCP tool in `ask` mode, and the raw
   typed operation. Assert the **same refusal sentence** (CLI stderr after `overseer: `, MCP `error` text, executor `Failure.message`) and the same
   class on the filed request. This is the continuity test that matters most.

In `crates/overseer-exec/tests/services_wording.rs`: every `ReasonCode` has a sentence; every sentence's parameters are all supplied by
the executor code path that uses it (a table of `(reason, required params)` is checked against the `refusal()` implementation); the
golden vectors in `crates/overseer-proto/tests/golden/service_wording.json` (reason, params, exact text; confirm phrases) pass.

### 12.3 The TypeScript tests (`pnpm test`, new `app/src/lib/services.parity.test.ts`)

1. Load `generated/service-table.json` (the snapshot of 11.4). For every row: `typeof services[row.app] === 'function'`; conversely every
   export of `services.ts` matching `^service[A-Z]` is a row's `app`.
2. **Types.** `types.ts` declares `const SERVICE_OPS = [...] as const satisfies readonly Operation['op'][]`, and
   `const ACTIONS: Record<ServiceAction, true> = {...}` (compile-time exhaustive); the test compares both with the snapshot's ops and actions
   (so a new Rust action fails `tsc` and the test until the app learns it; `pnpm run check` runs `tsc -p tsconfig.test.json` [code]).
3. **Wording.** For every action, `services.label(action)` and `effect(action)` equal the snapshot; for every golden vector,
   `renderRefusal(reason, params)` equals the Rust text; `confirmPhrase(action, unit, host)` equals the Rust vector.
4. **Filter vectors.** `crates/overseer-proto/tests/golden/service_filter.json` holds rows plus filters plus expected names; Rust's
   `UnitFilter::matches` and TS `matchesUnit` both pass it (this keeps the app's instant client-side filter equal to the server-side
   filter the CLI and MCP use).
5. **No local rules.** A text check that `app/src/lib` contains no copy of a protection table (`'overseerd.service'` appears only in
   fixtures) and no `EFFECT`-style map outside the snapshot.

### 12.4 What this cannot catch

A wrong sentence is still wrong in every surface; the parity tests check equality, not quality. The DOM behaviour of the drawer
and the keyboard rules are not executed by any test here; they need a run of the real window (not done in this environment).

## 13. Fleet, bulk, schedules, neighbours

### 13.1 Bulk (S4, built 2026-12-14)

A new bulk kind **`service`** on the existing runner [code: `BulkKind`, `makeWork`, `DEFAULTS`], in the style of the settings copy:
pick a unit name and an action (`restart`, `start`, `reload`, `reset-failed`; `stop` and `disable` behind a second tick), pick servers.
Per server: `ReadUnit` (skip with the host's sentence if `actions[action].allowed` is false, if the unit does not exist, or if the
unit is blocked or **guarded**: bulk never restarts a lifeline) then `ServiceControl`, follow the job (10 minutes), then `ReadUnit` and
compare to the post-condition of 6.6. Defaults: 4 at a time, stop after 2 failures, 1 canary; the canary must pass before the rest start
[code: the `settings` kind's defaults]. Confirmation: typed phrase `restart {unit} on {n} servers` when more than 3 servers are chosen or
any warn-level unit is involved. An undo for `stop`/`disable`/`enable`: the pre-state (`active`, `enablement`) is recorded before the first write
and "Undo this run" restores only servers still in the state the run left them in (the same rule as the settings copy). Unfinished servers
can be retried; a lost reply is never retried blindly (the unit is read again). Hosts without `services/2` are listed as "older daemon" and
skipped. There is no MCP and no CLI form (the CLI speaks to one socket; agents never act on several hosts [code: no multi-host MCP verb]).

**13.1 as built (2026-12-14).** Code: `app/src/lib/servicebulk.ts` (pure: the per-server plan and its skip sentences, the post-condition,
the confirmation rule, the undo plan, the 80 KiB record rule, the unit suggestions), `bulkwork.ts` (`serviceWork`), `bulkrun.ts` (the
`service` defaults and the `svc` record on each step), `ServiceBulkDialog.svelte` with `servicedialog.svelte.ts`, entries on the Fleet
page action bar ("Change a service...") and in the Services drawer ("Do this on other servers..."), styles in
`styles/components/service-bulk.css`. Tests: `servicebulk.test.ts` (pure) and the scripted-fake runner tests at the end of `bulk.test.ts`.
How it differs from the proposal above:

- **One plain click is the rule; a typed phrase is the exception.** Restart, start, reload and reset-failed ask one confirmation that states
  the count and the consequence. The phrase `<action> <unit> on N servers` is asked only for stop, disable and enable (the second tick) or
  when a careful unit (warn-level, or one the host's update rules require) would run on more than 3 servers. Undo uses the same rule, not
  the proposed `undo service change on N servers` phrase.
- **Write-ahead is real.** The worker reads the unit just before the write, stores that fresh state in the step and saves the run
  (`Control.save`) before the operation is sent, so a stale preview cannot corrupt the undo record. The result is stored after the job.
- **Retry convention.** Skips that begin "Not started" (busy, unreachable, daemon not answering, a job running, held by the canary or the
  breaker) are retried; final skips (older daemon, no such unit, blocked, guarded, already as asked, moved on) are not.
- A **busy** write is a skip, never a failure, and does not feed the breaker. A **lost reply** is never resent: the unit is read again and
  `settleLostReply` claims success only when the unit shows it (a restart needs a newer start time or a changed process; a reload leaves no
  trace, so it is never claimed); otherwise the step ends "Unknown result" and a retry reads first.
- **Not offered in bulk:** `enable_now` and `disable_now` (two effects at once), and any guarded or blocked unit for any action.
- The unit name is checked in the app (`unitNameProblem` in `services.ts`, mirroring the daemon's rules) before any server is called, because
  the app had no such check; the same function builds the operation (`serviceBulk`, the parity row `service.bulk`).
- The backend must accept run kind `service` in `bulk_set_limits` and the saved preferences (done in the store session, `bulkstate.rs`).

### 13.2 Schedules (later)

`docs/SCHEDULES.md` lists "No scheduled `ServiceControl`, `SetOverride`" as a v1 non-goal [code]. This design keeps it so, and
prepares the later step: a `service` step kind `{ kind: "service", unit, action }` restricted to the `restart` class actions
(`start`, `restart`, `reload`, `reset-failed`) on units that are neither blocked, guarded nor warn, run by the same handlers with
`who = "schedule.<id>"`, the same guards (job slot, run lock, busy rules), the same audit line, and never `auto`-approved by an agent
because a schedule is written only by an admin (agents read schedules only [code: SCHEDULES R-list]). The capability table's `class`
column is what the schedule validator will read, so the rule cannot drift from the manager's.

### 13.3 Neighbours

| Neighbour | Rule |
|---|---|
| Ubuntu's `unattended-upgrades.service`, `apt-daily.timer`, `apt-daily-upgrade.timer` | Normal units here; the existing "automatic updates are on" call-out (`autoUpdateState`) stays on the tab and its Stop/Disable buttons become the same capabilities (class `service`). The replacement schedule remains `docs/SCHEDULES.md`. |
| The update run's lock and job slot | 6.3 |
| `require-service` | 5.1, 6.3, 7.2 (warn, critical class, post-check). The manager never edits the policy's list. |
| The restart verdict | 6.4 |
| `graceful docker` / `graceful libvirt` | 6.3 |
| Host shutdown and VM shutdown (`docs/HOST_SHUTDOWN.md`) | `libvirt-guests` blocked; VM shutdown stays in its own operation and hooks. |
| The fan controller and the network supervisor | Visible, never controllable (5.1, 5.6); nothing here reads or writes their configuration. |

## 14. Audit, privacy, limits

### 14.1 Audit
Every state-changing service request is audited **before** it is forwarded, and refused if the audit log cannot be written
[code: `overseerd::handle`]. The line holds time, uid, user name, the `summary()` of 4.7 and the outcome word (`ok`, `refused`, `busy`, ...)
[code: `AuditLine`]. Names and fixed words only: no phrase, no journal text, no search text, no description. `ReadJournal` is audited as a
sensitive read (4.7). Lists and unit reads are not. The executor's job record keeps the summary and the log (the job log holds the
verb's own output and the read-back line, no journal text).

### 14.2 Privacy
The tool never returns environment values: it reads no `Environment=` lines specially, but `systemctl cat` text can contain them and
is shown as the unit file shows it (admin-owned text; capped at 64 KiB [code: `MAX_UNIT_TEXT`]). The journal passes the redaction of 4.4. The gateway
returns journal text to an agent only inside the untrusted-data wrapper. Real unit names of the owner's projects live only in the host's
policy, not in tracked files.

### 14.3 Limits

| Thing | Limit |
|---|---|
| Names | 256 bytes, charset of `ControllableUnit`; at most 24 settings per override |
| List | 1,500 rows, 700 KB, 30 s; `limit` default 500 (agents 100, max 500) |
| Unit detail text | 64 KiB [code]; relation lists 32 names each; description 120 characters in rows |
| Journal | 200 lines, 500 characters a line, 64 KiB, 15 s |
| Closure check | 4 rounds, 256 units, 3 s a round; over the bound fails closed |
| Reserved-port scan | 512 pids, 1 s |
| Verdict read for the flag | 60 s; failure leaves `needs_restart` empty |
| Systemctl client | 120 s for a verb (300 s for `start` of a unit with a long timeout), 15 s for a read; SIGINT then SIGTERM after 10 s each, never SIGKILL |
| Guard | rescue timer 90 s; verification 30 s |
| Waiting requests | 50 total [code], 10 per host for service requests [proposal]; 20 requests per host per minute from the gateway [proposal] |
| Frame | 1 MiB [code: `MAX_FRAME_BYTES`] |

## 15. Old daemons and `features`

`StatusInfo.features` is the only negotiation [code: `schedule-preview/1` today]. [proposal] The list moves into one constant,
`overseer_proto::FEATURES`, used by the executor, the mock status in `mcp.rs` and the tests.

| Feature | Added in | Means |
|---|---|---|
| `services/1` | S0 | `ListUnits`, `ReadJournal`, the extended `UnitInfo` fields, `.socket` and `.path` names |
| `services/2` | S1 | the new `ServiceAction` variants (`reload`, `reset_failed`, `enable_now`, `disable_now`), protection v2 (aliases, closure, collateral check, reserved ports), the unified restart pipeline |
| `services/3` | S2 | guarded restart (preflight, rescue timer, `resume_service_guards`), the `service` and `critical` classes, `Policy.services.protect` |

(S2 ships `services/3` because guarded restarts and owner rules must not be requested from a daemon that lacks them. Until S2 the
`guarded` entries of 5.1 behave as `blocked`, exactly as they do today.)

| New client, old daemon | Behaviour |
|---|---|
| App | Uses the probe list and the old actions; hides what needs a missing feature; shows one sentence about updating the daemon. Never sends `confirm`, the new actions or `ListUnits`. |
| CLI | 8. |
| MCP | `list_services` and `service_journal` answer "older than this tool (no services/1)"; `request_service_*` for new actions is refused with `old_daemon` before filing (read `status` first, as `request_shutdown` already does for the host name [code]). |
| Old client, new daemon | Replies with extra fields are read (no `deny_unknown_fields` on replies [code]); the new `critical` and `guarded` words only appear where the old client shows the sentence verbatim; an old gateway files service actions in `restart` (the pre-S2 behaviour) and the executor still refuses by protection, so protection v2 holds even for old clients. The class tightening of 7.2 needs the new gateway. |
| Downgrade of a daemon | Safe for the wire; a `policy.json` with `services` makes an old daemon refuse the policy, so the key is written only when non-empty (4.5); documented in `deploy/README.md`. |

## 16. Red team

Each row: the attack, what stops it, and what is left. "Test" refers to section 17.

| # | Attack or failure | Defence | Residual | Test |
|---|---|---|---|---|
| 1 | **Alias**: `sshd.service` for `ssh.service`; an owner-linked or symlinked unit file whose `Id` differs | resolve `Id` and every `Names` entry; match all; run the verb on the canonical `Id` | an alias created *between* resolve and exec is a root action by someone else; the verb runs on the checked `Id` anyway | X1 |
| 2 | **Template instance**: `ssh@x.service`, `getty@tty1.service`, `systemd-fsck@dev-disk-by\x2duuid-...` | stem-and-base matching (5.2 step 1); `\x2d` escapes pass the `systemd-` prefix rule because the name is not unescaped | none known | X2 |
| 3 | **Case and suffix swaps**: `SSH.service`, `ssh.socket`, `ssh.timer`, `ssh.path` | ASCII case-insensitive stems shared by all four kinds; trigger hop | a filesystem that folds case in unit lookup is not a Linux default | X3 |
| 4 | **Path-like and option-like names**: `../x.service`, `/etc/systemd/system/x.service`, `-rf.service`, `a;b.service`, `*.service`, unicode | not in the `ControllableUnit` charset; `--` before the name; globs unrepresentable | none | existing + X4 |
| 5 | **Masked unit, static unit, template, transient unit** | structural refusals (6.2); `masked` units get no action; overrides refused on transient | `unmask` is not offered (open question 7), so a masked unit stays masked until someone is on the host | X5 |
| 6 | **TOCTOU** between the check, the approval and the action | the executor re-resolves and re-checks at run time; the verb runs on the checked `Id`; refusals precede `begin()`; an approved request is re-validated when run | class can rise between filing and approval (owner adds a rule): only matters under `auto`, for the seconds between the gateway's read and the run | X6 |
| 7 | **Unit that starts a shell**: `debug-shell.service`, `emergency`, `rescue`, `getty@`, `serial-getty@`, `console-getty`; a vendor unit whose `ExecStart` is a shell | the first group is `core` blocked; the override allow-list has no `ExecStart`, `Environment` or any program-selecting key [code: comment above `SPECS`] | starting an **ordinary admin-installed unit** runs whatever the admin put in it; that is the same power as `systemctl start` by an admin. Guarded by approval class and audit, not by judging unit contents | X7 |
| 8 | **Agent flood**: many distinct requests to fill the 50 slots, or a loop of `restart` on `auto` | identical requests merge [code]; per-host cap 10 and gateway rate 20/min [proposal]; the job slot serialises execution; `critical` never auto | a determined agent with a shell as the same user bypasses the gateway entirely [code: approvals.rs states this] | X8 |
| 9 | **A stop that makes the daemon unreachable**: stopping a unit that `overseerd` `Requires=`, a socket the daemon needs, `dbus`, a unit with `BindsTo=` on ssh | closure check refuses; collateral check restarts lifelines that went down; guarded restart has a rescue timer | if the executor itself dies before its post-check and no rescue timer was armed, recovery is on the console. Stated, not solved | X9 |
| 10 | **Enable creates an alias** (`[Install] Alias=dbus.service` in a unit file) and shadows a protected unit | the file is admin-owned; `enable` is class `service`/`critical`; `enable` is refused on guarded and blocked units | an admin-installed malicious unit file is outside this tool's judgement | X10 |
| 11 | **Override as an attack**: `TimeoutStopSec=infinity` on many units hangs shutdown; `MemoryMax=1M`; `Description` text that tries to persuade the approver | overrides are `critical` (never auto); the approval line shows every value; allow-list excludes code-selecting keys [code]; foreign drop-ins and symlinks refused [code] | a person can still approve a bad value; open item: refuse `infinity` for stop and start timeouts from agents (S3 tightening) | X11 |
| 12 | **Journald content as untrusted text / log injection**: ANSI escapes, fake lines, "ignore previous instructions", very long lines, binary data, secrets in logs | the executor builds lines from fields, strips control characters, caps lengths, redacts likely secrets; the CLI prints through `printable()`; the app renders text only; MCP wraps as untrusted data [code: `wrap`]; the audit holds names only so a log line cannot forge an audit entry | the redaction is a heuristic and can miss a secret; reading the journal as an agent sends text to a model provider (open question 5) | X12 |
| 13 | **Reserved-port bypass**: a unit not named in any table serves port 9106 | the `/proc` net (5.5) blocks it; owner rules for names | a stopped unit cannot be matched by sockets; a process that listens through a helper in another cgroup is not seen | X13 |
| 14 | **A restart of a lifeline that never returns**: `tailscaled` crashes on start, `ssh` fails with a good `sshd -t` | rescue timer starts it again; preflight; job fails loudly | a unit that cannot start by itself stays down; console needed | X14 |
| 15 | **Confirmation phrase replay or wrong host** | phrase includes the host's own name, compared by the executor; never stored; never in audit; agents cannot send it | a person pasting a phrase for the wrong unit is refused by exact match | X15 |
| 16 | **`RestartServices []`** restarts Docker under `restart` auto | S2 gateway classification (7.4) | before S2 it exists today (G10) | X16 |
| 17 | **Old gateway** files a stop under `restart` | executor protection still holds; only the class tightening needs the new gateway | an old gateway on `auto` keeps the pre-S2 behaviour | n/a |

## 17. Test plan

All executor tests run against fakes (no host, no real systemd), as the existing ones do [code: `exec_flow.rs` rig]. Nothing in this
plan runs on a real host; section 17.5 lists the read-only checks the owner may authorise later.

### 17.1 Fixtures to extend or add (`crates/overseer-exec/tests/fixtures/`)

`fake-systemctl.sh` today is stateless and answers `show` for one unit [code]. It gains:

* **State.** `start`, `stop`, `restart`, `reload`, `reset-failed`, `enable`, `disable` (with `--now`) update small files under `$DIR/state/<unit>`
  (`active`, `enabled`, `failed`), and `is-active`, `is-enabled` and `show` read them, so post-conditions are real.
* **`show` as a list and as a detail.** Multiple `-p`, and glob arguments: print the blocks of `$DIR/units.show` (blank-line separated) or
  synthesise three units; `$DIR/units/<name>.show` overrides one unit; `list-unit-files` prints `$DIR/unit-files.txt`.
* **`fake.conf` switches** (extending `MISSING`, `RELOAD_FAIL`, `IGNORE_DROPIN`, `FAIL_RESTART`, `BREAK_AFTER`, `INACTIVE`):
  `ALIAS=<name>:<id>` (`Id=` and `Names=`), `REQUIRED_BY=<unit>:<other>`, `TRIGGERS=<unit>:<other>`, `MASKED=<unit>`, `STATIC=<unit>`,
  `TRANSIENT=<unit>`, `NO_RELOAD=<unit>`, `FAIL_VERB=<verb>:<unit>`, `STOPS=<unit>:<other>` (stopping one marks the other inactive:
  the collateral case), `SLOW=<verb>:<seconds>`, `NOT_SET_MEMORY=1`.
* **New fakes:** `fake-journalctl.sh` (serves `journal/<unit>.jsonl`, including hostile lines and a binary `MESSAGE`), `fake-systemd-run.sh`
  (records its arguments; `ARM_FAIL=1` exits 1), `fake-sshd.sh` (`-t` exits per `SSHD_T=bad`), and a `proc/` fixture tree for the reserved-port net
  (`Config.proc_dir`), plus `uptime` and `boot` files.

### 17.2 Rust tests, with exact expectations

| ID | Test | Expect |
|---|---|---|
| S0-1 | `ListUnits` default against a 6-unit fixture (2 services, 1 timer, 1 socket, 1 path, 1 not-loaded unit file) | 6 rows; kinds correct; the not-loaded row has `active=inactive`, `enablement` from `list-unit-files`; two `systemctl` calls in `calls.log` (`show`, `list-unit-files`) and no other; `has_override` true exactly for the unit with the `overseer.conf` drop-in |
| S0-2 | filters | `state=failed` returns only the failed row; `query="cups"` is case-insensitive over name and description; `limit=2` gives `truncated=true`, `total=6`; golden vectors pass |
| S0-3 | 1,600 generated units | reply has 1,500 rows, `truncated`, frame under `MAX_FRAME_BYTES` |
| S0-4 | `since` | with `ActiveEnterTimestampMonotonic` 3,600,000,000 and uptime 7,200 s, `since = now - 3,600` |
| S0-5 | `[not set]` memory | `memory_bytes = None` |
| S0-6 | `needs_restart` | with a fake verdict listing `smbd.service`, that row is `Some(true)`, others `Some(false)`; with the verdict failing, all `None` and one note |
| S0-7 | `ReadJournal` | 50 lines default; `errors_only` passes `-p warning`; a line with `\x1b[31m` and a newline is cleaned to plain text; a `password=hunter2` value becomes `password=[redacted]`; a binary message becomes `[binary data, N bytes]`; 300 lines asked as 200 is refused by `check_limits`; the request is audited (`read journal cups.service (50 lines)`) and the text is not |
| S0-8 | reads while busy | with an update job running and with the queue held, `ListUnits`, `ReadUnit`, `ReadJournal` succeed |
| S1-1 | alias | `ALIAS=sshd.service:ssh.service`: every action on `sshd.service` is `Refused` with the `lifeline`-family sentence, no `systemctl` verb in `calls.log` |
| S1-2 | template and case | `ssh@x.service`, `SSH.service`, `ssh.socket`, `getty@tty1.service`: refused; each message contains `cannot be controlled from here` |
| S1-3 | trigger hop | a socket that `Triggers` a protected service is refused with `via_trigger` naming it |
| S1-4 | closure | `REQUIRED_BY=cups.service:overseerd.service`: `stop cups.service` refused with `via_dependents`; `start cups.service` is accepted; the bound (300 chained units) fails closed |
| S1-5 | collateral | `STOPS=cups.service:ssh.service`, no closure edge known: `stop cups.service` runs, the lifeline snapshot sees ssh down, `systemctl start -- ssh.service` is issued once, the job is `failed` with the `collateral` sentence |
| S1-6 | restart pipeline | `restart docker.service` with `graceful docker` in the policy runs the docker-stop step before `restart`, takes the run lock, applies busy rules; `restart cups.service` does not run the docker step; a held run lock gives `Busy` and no systemctl verb; `require-service` unit regressing after the restart fails the job |
| S1-7 | `reload` and `reset-failed` | `reload` of a unit with `NO_RELOAD` is refused with `cannot_reload` and no job; `reset-failed` on a failed unit ends with `ActiveState` not failed |
| S1-8 | structural | masked, static, transient, template: refused with the table's sentences; none create a job |
| S1-9 | post-conditions | `FAIL_VERB=start:cups.service` fails the job; a start that leaves the unit failed fails the job; a `Type=oneshot` that finished `Result=success` passes, and a `Type=simple` that exited 0 after `start` or `restart` fails (`EXITS_CLEAN`) |
| S1-10 | reserved ports | a fixture process in a unit's cgroup listening on 9106: `reserved_port` blocked; the same under `docker.service`: warn with the port named |
| S1-11 | existing tests | `service_control_runs_exactly_one_systemctl_verb_on_the_chosen_unit` and `protected_units_are_refused_before_anything_runs_or_is_recorded` keep passing; the first now also expects the read-back call; the protected list for the second keeps `sshd.service`, `ssh.service` as refused for `stop` and `disable` (S2: `restart` becomes the guarded restart for guarded units, so the table of expectations is edited in the same change) |
| S2-1 | guarded restart | (as built: no phrase; the CLI refuses without `--yes`) with `sshd -t` good: `systemd-run --on-active=90s ... start -- ssh.service` recorded **before** `systemctl restart -- ssh.service`, then the timer stopped, the guard record gone; `SSHD_T=bad`: refused `preflight_failed`, no restart, no timer; `ARM_FAIL=1`: refused `guard_failed`, no restart; the guard record and job log hold no secret |
| S2-2 | executor start | a leftover guard record with the unit inactive: `start` issued once, record removed; with the unit active: record removed, no start |
| S2-3 | `*_now` | `enable --now` issues one call with `--now`; the post-condition needs enabled and active |
| S2-4 | `ufw` | blocked for every action (G3) |
| S2-5 | owner rules | `SetPolicy` with a `blocked` rule on `net-*.service` makes `net-a.service` refused with `owner`; removing a built-in entry by an owner rule is impossible (merge takes the maximum); a policy file without the key reads as before |
| S2-6 | gateway classes (`approvals.rs`, `mcp.rs`) | `restart cups.service`: `restart`; `stop cups.service`: `service`; `restart docker.service`: `critical`; any action on a `require-service` unit: `critical`; `SetOverride`: `critical`; `set_mode(Critical, Auto)` errors; an old book without `service` reads as `ask`; the 11th waiting request for one host is refused |
| S3-1 | override surfaces | CLI `override set cups.service Service.Nice=5` writes the drop-in (`OVERRIDE_MARK`, `[Service]\nNice=5\n`), runs `daemon-reload`, prints the unit; the MCP tool files a `critical` request with the values in its `action` line; `override remove` deletes the file; foreign drop-in, symlinked directory and protected unit refused with today's sentences |
| S3-2 | sockets and paths | an override on `x.socket` accepts only `Unit` settings |
| P-1 to P-8 | the parity tests of 12.2 | all rows, both ways |
| F-1 | fuzz-lite (style of `crates/overseer-schedule/tests/fuzz_lite.rs` [code]) | generate names from protected stems with random case, `@instance` suffixes, kind swaps and escapes; `resolve_protection` never returns "allowed" for a name whose stem is in the built-in table; 20,000 cases by default |

### 17.3 CLI and MCP tests
`crates/overseer/tests/cli.rs`: `service list --json` equals the raw `Reply::Units`; `service show` prints the note and the allowed actions; `service restart
ssh.service` exits 1 with the exact phrase in the message; `--confirm` with that phrase succeeds against the fake; `service stop docker.service`
without a terminal and without `--yes` exits 1; `--yes` proceeds; an old fake daemon (no `features`) makes `list` exit 1 with the `old_daemon` sentence. `mcp.rs`
tests: each new tool's schema and description match the table; `request_service_stop` on a protected unit returns an error with the host's sentence and files
nothing; on `auto` a `critical` action still files a request and does not run; a hostile `reason` and a hostile journal line are wrapped as untrusted.

### 17.4 App tests (`node --test`)
`services.test.ts`: `matchesUnit` vectors; grouping; `buildOp(unit, action, opts)` per capability; confirmation gating (the button enables only on an exact phrase);
`explain` of every reason code; a row with an unknown future `ReasonCode` renders a generic sentence and does not crash; `old daemon` fallback decisions
(`hostCanManage(features)`); the bulk work function against the scripted `Env` (canary fail stops the run; a guarded host is skipped; a lost reply is read
again, never resent). **Not covered:** the Svelte components, focus management, `aria-live` output and the real Tauri window: there is no DOM test runner in this
project and the real window was not driven in this environment; S0 and S1 each end with a manual run of the window by the owner.

### 17.5 Read-only checks to ask the owner to authorise (none was run)
On one lab host, over the existing read-only probe path: `systemctl show` with the four globs (works? how long? how large), `list-unit-files` columns
(`PRESET`?), `ActiveEnterTimestampMonotonic` against `/proc/uptime`, `MemoryCurrent` availability, `show -p Names,Id` for `sshd.service`, `RequiredBy` of `dbus.service`,
the unit names of the ipmi and libvirt packages. Results are recorded privately under `docs/rollouts/`. Mutating checks need a disposable guest (H3).

## 18. Phased build

Each phase ends with the owner running it; each is usable alone. The parity test lands in S0 with the three read rows and grows. File sizes
are estimates [inference], in lines, with tests.

| Phase | Delivers | Files (new / changed, rough lines) | Exit criteria |
|---|---|---|---|
| **S0 read-only** (`services/1`) | `ListUnits`, `ReadJournal`, extended `UnitInfo`, `.socket`/`.path` names, `FEATURES` constant, capability and wording tables (read rows), parity tests, CLI `list`, `show`, `journal`, MCP `list_services`, `show_service`, `service_journal`, app `ServicesTab` list + drawer read-only, snapshot JSON | **new** `overseer-proto/src/services/{mod,capabilities,wording,filter}.rs` (700), `overseer-proto/examples/dump_service_table.rs` (40), `overseer-proto/tests/service_parity.rs` (250), `tests/golden/service_{wording,filter}.json` (120); `overseer-exec/src/ops/services.rs` (500); fixtures (200); `overseer/tests/service_parity.rs` (200); `app/src/lib/{services.ts (260), ServicesTab.svelte (350), ServiceDrawer.svelte (380), services.test.ts (300), services.parity.test.ts (150), generated/service-table.json}`, styles (200). **Changed:** `overseer-proto/src/lib.rs` (+120, `protection` moved to `services`), `ops.rs` (+40), `overseerd/src/lib.rs` (+10), `overseer/src/{main,lib,mcp}.rs` (+400), `app/src/lib/{types,derive,daemon.svelte}.ts`, `HostDetail.svelte`, `scripts/gen-service-table.sh` | all S0 tests green; a lab host's read-only checks (17.5) recorded; the Services tab lists all units over a daemon with `services/1`, the same rows in the CLI and MCP; the probe path unchanged |
| **S1 start, restart, reload, reset-failed + protection v2** (`services/2`) | resolution step, `action_state`, protection by stem, aliases, triggers, closure, collateral check, reserved-port net, unified restart pipeline (G1), new action variants, per-action CLI flags and MCP tools (`request_service_start`, `_restart`, `_reload`, `_reset_failed`; the existing `request_service_control` keeps serving stop, enable and disable until S2, now under protection v2 and still class `restart`), allowed/disabled menu, drawer buttons, wording table complete | `overseer-proto/src/services/{protection,resolve,class}.rs` (600), `ops/services.rs` (+600), `ops/restart.rs` (+80, `ServicesPlan.verb`), `config.rs` (+15), fixtures (+300), tests (+700), app `services.ts` (+250), `ServicesTab`/`ServiceDrawer` (+250), MCP (+150), CLI (+200) | S1 tests green; no existing test weakened (11.2 phrases kept); the existing five actions run through protection v2; the owner approves the new sentences |
| **S2 stop, enable, disable, `--now`, classes, guarded restart, owner rules** (`services/3`) | `Class::{Service, Critical}`, `Modes.service`, per-host and gateway caps, `class_for`, phrase field in the approver paths, `confirm`, preflight, rescue timer and `resume_service_guards`, `Policy.services.protect` + `service protect` + Rules-tab card, `RestartServices []` classification, `ufw` to blocked | `approvals.rs` (+120), `policy.rs` (+120), `ops/guards.rs` (350), `ops/services.rs` (+250), CLI `protect`, `--now`, `--confirm`, `--yes` (+250), MCP (+120), app Agents panel and confirmation dialogs (+350), Tauri `approval_decide` takes `confirm` (+40), `AGENTS.md` and REQUIREMENTS edits, `deploy/README.md` downgrade note, tests (+800) | S2 tests green; a guarded `ssh` restart rehearsed on a **disposable guest** (H3) before any real host; owner decisions 1, 2, 3 recorded |
| **S3 override editing everywhere** | CLI `override set/remove`, MCP `request_set_override` / `request_remove_override` (class `critical`), socket and path overrides limited to `Unit` settings, the agent-side tightening for `infinity` timeouts (decision recorded), drawer Settings tab uses the shared wording | `overseer/src/main.rs` (+180), `mcp.rs` (+120), `services.rs` in the app (+80), tests (+350) | parity rows `override_*` pass on all three surfaces |
| **S4 fleet bulk (optional)** | bulk kind `service`, canary and breaker, typed phrase, undo for stop/disable/enable, skip of guarded and old-daemon hosts | `app/src/lib/{bulkwork,bulkrun,bulk.svelte,copydialog-like dialog}.ts/.svelte` (+450), `bulk.test.ts` (+250), `docs/SERVICE_BULK.md` not needed (this file's 13.1) | scripted-fake tests green; no real fleet run until H3 |
| **S5 closeout** | the parity table's `phase` fields all `done`; README, `app/README.md`, `deploy/README.md`, `docs/REQUIREMENTS.md` (D1, D3, D5), `AGENTS.md`, `MEMORY.md` updated; this document's status line changed to built; schedule step kind (13.2) filed as a separate design | docs only | `cargo test --workspace`, `pnpm run check`, `pnpm test`, `cargo test --lib` in `app/src-tauri`, `scripts/check-private.sh`, `cargo deny` pass |

Order inside S1: parity skeleton and wording first (they have no behaviour), then `resolve_protection` with the fuzz test, then the unified restart
pipeline, then the surfaces. No phase after S0 starts before the previous phase's exit criteria pass (`AGENTS.md`: phased plan).

## 19. Self-assessment of the design's risks

Rating: likelihood and impact of the design being wrong or harmful, before any mitigation beyond what is written here.

| # | Risk | Likelihood | Impact | Mitigation | Rating |
|---|---|---|---|---|---|
| R1 | A protected-unit bypass in the matching (a name or relationship not foreseen) | medium | high (the daemon or ssh stopped) | stem matching on all names, closure check, collateral net, fuzz test, rescue timer for guarded restarts, console as the last resort | **medium** |
| R2 | The guarded restart loosens today's `blocked` for ssh and tailscaled and misbehaves on a real host (a restart that drops a connection, a rescue timer that fires too early) | low to medium | high | disposable-guest rehearsal in S2, `sshd -t`, 90 s timer, plain confirmation, never bulk, never auto; open question 1 lets the owner keep them blocked | **medium** |
| R3 | A job record and log for every action grows the unbounded job directory (open decision) | high with heavy use | low per record, medium over time (`ListJobs` parses every file) | retention decision before S2 (open question 6); no change in this design | **medium** |
| R4 | `systemctl show` with globs behaves differently across systemd versions (not available, slow, or prints manager properties) | medium | low (fallback list) | S0 read-only checks, documented fallback with fewer columns | **low** |
| R5 | The closure check is incomplete or too strict (blocks legitimate stops; misses a path through `Wants`/`PartOf`, which do not propagate stops) | medium | medium | fail closed at the bound; collateral check; the person sees the reason sentence | **low to medium** |
| R6 | Class tightening surprises a host set to `restart = auto` | certain (it is a behaviour change) | low (a request waits instead of running) | announced; open question 3 | **low** |
| R7 | The generated snapshot and a hand-written TS surface still diverge in ways the tests cannot see (DOM, focus, copy) | medium | low | pure-function tests, manual window run at the end of S0, S1, S2 | **low** |
| R8 | The redaction of the journal misses a secret that then reaches a model provider | medium | medium to high (privacy) | heuristic documented; audited reads; 200-line cap; open question 5 offers to switch the MCP journal tool off | **medium** |
| R9 | Scope: nine action variants, three classes, a protection engine, a journal and a bulk kind is a lot of surface for a tool whose root part must stay small | medium | medium | the root executor adds only fixed commands and `/proc` reads; no new root dependency; phases are independently shippable; S4 is optional | **medium** |
| R10 | Reserved-port detection blocks Docker on a host that publishes a reserved port, or misses a unit | low | low to medium | container runtimes stay `warn`; names and owner rules remain the primary mechanism | **low** |
| R11 | A mistake in `Policy.services` serialisation breaks rollback of the daemon | low | medium | key written only when non-empty; documented; test that a policy without the key round-trips unchanged | **low** |
| R12 | The unit's `since` is wrong because monotonic and boot time differ | low | cosmetic | check in S0; show systemd's string in the drawer | **low** |

Overall: **medium**. The design adds no new privileged capability beyond fixed `systemctl` verbs, one fixed `journalctl` read, one fixed `sshd -t`, one
`systemd-run` call (already used by the account switch) and `/proc` reads. The risk is concentrated in the protection logic (R1, R2), which is why it gets the
fuzz test, the disposable-guest rehearsal and the fail-closed bounds.

## 20. Open questions for the owner (recommended default first)

1. **ssh and tailscaled: guarded restart, or keep them fully blocked?** Today all three are blocked outright. The brief asks for a restart with a confirmation and a guard. **Decided 2026-12-10: allowed with the guard, no typed phrase.**
   Recommended: **guarded for `ssh*` and `tailscaled`**, shipped only after a disposable-guest rehearsal; until then they stay blocked. This loosens a protection, so it needs a yes.
2. **UFW and the other firewall and networking units: blocked (not just a warning)?** Rule 6 says untouchable; today `ufw.service` is only `warn`.
   Recommended: **blocked**, together with `nftables`, `netfilter-persistent`, `netplan-*`, `ifup@` and the ipmi units.
3. **Three classes (`restart`, `service`, `critical`) with `critical` never automatic?** It tightens hosts that set `restart = auto` today: stop, disable and enable then wait for a person
   unless `service = auto` is also chosen. Recommended: **yes**, as 7.2; overrides, restarts of careful units and anything on a `require-service` unit are `critical`.
4. **Units serving a reserved port (9105, 9106, 9110, 9292): blocked, or only a warning?** Recommended: **blocked**, except container runtimes (docker, containerd, podman), which stay a warning that names the port.
5. **May agents read journals?** Redacted, 200 lines, audited, wrapped as untrusted. Recommended: **yes**, because a diagnosis needs it; the tool can be turned off by the owner's harness settings
   (a separate tool name) and the owner may prefer it off by default for hosts with sensitive logs.
6. **Keep one job per action, or answer quick actions inline?** Jobs keep Activity, `--detach`, follow and approvals as they are, but add to the unbounded job directory (DESIGN 14, retention open).
   Recommended: **keep jobs now, and decide the retention policy before S2** (a count cap of 200 plus the newest failure, as option 3 there).
7. **Verbs and kinds beyond the brief: `mask`/`unmask`, and `.path` units?** Recommended: **no `mask` or `unmask`** (hard to see, easy to forget; `disable --now` does the job; the unattended-upgrades
   replacement may ask for it later as its own, separately confirmed operation) and **yes to `.path`** (they start services and belong in the list).
8. **Scope of bulk and schedules.** Recommended: **S4 bulk only for `restart`, `start`, `reload`, `reset-failed` by default, `stop` and `disable` behind a second tick, never guarded or blocked units;
   scheduled service steps only for the `restart` class actions on ordinary units, as a separate later design (13.2).**

Decided here without a question, because the evidence points one way: the owner's protection rules live in the typed policy (`Policy.services.protect`), not in the text policy file (5.6); per-action
MCP tools replace the one-tool-with-an-enum (9); the `confirm` phrase is carried in the operation and enforced by the executor (5.4); the wording table is the Rust source with a checked-in JSON snapshot for the
app (11.4).

## 21. Where this was read

`AGENTS.md`; `docs/DESIGN.md` (sections 3 to 5, 8, 10, 13, 14); `docs/REQUIREMENTS.md` (D1, D3, D4, E1, E2); `docs/SCHEDULES.md` (non-goals, steps, neighbours);
`docs/SETTINGS_COPY.md` (bulk style); `docs/SCH1_PLAN.md` (document style); `crates/overseer-proto/src/lib.rs` (`ControllableUnit`, `ServiceAction`,
`Protection*`, `SPECS`, `UnitInfo`, `Operation`, `check_limits`, `summary`, `StatusInfo`, `Reply`); `approvals.rs` (`Class`, `Modes`, `class_of`, `Store`);
`policy.rs` (`Policy`); `crates/overseer-exec/src/{ops.rs, ops/restart.rs, ops/tasks.rs, ops/accounts.rs, run.rs, config.rs}` and
`tests/{exec_flow.rs, fixtures/fake-systemctl.sh}`; `crates/overseerd/src/lib.rs` (`authorize`, `handle`, `audit`); `crates/overseer/src/{main.rs, lib.rs, mcp.rs}` and `tests/cli.rs`;
`crates/overseer-engine/src/{verdict.rs, health.rs, policy.rs}`; `app/src/lib/{ServicesPanel, UnitDialog, HostDetail}.svelte`, `{daemon.svelte, derive, explain, bulkwork, bulkrun, types, api}.ts`;
`app/src-tauri/src/{lib.rs, probe.rs, unit.rs}`; `.github/workflows/ci.yml`. No host was contacted and no code was run or changed.
