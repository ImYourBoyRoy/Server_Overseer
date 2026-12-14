# Server Overseer daemon (install bundle)

Three programs and two services. Nothing else on the host changes, and **an account is created only if you choose that**.

| Piece | Runs as | Does |
|---|---|---|
| `overseer-exec` | root | the only part that changes the machine; accepts a fixed list of typed operations over a unix socket from the service account (and root) only |
| `overseerd` | the service account you chose (sandboxed, unix sockets only) | decides who may call (the users and groups you allowed, and root), audits every state-changing request, forwards to the executor |
| `overseer` | the caller | the command line; `overseer bridge` relays the protocol over SSH for remote apps |

No network port is opened and no firewall rule is touched. Remote clients reach the daemon through SSH
(`ssh host overseer bridge`), so access is SSH keys plus being on the daemon's allow list.

## Choosing the account

Which account the daemon runs as is your decision; the installer has no silent default. It asks in a terminal and stops in
a script until you pass one of:

| Option | Meaning |
|---|---|
| `--run-as USER` | run as an account that already exists (a service account, or your own). Nothing about it is changed, and Overseer never removes it. |
| `--create-account [NAME]` | create a dedicated system account and a group of the same name (default name `overseer`): no login, no home. Refused if the name, or a group of that name, already exists. |

Who may call the daemon is separate: `--allow-user USER` and `--allow-group GROUP` (repeatable, existing names only). The
installer never adds anyone to any group, creates no group but the new account's own, and the daemon socket accepts any local
connection but answers only an allowed user (checked from the kernel's peer credentials). With neither option, the person who
ran `sudo` is allowed, and it says so. `overseer status` shows the account, its groups, whether the installer created it, and who may
call the daemon; the app shows the same under "Runs as" and "May call it".

The choice is recorded in `/etc/overseer/install.json` (root-owned, no secrets). A later plain `sudo ./install.sh` upgrades in
place and keeps that account.

### Changing the account or the allow list later

No uninstall is needed. The daemon reads who may call it from that record every time someone connects (it trusts the file only
because root owns it and nobody else can write it), so an access change takes effect at once and needs no restart:

```bash
overseer access show
overseer access add --user alice --group ops        # add; `remove` and `set` work the same way
overseer account show                               # which account, its groups, what it replaced, any note
overseer account switch --run-as other-account --yes    # an account that exists; it is not modified
overseer account switch --create svc-overseer --yes     # create a dedicated account and group of that name
```

The app's Account panel and the MCP tools `request_set_access` / `request_switch_account` (always approved by a person) do the
same. A switch rewrites the two units from templates kept in `/usr/local/lib/overseer/`, restarts both a few seconds later, and
**undoes itself** if the daemon does not answer under the new account; `overseer account show` then carries a note saying so.
Refused: an unknown user or group, `root` as the account, a name that already exists when you asked to create it, a change that
would lock the caller out, and any change while a job runs. The previous account is left on the host and never removed
automatically (uninstall removes only an account the installer created, and only when nothing else uses it).

## Install, check, remove

```bash
sudo ./install.sh --create-account --allow-user <your-user>        # or: --run-as <existing-account> ...
sudo ./install.sh --run-as <existing-account> --allow-user <your-user> --dry-run   # see every step first
overseer status
sudo ./uninstall.sh                          # keeps jobs, audit log and the account
sudo ./uninstall.sh --purge                  # also removes jobs, audit log and logs
sudo ./uninstall.sh --remove-account         # also removes the service account and group (see below)
```

`--install-policy` installs the bundle's fleet policy at `/etc/update-clean/policy.conf` only if the host has none (the native
engine reads it there). The bundle contains no Python and no `update-clean`, and no operation needs the host's own `update-clean` any more:
restart and reboot run natively too (E3), honouring the policy's `graceful` and `graceful-timeout` rules.

### Removing the account

`--remove-account` (which implies `--purge`, because the account owns the audit log) removes the service account **only if**
all of these hold, and tells you which one failed otherwise:

- the install record says the installer created it (an account that existed before, such as yours, is never removed);
- it has no running process, owns no file outside Overseer's folders, runs no other service, has no crontab and is not named in sudoers;
- for the group: no other user has it as their main group, nobody else is a member, and it owns no other files.

In a terminal it asks "Remove the NAME service account and the GROUP group, and Overseer's state and logs?"; a script adds
`--yes`. If the account is kept, everything else is still removed and the exit status is 3.

## Tests

`deploy/tests/installer.sh` runs both scripts against shimmed `useradd`, `userdel`, `systemctl` and friends on a fake account
database in a temp directory. It touches no real account or service.

## Policy: busy rules and before/after reboot tasks

The host keeps one policy (`/var/lib/overseer/policy.json`, root only, with a revision number). The daemon enforces it:

- **Busy rules** decide what counts as work in progress (watched program names, any program over a CPU threshold, running
  VMs, logins). With the rule set to *block*, a reboot or service restart is refused while the host is busy, whoever asks.
- **Before-reboot tasks** run in order, then the engine reboots: wait until idle, shut down VMs (asked to stop and waited
  for, never forced), stop containers, run a hook. A failed task stops the reboot unless it is set to carry on.
- **Service protection rules (`services/3`).** The owner's own rules (`overseer service protect add ...`, or the app's Rules tab) live under a `services` key of the same file. The key is **written only when there is at least one rule**, so a policy without rules is exactly what an older daemon reads. **Downgrade note:** an older daemon (before `services/3`) refuses a `policy.json` that has a `services` key, so remove the rules (`overseer service protect remove ...`) before installing an older bundle. The approval book (`modes`) also gained a `service` mode that an older binary drops when it rewrites the book; the missing mode reads back as ask, which is the safe side.
- **Services on several servers (`services/2`).** The app's fleet bulk form ("Change a service...") sends the same one typed `ServiceControl` to each server it chose, after a `ReadUnit` there. It needs `services/2`; a host that advertises only `services/1` is skipped as an older daemon, and a guarded or blocked unit is never changed this way. Nothing about the install changes: no new unit, port or account (built against fakes only, never run on a real host).
- **After-reboot tasks** are armed just before the reboot. When the executor starts and the boot id has changed, they run
  once as a job named "after-reboot tasks" (start VMs or containers, run a hook). A reboot that fails disarms them.
- A **hook** is an executable in `/etc/overseer/hooks/`, owned by root and not writable by anyone else. The policy can only
  name one; the protocol cannot create one. Everything checkable (a missing or unsafe hook) is checked before the reboot starts.

Read and change it with `overseer policy show --json`, `overseer policy set --file F`, `overseer task add|remove|enable|disable`
and `overseer busy`. See `docs/POLICY.md`.

## Editing units

`overseer` operations `read_unit`, `set_override` and `remove_override` (used by the app's Settings tab) never rewrite a packaged unit.
They write `/etc/systemd/system/<unit>.d/overseer.conf`, containing only allow-listed settings (timer schedule, restart policy,
timeouts, memory and CPU limits; never `ExecStart` or `Environment`), then run `systemctl daemon-reload` and check that systemd
loaded it, undoing the change if not. A file of that name that Overseer did not write is never replaced. Protected units
(SSH, networking, the fan controller, Overseer itself) are refused. Remove the override to return to the packaged settings.

## Update settings (`overseer settings`)

A device's update settings and application locks live in a block this tool owns inside the policy file; everything outside the
block is the owner's and is kept byte for byte, including its line endings (a CRLF file stays CRLF; the block uses the file's
dominant ending). A change takes the package marks (`apt-mark hold`/`unhold`) first and replaces the file last, and it is bounded
in time so it always ends before the daemon's 600 s request limit: planning 120 s, all marks together 270 s (each mark 90 s),
and a separate 120 s to put marks back after a failure, 550 s at most with the stop-and-wait of an overrunning mark. A change that
runs out is refused, its marks are undone, and anything the undo could not reach is named in the error. Job records and logs
are not pruned (see `docs/DESIGN.md`, open questions: job and log retention).

## Safety properties

- State-changing requests are written to `/var/lib/overseerd/audit.jsonl` (inside the daemon's own state directory: a hardened host can make `/var/log` unreachable for service accounts, which refused every change on one host until this moved) before they are forwarded; if the
  log cannot be written, they are refused.
- One job at a time. `overseer hold` refuses new jobs (`overseer resume` accepts them again). `overseer interrupt` sends SIGINT, then SIGTERM after
  120 s; nothing is ever SIGKILLed. The global `--json` flag works on every command: `hold`, `resume` and `interrupt` print the daemon's
  reply (`{"kind": "done"}`) on stdout, and in text mode say what they did on stderr; `access show --json` prints the same account
  document as `access set|add|remove --json` and `account show --json` (`{"kind": "account", "account": {"allowed_users": [...], ...}}`;
  before 2026-12-06 it printed a bare `{"users", "groups"}` object).
- Individual package updates are limited to packages in the current plan, never remove anything, and never
  touch packages outside the plan. A reboot needs the id of the verdict you reviewed.
- Stopping `overseer-exec` waits for a running job (`TimeoutStopSec=30min`); it does not kill it.
- Read commands the executor runs (package queries, `systemctl` reads, `apt-mark showhold`) are bounded: output is clipped at 4 MiB and
  a command that overruns its time limit is sent SIGINT, then SIGTERM after 10 s, and is then left running (a reaper task collects it
  when it ends) rather than killed. A source scan in `crates/overseer-exec/tests/exec_flow.rs` fails if any executor source mentions a forced stop.
- `overseer log` prints a job's whole log in bounded chunks (at most 2000 lines or 128 KiB per reply, lines longer than 8 KiB are clipped
  with a marker); a reply's `done` is true only when the job has ended and no more log is left to read. Text that came from a server
  (log lines, verdicts, schedule notes) is shown with control characters escaped, so a hostile package description cannot drive your terminal.
- `overseer mcp` drops any single input line over 1 MiB with a JSON-RPC error and keeps serving.
- A failed installer run that already created the account leaves the install record behind, so re-running it finishes the job; the
  record is written as soon as the account exists, before any file is installed.

## Signing the bundle

`build-bundle.sh` signs `SHA256SUMS` when a release key exists at `~/.config/overseer/signing/release_ed25519` (or the file
named by `OVERSEER_SIGNING_KEY`; `OVERSEER_NO_SIGN=1` skips it). Create one with
`ssh-keygen -t ed25519 -C overseer-release -f ~/.config/overseer/signing/release_ed25519` and keep it out of this repository.
The desktop app pins the public half in `~/.config/overseer/release_signers`
(`overseer-release namespaces="overseer-bundle" ssh-ed25519 AAAA…`): with that file present it installs only a bundle whose
files match the checksum list and whose list carries a valid signature from that key. Hosts still check the checksums;
the signature is verified on the machine that holds the key, before anything is sent.

## Hooks

`hooks/` holds two templates for stopping a host's virtual machines cleanly before a restart: `guard-guests-off` (a check,
install as is) and `stop-guests.example` (edit, then install). Neither is installed by `install.sh`; see `../docs/HOST_SHUTDOWN.md`.
