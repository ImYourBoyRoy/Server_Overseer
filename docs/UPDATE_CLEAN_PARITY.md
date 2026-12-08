# ./docs/UPDATE_CLEAN_PARITY.md
# update-clean parity list (requirement K1)

> **Removed 2026-12-06 (owner):** the Python reference (`reference/update-clean-py/`), its test-vector generators and `compare.py` are gone;
> the project is Rust only. The recorded vectors under `crates/overseer-engine/tests/golden/` are frozen and are now the specification
> (see its README). Paths below that name `reference/` or the generators describe how things were built; the files live in git history
> and in `~/.local/share/server-overseer-archive/update-clean-py-3.0.0a1-reference.tar.gz`.

Owner's goal (2026-12-04): "every advantageous component of the update-clean is incorporated fully into the rust application
daemon and dynamically usable from the dashboard." This file is the feature-by-feature list behind that sentence, written
from the source on 2026-12-04. It is a reading of code, not a test run: no host was contacted, no package manager or test suite
was run, nothing ran as root. Statements marked *(inference)* are conclusions from grep or from reading, not observations.

Sources read: `reference/update-clean-py/` (src, README, CHANGELOG, `docs/RESTARTS.md`, `docs/SCHEDULING.md`, examples, test names),
the deployed Bash 2.5.0 script and README in the owner's Server_Manager repo (`tools/update-clean/`, read only),
`config/fleet.policy.example`, `crates/overseer-engine`, `crates/overseer-exec` (`ops.rs`, `ops/tasks.rs`, `config.rs`, `main.rs`, `store.rs`),
`crates/overseer-proto/src/lib.rs`, `crates/overseer` (CLI, MCP), `app/src` and the app's probe script (`app/src-tauri/src/probe.rs`).

Abbreviations: `py/` = `reference/update-clean-py/src/update_clean/`; `sh` = the Bash 2.5.0 script; `eng/` = `crates/overseer-engine/src/`;
`exec/` = `crates/overseer-exec/src/`; UI = the desktop app; CLI = `overseer`; MCP = `overseer mcp`.
Slices: **E3** native restart and reboot; **E4** remove the script and `--engine`; **D1** run options (done 2026-12-06); **D2** read-only depth in the
dashboard (display, last run, refresh, policy view); **D3** fleet-policy editor; **D4** firmware install gate; **K5** schedule builder.

## 1. The list

### A. Reading: plan, policy, indexes

| Capability | Where in update-clean | Rust today | Control today | Gap | Verdict | Slice |
|---|---|---|---|---|---|---|
| Plan / simulate (read-only, exit 0/3/10) | `py/plan.py build_plan`, `cli._run_plan` | `eng::plan::build_plan`, `Engine::plan`; op `Plan` (`exec/ops.rs plan_json`); 63 vectors | UI Updates tab (list, cleanup counts, violations); `overseer plan`; MCP `plan` | The op takes no options (`PlanOptions{full,skip}` exists in the engine and is unreachable). Holds missing, rc list, snap lists, firmware, DKMS, services down, index age, policy rules and violation `hint` are in the document; the UI renders only counts and the violation text *(inference: grep of `app/src`, `derive.ts describe`)* | ALREADY DONE (engine) | D1, D2 |
| Plan after `apt-get update` (`--plan --refresh-indexes`) | `cli._run_plan`, `runner.refresh_indexes` | missing (ENGINE_PORT: not offered, it would change apt's lists) | none | The plan reads cached lists and warns past 48 h (`index_age_hours`); no way to refresh them short of a full apply | PORT as a typed op (changes only apt's lists) | D2 |
| Violations with the rule that fixes them (limit, forbid, protect) | `py/guards.py check_plan`, `Violation.hint` | `eng::guard::check_plan` | UI blocks Apply and shows the text | `hint` not shown | ALREADY DONE; show the hint | D2 |
| `--show-policy [--host NAME]` (rules that apply here; check a shared file from anywhere) | `cli._show_policy`, `policy.summary` | missing (`plan.policy.rules` carries the summary) | none | No viewer, no validate-before-save | PORT as a read-only op plus validation in the editor | D2, D3 |

### B. The update run (13 steps, `py/apply.py run_apply`; Bash 2.x had 10)

| Capability | Where in update-clean | Rust today | Control today | Gap | Verdict | Slice |
|---|---|---|---|---|---|---|
| Apply the upgrade (`full-upgrade`, plan checked against the policy first, removals only after the guard) | `apply.py` step 5; `sh` [4/10] | `eng::apply::run_apply`, `Engine::apply`; op `Apply{all}` | UI "Update everything"; `overseer apply`; MCP `request_apply` (needs approval) | Built and verified against 75 recorded scenarios; **never run on a real host** (ENGINE_PORT E2) | ALREADY DONE | rehearsal |
| Safe upgrade (`--safe-upgrade`: `upgrade --with-new-pkgs`, no removals) | `cli` flag, `probes.upgrade_args`; `sh` `--safe-upgrade` | `ApplyOptions.full`, `PlanOptions.full` | `RunOptions.safe_upgrade` on `Apply` and `Plan` (D1, 2026-12-06) | `overseer apply/plan --safe-upgrade` (alias `--safe`), MCP `options`, Updates tab checkbox | **DONE (D1)**; built against fakes only |
| Broken-dependency repair (`dpkg --configure -a`, `--fix-broken install`, guarded) | `apply.py` steps 1-2; `sh` [1-2/10] | `apply.rs` steps 1-2 | none needed (always part of a run) | none | ALREADY DONE | - |
| Held packages (policy `hold` enforced with `apt-mark hold`; plan `holds_missing`; banner lists existing holds) | `apply.py` step 3, `probes.missing_holds`, `_banner`; `sh` only prints held | `probe::missing_holds_given`, apply step 3, banner | none: `plan.apt.holds_missing` not rendered; rule only by editing the file on the host | View held packages; add or remove a `hold` rule. The reference only adds holds: removing a rule does not unhold. An explicit unhold does not exist in update-clean | ALREADY DONE (engine); PORT the view and the rule edit | D2, D3 |
| Phased updates | not mentioned in either version | inherited from apt (`apt-get --simulate` and the real call run on the same host) *(inference)* | none | not an update-clean capability | DROP: nothing to port. A control to override apt's phasing would be a new feature for the owner to ask for | - |
| Index refresh (`apt-get --error-on=any update`, repository error stops the run) | `apply.py` step 4; `sh` [3/10] | apply step 4 | none | none | ALREADY DONE | - |
| Unused-dependency purge (`autoremove --purge`; skipped when its plan hits `protect`) | `apply.py` step 6; `sh` [5/10] | apply step 6 | UI shows a count | Per-run skip and the list | ALREADY DONE; options | D1, D2 |
| Residual `rc` config purge (bootloader and `protect`ed packages never selected) | `apply.py` step 7, `probes.rc_candidates`, `apt.split_boot_protected`; `sh` [6/10] | `probe::rc_candidates`, apply step 7 | UI shows a count | `--no-rc-purge` unreachable; eligible and protected lists not shown | ALREADY DONE; options and display | D1, D2 |
| Cache clean (`apt-get clean`, or `autoclean`) | `apply.py` step 8, `--autoclean`; `sh` [7/10] | `ApplyOptions.clean_all_cache` | `RunOptions.autoclean` | `--autoclean`, MCP `options`, Updates tab checkbox | **DONE (D1)** |
| Snap refresh (named snaps, `snap-skip`, re-check after, a failure is a problem not an abort) | `snapctl.py`, `probes.snap_state`, `apply._snap_stage`; `sh` [8/10] refreshes all and dies on failure | `eng::snap`, `probe::snap_state`, apply `snap_stage` | UI shows a count | `--no-snap` unreachable; list not shown; `snap-skip` only by file | ALREADY DONE; options, display, policy edit | D1, D2, D3 |
| Snap prune of disabled old revisions (active revision never selected; irreversible; space before/after) | same; `sh` [8/10] | same | UI shows a count | The irreversible list and the space gain are not shown before the run; `--no-snap-prune` unreachable | ALREADY DONE; display and option | D1, D2 |
| Firmware (`fwupd`: `report` lists, `auto` installs, `off`; staged firmware becomes a reboot reason) | `health.firmware_state`, `apply._firmware_stage`; `sh` does none | `health::firmware_state`, apply `firmware_stage` | none | List not shown. Installing is controlled only by the policy word `firmware auto`. DESIGN section 4 lists firmware flashing as not in the operation set until it has its own gate | ALREADY DONE (engine); PORT the read-only list. Install control is an owner decision | D2, D4 |
| Per-run stage skipping (`--no-snap`, `--no-snap-prune`, `--no-rc-purge`; policy `skip-stage` over 7 stages) | `cli._skipped_stages`, `Context.skipped` | `ApplyOptions.skip`, `Policy.skip_stages`, `Run::skipped` | `RunOptions.skip` over the five skippable stages (`SkipStage`); the upgrade, the index refresh and the cache clean always run | `--skip STAGE`, `--no-snap`, `--no-snap-prune`, `--no-rc-purge`, `--no-autoremove`, `--no-firmware`; MCP `options.skip`; Updates tab stage checkboxes | **DONE (D1)** |
| Lock-wait for another package manager (`fuser`, policy `lock-wait`, default 10 min; Bash died at once) | `apply._wait_for_package_lock` | apply `wait_for_package_lock` | none | The wait value is editable only in the file | ALREADY DONE | D3 for the value |
| Disk headroom and held banner (`df -hT / /boot /boot/efi`) | `apply._banner`, `_disk_rows`; `sh` | apply `banner`, `disk_rows` | job log only | none | ALREADY DONE | - |
| Final audit (`apt-get check`, `dpkg --audit`) | `apply.py` step 12; `sh` [9/10] | apply step 12 | job log | none | ALREADY DONE | - |
| Unattended refusal on named hardware (`block-unattended-full-if-pci`; the Bash script hard-coded a Tesla P40 test) | `guards.matching_pci_rule`, `probes.unattended_full_block` | `guard::matching_pci_rule`, apply `guard_unattended_full` (Rust `regex`, a deliberate difference) | none | The rule is policy-file only | ALREADY DONE | D3 (view; editing a guard needs care) |

### C. Health, policy, safety

| Capability | Where in update-clean | Rust today | Control today | Gap | Verdict | Slice |
|---|---|---|---|---|---|---|
| Health verification (DKMS built for the newest kernel; `require-service` units still active after a 30 s settle; GPU count and driver/module mismatch) | `health.py`, `apply._verify_health` | `eng::health`, apply `verify_health`; the plan carries `dkms_problems` and `required_services_down` | none rendered | DKMS, services down and GPU findings are not shown in the UI *(inference: grep)* | ALREADY DONE; display | D2 |
| Fleet policy grammar (hold, limit, protect, forbid, snap-skip, skip-stage, block-unattended-full-if-pci, require-service, needrestart, firmware, lock-wait, graceful, graceful-timeout, restart-note, never-restart, log-keep, log-max-age-days, `@host` scoping, errors with file:line) | `py/policy.py`; `config/fleet.policy.example` | `eng::policy`, `fnmatch`; same example file parses for every host; conformance on 63+75 vectors | none. `GetPolicy`/`SetPolicy` are the daemon's own document (busy rules, tasks), not this file. The file is read at `/etc/update-clean/policy.conf` and hand-edited | No read, no write, no validation from any client | PORT | D2 read, D3 edit |
| Policy file trust warning (not writable by all, owner root or runner) | `policy.insecure_reason`, `cli._run_apply` | apply `insecure_reason` | job log only | none | ALREADY DONE | - |
| Policy file lookup (`--policy`, `$UPDATE_CLEAN_POLICY`, system file, file next to the program) | `policy.load_policy`, `candidate_paths` | one path: `overseer-exec --policy` | n/a | Env and sibling fallbacks are not ported | DROP: one root-owned location is the safer rule | - |
| Single-instance lock (`/run/update-clean.lock`, exit 75, holder pid) | `py/lock.py` | `eng::lock::acquire`, same file and `flock` | job log | Restart and reboot do not take it (E3) | ALREADY DONE (apply) | E3 |
| Private logs, rotation (newest 30, 90 days, policy `log-keep`), summaries | `py/logs.py` | `eng::logs` (`new_log_path`, `rotate_logs`, `write_summary`) | the job log streams live | Rotated private logs on the host cannot be browsed from a client; retention only by file | ALREADY DONE | D2 (list), D3 (retention) |
| Run summary: `<log>.json` and `last-run.json` (changes, problems, reboot reasons, kernel, restart, firmware pending) | `logs.write_summary`, `apply.run_summary` | apply `summary`, written by `logs::write_summary` | **no reader** in app, CLI or MCP *(inference: grep for `last-run`)* | Nothing shows the structured result of the last run; the job record has only state, exit and a note | ALREADY DONE (writer); PORT a reader | D2 |
| `last-restart.json` (record of the last restart run) | `cli._run_restart`, `restart.restart_summary` | missing | none | No restart pipeline yet | PORT (or replace by the job record: owner decision) | E3, D2 |
| Inhibitor for shutdown and sleep during a run | `cli._reexec_under_inhibit` | `ApplyHost::inhibit` (a `systemd-inhibit` helper process) | none | Tested with stand-ins only, not under logind or the service sandbox | ALREADY DONE | rehearsal |
| Unattended environment (no debconf, ucf, listchanges, needrestart prompts; stdin closed; `NEEDRESTART_SUSPEND=1` unless `needrestart auto`) | `context.apt_env`, `Runner.unattended`; Bash 2.x set `NEEDRESTART_MODE=a` | apply `apt_env`; `SystemHost` clears env and closes stdin | n/a | none | ALREADY DONE | - |
| Interactive mode (confirm each plan, TTY check, `DEBIAN_FRONTEND=readline`) | `Context.confirm`, `cli._run_apply`; `sh` | not ported: every confirmation is logged as `y (unattended)` | the dashboard confirm dialog is the confirmation | none | DROP: the daemon only runs unattended; a person confirms in the app after reading the plan | - |
| Exit codes 0, 1, 2, 3, 4, 10, 11, 12, 75, 130 | `py/errors.py` | engine constants; job record `exit` holds the engine code | the CLI collapses job state to 0, 1 or 130 (`overseer::exit_code`) | Codes 3, 4 and 75 do not reach the CLI's own exit status | ALREADY DONE (engine); small CLI gap | later |
| JSON output (`--json`, `schema_version: 1`) | `cli`, `plan.as_dict`, `advice.as_dict` | same documents; `overseer --json` | yes | none | ALREADY DONE | - |
| Terminal screens (colour, ASCII, `-v`, tables, banners) | `py/ui.py`, `render.py` | not ported (ENGINE_PORT: the app and CLI show results) | n/a | none | DROP: presentation of a terminal tool, replaced by the app | - |

### D. Restart and reboot

| Capability | Where in update-clean | Rust today | Control today | Gap | Verdict | Slice |
|---|---|---|---|---|---|---|
| Kernel and library restart detection (running vs newest installed kernel of the same flavour; `needrestart -b -r l`; `reboot-required` flag and packages; driver/module mismatch) | `advice.collect_advice`, `health.kernel_state`, `needrestart_report`, `probes.reboot_state` | `eng::verdict::collect_advice_with`, `health`, `probe::reboot_state`; verified read-only on two hosts, unprivileged | UI Updates and Overview; `overseer verdict`; MCP `restart_verdict` | Root-only fields (`needrestart`, guests) verified only by vectors | ALREADY DONE | - |
| Service restart detection with the reboot-only list (`UNSAFE_UNITS` plus policy `never-restart`) | `advice.is_unsafe_to_restart` | `verdict::is_unsafe_to_restart` | UI lists services, greys out reboot-only ones | none | ALREADY DONE | - |
| Restart verdict and blockers (DKMS missing for the newest kernel blocks a reboot; `reboot_safe`; guests listed; `restart-note`) | `advice.RestartAdvice` | `verdict::RestartAdvice`; adds a **thermal blocker** (fresh critical fan-controller state, `thermal_blocker`) the reference lacks; verdict id is `overseer_proto::verdict_id` | UI shows reasons and blockers | `next_steps` in the document still says `sudo update-clean --restart ...` (`verdict.rs next_steps`) | ALREADY DONE; text changes in E4 | E4 |
| `--restart-report`, marker line `update-clean-restart: action=...`, exit 0/11/12 | `cli._run_restart_report`, `advice.verdict_line` | `Verdict` op; `verdict_line` is the last line of an apply log | as above | none | ALREADY DONE | - |
| Restart services (`systemctl try-restart` per unit; never starts a stopped one; one failure recorded, rest continue; reboot-only units left; `require-service` re-verified after) | `restart.execute_restart` (services branch) | **Explicit units:** one `systemctl try-restart -- <units>` run directly (`exec/ops.rs restart_services`), no hooks, no docker handling, no re-verification. **Empty list (all):** starts the host's `update-clean --restart services --yes`. Both behind `require_engine` (host script must say `update-clean 3.`) | UI "Restart selected / all restartable"; `overseer restart`; MCP `request_restart_services` | **E3 built (2026-12-04, fakes only):** both paths run natively, one `try-restart` per unit, `graceful docker`, `require-service` check, run lock | DONE (E3), unproven on a host | E3 |
| Reboot flow (before-tasks, graceful stops, blocker re-check, summary written before `systemctl reboot`, never a forced power-off) | `restart.execute_restart` (reboot branch), `cli._run_restart` | Native: verdict-id check, busy guard, snapshot, before-tasks, arm after-tasks (`exec/ops/tasks.rs reboot_plan`). Last step is the host's `update-clean --restart reboot --yes` (`exec/ops.rs reboot`), which does hooks, `graceful` and `systemctl reboot` | UI reboot with typed confirmation; `overseer reboot`; MCP `request_reboot` | **E3 built (2026-12-04, fakes only):** the last step is `systemctl reboot`; second blocker check, `graceful`, run lock | DONE (E3), unproven on a host | E3 |
| Before and after tasks (wait idle, shut down VMs, stop containers, run hook; after: start VMs, start containers, run hook; busy rules) | the reference has hooks and `graceful` instead | `exec/ops/tasks.rs` (closed set, hook trust checks, boot-id marker for after-tasks); `Shutdown` op reuses the plan | UI Rules tab; `overseer task ...`; MCP `get_policy` (read only) | Richer than update-clean. Not applied to a services restart (E3 default (d): the policy has no such lists) | ALREADY DONE | E3 decision |
| Graceful handlers (`graceful libvirt docker`, `graceful-timeout`; libvirt `virsh shutdown --mode agent,acpi` then wait, a stuck guest aborts; `docker stop -t`, restart docker then start the containers again) | `restart.graceful_libvirt`, `graceful_docker_stop`, `plan.handlers` | **Parsed, never used.** `Policy.graceful` and `graceful_timeout` have no consumer outside `eng/policy.rs` (grep). A host policy line `graceful libvirt docker` is accepted and ignored by Rust | none | **E3 built:** honoured natively (see "E3 defaults taken") | DONE (E3) | E3 |
| Pre and post restart hooks (`hooks.d/{pre,post}-restart.d`, name order, root-owned, `UPDATE_CLEAN_*` environment, pre failure aborts, post failure is a problem) | `restart.discover_hooks`, `_run_hooks`, `_trust_problem` | `run_hook` task from `/etc/overseer/hooks/<name>`, same trust checks (`hook_problem`), clean environment, before/after **reboot** only | UI Rules tab | Directory discovery, `UPDATE_CLEAN_*` variables and services-restart hooks do not exist | Replaced for reboot (typed task). Services-restart hooks and `hooks.d`: E3 default (e), unchanged, owner may change | E3 |
| Restart preview (`--restart ... --plan`: handlers, guests, hooks, blockers, refusals) | `restart.build_restart_plan`, `plan_lines` | missing as a document; the UI builds a step list client-side from policy tasks (`derive.ts rebootSteps`) | UI confirm dialog | No daemon-side preview that matches what will run | PORT as a read-only document | E3, D2 |
| `--ignore-blockers`, `--hooks-dir`, `UPDATE_CLEAN_*` path overrides | `cli` | none | none | none | DROP: a typed Reboot has no override; the person fixes the blocker. Paths are executor configuration | - |
| `--restart recommended` | `restart.build_restart_plan` | none | none | none | DROP: the caller reads the verdict and names the action; the verdict id gives the same guarantee | - |
| Interrupt (SIGINT then SIGTERM, never SIGKILL of apt/dpkg/snap; `Hold`, `Interrupt`) | `cli._raise_interrupt`; `Runner.mutate` | `Interrupt`, `Hold`, `Resume` ops; `Control` in the engine | UI Activity tab; CLI; no MCP | The reference ends a timed-out command with `proc.kill()` after 10 s (`Runner.mutate`); Rust never SIGKILLs anything | ALREADY DONE (stricter) | - |

### E. Scheduling

| Capability | Where in update-clean | Rust today | Control today | Gap | Verdict | Slice |
|---|---|---|---|---|---|---|
| Timer and service units (nightly `--yes`, `Persistent=true`, `RandomizedDelaySec`, `KillMode=process`, `SendSIGKILL=no`, `TimeoutStopSec`), and the guidance to disable `apt-daily-upgrade.timer` | `examples/systemd/*`, `docs/SCHEDULING.md` | none. The installer ships no timer. `ServiceControl` can stop or disable existing timers; `SetOverride` allows `OnCalendar`, `RandomizedDelaySec`, `Persistent` on units that exist | UI Services tab, unit override dialog | No Overseer-owned schedule; the example units call `update-clean`, which E4 removes | PORT as requirement K5 (design first) | K5 |

### F. What the Python 3 reference dropped from the Bash 2.x script

| 2.x behaviour | Where | In 3.x | Verdict |
|---|---|---|---|
| Wraps every command in `sudo`, `sudo -v` prompt | `sh` `SUDO` array | Needs root, no `sudo` calls (CHANGELOG "Changed") | Dropped on purpose; the daemon removes the need |
| Log to `~/.local/state/update-clean/`, no rotation | `sh` `state_dir` | `/var/log/update-clean`, rotation (CHANGELOG) | Dropped on purpose |
| Hard-coded Tesla P40 refusal | `sh` `has_tesla_p40` | Policy rule `block-unattended-full-if-pci` (CHANGELOG) | Moved on purpose; ported to Rust |
| Dies at once on a held apt lock | `sh` `fuser` check | Waits `lock-wait` (CHANGELOG "Added") | Changed on purpose |
| `NEEDRESTART_MODE=a` when unattended | `sh` `APT_ENV` | List and suspend the hook unless `needrestart auto` (CHANGELOG "Added") | Changed on purpose |
| `snap refresh` of everything; a failed refresh or leftover candidate aborts the run | `sh` [8/10] | Named refresh, `snap-skip`, failure is a problem and the audit still runs, exit 4 (CHANGELOG "Changed") | Changed on purpose |
| Prints `needrestart -r l` output as is | `sh` [10/10] | Parses `needrestart -b`; becomes the verdict | Replaced |
| `--help`, required-command precheck (`awk grep tee mktemp sed`) | `sh` | `--help` by argparse; fewer tools needed | Not needed |
| `scripts/deploy_update_clean.py` (copy the script to hosts) | Server_Manager | Replaced by the device manager's installer | Out of scope here |

## 2. Scope for E3 (native `RestartServices` and `Reboot`)

> **E3 status (2026-12-04): built against fakes; run once on a lab host (2026-12-08, see `docs/ENGINE_PORT.md`).** The "Rust today" cells in section 1 and the lists
> below describe the state before E3 and are kept as the record of what was replaced; the new state is in "E3 defaults taken,
> owner may change" below and in `crates/overseer-exec/src/ops/restart.rs`.

### What E3 replaces

Three places in the executor start the host's `update-clean`:

1. `exec/ops.rs restart_services`, when `units` is empty: `update-clean --restart services --yes`.
2. `exec/ops.rs reboot`: the last step of the job, `update-clean --restart reboot --yes`, after the native before-tasks.
3. `exec/ops.rs require_engine`, the gate in front of both (it requires `update-clean --version` to start with `update-clean 3.`), and `status()`,
   which runs `--version` only to fill `StatusInfo.engine`.

The explicit-units path already runs `systemctl try-restart -- <units>` itself; E3 gives it the behaviour the script path had.

### Semantics that must survive

| # | Rule | Source of truth | Note for the port |
|---|---|---|---|
| 1 | `Reboot` only with the current verdict id, only when the action is `reboot`, only without blockers; a changed verdict is `Stale` | `exec/ops.rs reboot`, `proto::verdict_id` | Keep. Keep the **second blocker check after the before-tasks and before anything is stopped by `graceful`**. Today it exists only because of ordering: the script reads the verdict at the start of its own step (`cli._run_restart`: `collect_advice`, then `plan.blockers`), which runs after the native before-tasks, and those can take many minutes. Check blockers only, not id equality *(design inference)* |
| 2 | Blockers refuse the reboot: DKMS for the newest kernel, and the thermal alarm. No override | `verdict.rs collect_advice_with`, `thermal_blocker` | `--ignore-blockers` stays out of the typed set |
| 3 | `systemctl reboot` is the only reboot command. If it exits non-zero, the job fails, after-tasks are disarmed, and **no fallback runs** (no `reboot -f`, `--force`, sysrq, power-off) | `restart.execute_restart`; `Executor::execute` disarm; AGENTS hard rule 5 | The existing `Shutdown` job already runs `systemctl poweroff` natively (`shutdown_plan`): the same shape |
| 4 | Services: `systemctl try-restart <unit>`, one call per unit, so one failure is named and the rest continue; never `start` or `restart`; only units in the **current** verdict and not reboot-only; reboot-only units are reported as left for the reboot | `restart.py` services branch; `ops.rs restartable` | Today's explicit path is one multi-unit call: it cannot say which unit failed |
| 5 | After a services restart, every `require-service` unit that was active before must be active again (30 s settle, 2 s polls); otherwise a recorded problem | `health.services_that_regressed` | Needs a baseline before restarting. `apply.rs services_that_regressed` is a private method of `Run`; extract it into `health.rs` |
| 6 | Never SIGKILL `apt`, `dpkg` or `snap`; nothing is ever SIGKILLed; timeouts and interrupts send SIGTERM (and SIGINT first for an interrupt) | `ops.rs run_command`, `interrupt`, `apply_edge.rs` source check | Keep the source-scan test and extend it to the new module |
| 7 | No `virsh destroy`, no VM kill, no host-reboot fallback; a guest that does not stop aborts the restart and nothing is forced | `restart.graceful_libvirt`; AGENTS rule 5 | The only `virsh` verbs allowed: `list`, `shutdown`, `domstate`, `start` |
| 8 | Before-tasks run in order and stop the reboot on failure unless `continue`; after-tasks are armed just before the reboot and run once after the boot id changes; a failed reboot disarms them | `tasks.rs reboot_plan`, `resume_after_reboot` | Keep unchanged |
| 9 | Policy `graceful` and `graceful-timeout` (see decision 1) | `restart.py` | Run after the before-tasks as a safety net that does nothing when guests and containers are already stopped |
| 10 | The job record is saved before `systemctl reboot` starts, and its summary keeps starting with `reboot` so `JobStore::recover` marks it Ok ("the host restarted") | `store.rs recover`; reference `on_reboot` writes the summary first | Same ordering the reference used for `last-restart.json` |
| 11 | Same run lock as apply, so a restart and an update never overlap (also with a scheduled run of another engine instance) | `eng::lock`, `cli._run_restart` | The in-process one-job-at-a-time rule is not enough on its own |
| 12 | Thermal and busy guards stay in the executor: `guard_busy` before the job, thermal in the verdict | `ops.rs guard_busy` | Keep |
| 13 | A policy typo stops the operation before a job exists, with file and line | `Executor::native`, `apply` | `restart_services` and `reboot` already compute the verdict through the engine; add a test that they refuse |
| 14 | Docker unit restart (services): with `graceful docker`, stop containers (`docker stop -t`), restart, then `docker start` the ids that were stopped | `restart.py` services branch, plan `handlers` | Interrupt between stop and start leaves containers stopped in the reference (no `finally`); native should start them again and say so (a deliberate difference, to record) |

### Conformance vectors the Python reference can generate

A new `crates/overseer-engine/tests/golden/generate_restart.py`, built like `generate_apply.py` (scripted host and recording `FakeRunner` from
`reference/update-clean-py/tests/support.py`; `discover_hooks(root, phase, euid)` and `build_restart_plan(..., euid)` take an injectable uid, so a temporary hook
directory works without root). Per scenario it records `RestartPlan.as_dict()`, the ordered capture and mutate commands with the hook environment, the sleeps,
the `RestartOutcome`, `ctx.problems`, `ctx.changes`, the exit code the CLI logic would pick (refusal on `plan.problems`, `PolicyBlocked` on blockers, `EXIT_STAGE`
on problems) and the keys of `restart_summary`. Scenarios, taken from `tests/test_restart.py` names:

- none plan; recommended follows the verdict; services plan leaves unsafe units and notes the reboot still needed; docker handler only when docker restarts;
- reboot with libvirt guests that stop after N polls; a guest that never stops (no reboot command appears, nothing forced); container that will not stop
  (a problem, the reboot proceeds); reboot with nothing to stop;
- services: stop docker containers, `try-restart` order, containers started again; a failed unit with the rest continuing; a required service that does not come
  back; `try-restart` never `restart`;
- blockers carried into a reboot plan only; refusal on a blocker; policy `never-restart`, `graceful`, `graceful-timeout` in effect;
- only if hooks are ported: trusted hooks in order with `UPDATE_CLEAN_*`, a failing pre hook stops everything, a failing post hook is a problem, untrusted hook or
  directory refuses the plan, timeout gives 124.

The reference cannot be the oracle for: the thermal blocker (already covered by `tests/thermal_guard.rs`), the typed before/after tasks, the verdict id, busy rules,
after-reboot arming, `Shutdown`, the second blocker check (rule 1), interrupt handling, and the lock. Those need Rust-only tests.

### Edge cases that need tests

- Blocker appears during a long VM-shutdown wait (thermal alarm, DKMS state): no reboot, after-tasks disarmed, nothing forced.
- `systemctl reboot` exits non-zero: job Failed, marker removed, the recorded command log contains no other reboot or power command.
- Interrupt during a VM wait, during `docker stop`, between `docker stop` and `docker start` (services), and while waiting for the lock.
- Lock held by another run: refusal with the holder, no job side effects; released on every exit path.
- One unit fails to restart and later units still do; a stopped unit stays stopped (the call is `try-restart`).
- Unit listed in the request but gone from the verdict by the time the job re-reads it; unit name outside the verdict; a reboot-only unit.
- Not root: `needrestart` cannot be read, `services_known` is false, the operation refuses with "no service needs a restart" rather than guessing.
- Reboot job record survives the executor's death: summary starts with `reboot`, `recover()` marks it Ok.
- A policy with `graceful libvirt docker` and `graceful-timeout 2` on a host with no `virsh` or `docker`: the step is a no-op, not an error (the reference tests `has_tool`).
- `restart_services` with `docker.service` in the list and no `graceful docker`: document the consequence (containers go down with the daemon when live-restore is off).
- A hook or command that ignores SIGTERM after its timeout: the reference kills it after 10 s, Rust waits for it (`ops.rs run_command` waits after SIGTERM). Decide, then test.
- Existing `exec_flow.rs`, `chain.rs`, `cli.rs` tests assert `engine --restart ...` through `fake-engine.sh`; they are rewritten, not deleted.

### Decisions the owner must make before E3 is coded

1. **`graceful` in the fleet policy.** Recommended: honour it natively as a safety net after the typed tasks (libvirt shutdown wait, `docker stop -t`), because
   `config/fleet.policy.example` uses it and Rust currently accepts and ignores it. The alternative, typed tasks only, requires rejecting the directive with a message.
2. **A container that will not stop.** The reference records a problem and reboots anyway; the typed `stop_containers` task fails the job unless set to `continue`.
   Pick one for the built-in step.
3. **libvirt shutdown mode.** The reference passes `--mode agent,acpi`; the typed `shutdown_vms` script calls plain `virsh shutdown` and polls every 15 s (reference: 5 s).
   Whether plain `virsh shutdown` already prefers the guest agent was not verified here.
4. **Services restart and tasks.** Add before/after lists for a services restart (policy schema change, revision bump), or leave hooks out of services restarts.
5. **`hooks.d` directories.** Retire them in favour of `run_hook` tasks (recommended), or port discovery and the `UPDATE_CLEAN_*` variables. This needs a read-only look at
   whether any host has files under `/etc/update-clean/hooks.d`.
6. **Never SIGKILL a hung hook** (stricter than the reference): confirm.

### E3 defaults taken (accepted by the owner 2026-12-06; still changeable)

The owner had not answered the six questions above when E3 was coded, so the conservative choice was taken for each. Every one is a
one-place change in `crates/overseer-exec/src/ops/restart.rs` (or `run_command` in `ops.rs` for (f)). Each has a test in
`crates/overseer-exec/tests/exec_flow.rs` (section "E3").

| # | Open decision | Default taken | What the owner may change it to |
|---|---|---|---|
| (a) | Fleet policy `graceful` / `graceful-timeout` (decision 1) | **Honoured natively as a safety net**, default timeout 5 min as in the reference. On a reboot, after the before-tasks and the second blocker check: libvirt guests are shut down with the typed `ShutdownVms` task (empty name list = every running guest), containers with `docker stop -t` and a check that none is left. On a services restart only `docker` applies, and only when a docker unit (`docker.service`, `docker.socket`, `containerd.service`) is among the units. A rule is **never silently ignored**: if the tool is installed but cannot list what runs (`virsh list` / `docker ps` fail), the request is refused before a job exists ("Nothing was stopped"), and the same check runs again as the first graceful step. A tool that is not installed has nothing to stop: a log note, not an error. | Reject the directive at policy parse time (typed tasks only); or apply `graceful` to `Shutdown` too (today it does not: a power-off uses only the before-tasks). |
| (b) | A container or guest that will not stop (decision 2) | **The job fails safely**, nothing is rebooted, after-tasks are not armed. A services restart with `graceful docker` that finds a container still up fails before any unit is touched and starts again the containers it had managed to stop. The reference reboots anyway; this does not copy that. Note: `docker stop -t` itself ends the container's main process with SIGKILL inside the container after its timeout (Docker's own semantics, the same in the reference and in the typed `stop_containers` task); Overseer sends no SIGKILL to anything on the host. | Reboot anyway with a problem recorded (reference behaviour), or stop containers with a TERM-only `docker kill --signal` and a wait. |
| (c) | libvirt shutdown mode (decision 3) | The existing typed `ShutdownVms` script: plain `virsh shutdown`, poll every `poll` seconds (15 s in production), never `destroy`, `--mode agent,acpi` **not** added (not verified that plain shutdown prefers the guest agent). A guest still running after the limit fails the job. | Add `--mode agent,acpi` to that one script after checking on a real guest. |
| (d) | Before/after tasks for a services restart (decision 4) | **None.** The executor's policy document has only `before_reboot` and `after_reboot` lists, so a services restart gets exactly what the policy already attaches to restarts: nothing. No schema change, no revision bump. | Add `before_restart` / `after_restart` lists (policy schema change). |
| (e) | `hooks.d` directories (decision 5) | **Unchanged: not ported.** Hooks stay person-installed files under `/etc/overseer/hooks`, named by typed `run_hook` tasks, with the same trust checks. `UPDATE_CLEAN_*` variables and pre/post-restart hook directories do not exist in Rust. Whether any host has files in `/etc/update-clean/hooks.d` was not checked (no host contacted). | Port discovery and the `UPDATE_CLEAN_*` environment. |
| (f) | A hung hook or step (decision 6) | **Never SIGKILLed.** A step with a time limit (hooks, VM and container tasks, unit restarts) gets SIGINT at the limit, SIGTERM one grace period later (`--grace-secs`, 120 s in production), and the job gives up waiting one grace period after that: the job fails with a note saying it was left running, a reaper collects it when it ends, and the queue is free again. The same ladder applies if an interrupt arrives while such a step runs. A step without a limit (the update, apt) still waits for the process after an interrupt. | Wait forever (the old behaviour after SIGTERM), or fail earlier. |

Other choices made in E3 that the list above did not cover:

- **Run lock.** A restart and a reboot take the engine's run lock (`/run/update-clean.lock` by default) for the whole job and refuse with
  the holder's pid while an update holds it; the lock is released when the job ends. (Parity row 11.)
- **Second blocker check.** Explicit: a built-in step `check again that a reboot is still safe` runs after the before-tasks and before any
  graceful stop; only blockers are re-checked, not the verdict id. A blocker found there fails the job after the before-tasks have already
  run: **guests that the before-tasks shut down are not started again** (the after-tasks run only after a real reboot). Owner question below.
- **Order change.** The after-reboot tasks are now armed after the graceful stops, immediately before `systemctl reboot` (they used to be
  armed right after the before-tasks), so a refusal or failure in between never leaves them armed.
- **Services pipeline.** `try-restart -- <unit>` once per unit (one failure named, the rest continue), `require-service` units that were
  active before must be active after (30 s settle, polled), problems make the job Failed with the list in the note. The explicit-units and
  the empty-list requests now share this one path. The script's `last-restart.json` is not written: the job record and log are the record
  (owner decision still open, row 63).
- **Not done in E3:** a restart preview document (rows 84 and section 3 item 8), conformance vectors for restart (no `generate_restart.py`
  exists, so the rig has no mechanism for them yet), `StatusInfo.engine` and `Config.engine` (E4), the verdict's `next_steps` text (E4), the
  daemon sandbox check for `systemctl reboot` with another inhibitor held, and any real-host or disposable-guest run.

### What E4 additionally requires (built 2026-12-06 except the on-host names; see `docs/ENGINE_PORT.md`)

E4 is more than deleting `--engine`:

- **Executor:** remove `Config.engine`, `overseer-exec --engine`, `require_engine`, the `--version` call in `status()`, and the 2.x/3.x gate tests;
  `StatusInfo.engine` (protocol, `crates/overseer/src/lib.rs status`, `app/src/lib/types.ts`) either goes or becomes the engine's own version (a protocol version decision).
- **App probe** (`app/src-tauri/src/probe.rs SCRIPT`): it runs `update-clean --version`, `--restart-report --json` and `--plan --json` over SSH on the host. Without the script the app's plan
  and verdict come only from the daemon's ops; a host without the daemon shows facts only. Related text in `UpdatesTab.svelte` ("needs update-clean 3.x and the daemon") and the tests in
  `probe.rs`, `installer.rs`, `derive.test.ts`.
- **Text in the documents:** `verdict.rs next_steps` ("sudo update-clean --restart ...") is part of the golden vectors and is printed in the apply result block; change both with a recorded
  deliberate difference. The marker line `update-clean-restart:` and `tool`/`version` fields likewise.
- **On-host names:** `/etc/update-clean/policy.conf`, `/run/update-clean.lock`, `/var/log/update-clean/`, `last-run.json`. The shared-lock reason (a scheduled Python run) disappears. The only reader
  found in the owner's Server_Manager repo is prose in `docs/UBUNTU_UPGRADE.md` (no code); outside monitors could not be checked. Keep, or rename with a migration: owner decision.
- **Docs and rules:** `AGENTS.md` (status paragraph), `README.md`, `docs/ENGINE_PORT.md`, `docs/REQUIREMENTS.md` (J6, K3), `deploy/README.md` lines on the host's `update-clean`.
- **Not in E4:** the reference stays in `reference/` as the specification; the Bash tool in Server_Manager stays the owner's; a host's own `update-clean` is never removed by the installer.

### Not determined

- Whether any host has hook files, a scheduled `update-clean` unit, or a monitor reading `last-run.json` (no host was contacted).
- Whether plain `virsh shutdown` and `--mode agent,acpi` behave the same on the owner's guests.
- How `systemctl reboot` behaves from the daemon's service sandbox when another block-mode inhibitor is held.
- Whether `SystemHost::exec`, the inhibitor and the interrupt path work under the installed service sandbox (ENGINE_PORT E2 "Not verified").
- I read test names in the reference and in `exec_flow.rs`, not every test body, and did not re-read `host.rs` internals; those claims rest on `docs/ENGINE_PORT.md`.

## 3. Dashboard controls that are missing, by value

| # | Control | Kind | Slice |
|---|---|---|---|
| 1 | Show the whole plan: holds missing, rc configs (eligible and protected), snap refresh and prune lists with the irreversible warning, firmware updates, DKMS, required services down, GPU findings, violation `hint`, index age, the policy rules that applied | **read-only**, data already in `PlanDoc` | D2 |
| 2 | Last run and last restart: changes, problems, reboot reasons, kernel, firmware pending, log name | **read-only, needs a new typed Operation** (the files are root-only; read through the executor) | D2 |
| 3 | "Check for updates now" (refresh apt's lists, then re-plan) | **new typed Operation** (mutates only apt's lists) | D2 |
| 4 | Run options on an update: safe upgrade, cache clean mode, skip snap, snap prune, rc purge, autoremove, firmware; the same options on Plan so the preview matches | **new typed fields** on `Apply` and `Plan`: **built 2026-12-06** (`RunOptions`, optional and omitted when default, so the wire form of a plain request is unchanged and no protocol bump was needed; options on a package list are refused) | D1 **done** |
| 5 | Fleet policy viewer: file, rules that apply, trust warning, a revision | **read-only, new typed Operation** | D2 |
| 6 | Fleet policy editor: `hold`, `protect`, `forbid`, `limit`, `snap-skip`, `skip-stage`, `require-service`, `needrestart`, `firmware`, `lock-wait`, `graceful`, `graceful-timeout`, `restart-note`, `never-restart`, `log-keep`, `log-max-age-days` | **new typed Operation** with `expect_revision` and the engine's own parser as validator. It edits the guards: admin in the app only, never an agent tier (owner decision); `block-unattended-full-if-pci` regex view only at first | D3 |
| 7 | Held packages: list, add a `hold` rule. Unhold is not an update-clean feature | **built 2026-12-06 as per-device "locked applications"**: a lock is a `hold` rule in a managed block of the policy file plus an immediate `apt-mark hold`, an unlock releases it (never a hold written by hand); typed `GetUpdateSettings`/`SetUpdateSettings` with a content-hash revision, admin only (no agent class), CLI `overseer settings`, MCP read `get_update_settings`, and the Updates tab card; **copying a device's settings and locks to others** is K8 (`docs/SETTINGS_COPY.md`, built against fakes 2026-12-06: names only, each host stamps its own version and date) | D2, D3 |
| 8 | Restart preview document (handlers, guests, tasks, blockers) in the confirm dialog, built by the daemon instead of the browser | **read-only**, new document with E3 | E3 |
| 9 | Before/after tasks for a services restart; `graceful` handler toggles in the Rules tab | needs the E3 decisions (schema change) | E3 |
| 10 | Firmware install | **new typed Operation** with its own gate, per DESIGN section 4; the owner decides whether it exists at all | D4 |
| 11 | Browse and prune past private run logs, retention shown | read-only list plus item 6 for retention | D2 |
| 12 | Schedule builder, replicate between servers | needs a design the owner sees first (K5, K6) | K5 |
