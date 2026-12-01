# Restarts: the verdict, and restarting gracefully

update-clean **never restarts or reboots on its own.** It tells you, and anything that ran it,
what the machine needs; acting on that is a separate, explicit step.

## 1. The verdict

After every run, and any time with `--restart-report`, you get one of three answers:

| Verdict | Meaning | `--restart-report` exit |
|---|---|:-:|
| **no restart needed** | Nothing runs old code. | `0` |
| **restart services** | Some services still run old libraries. A service restart fixes it. | `11` |
| **reboot** | A reboot is needed: a newer kernel is installed, a package asked for one, the NVIDIA libraries are newer than the loaded module, firmware is staged, or a service that cannot be restarted safely (systemd, dbus, the network, the display manager, a user session) is stale. | `12` |

Every verdict carries the **reasons**, the **services**, whether a reboot is **safe right now**
(a DKMS module missing for the newest kernel makes it *not* safe: the device would lose its
driver), the running **guests and containers** a reboot would stop first, any **notes** from the
policy (`restart-note`), and the exact **next command**.

It reaches whoever ran the tool in four ways, so a person and an agent each get it in the form
they use:

```bash
update-clean --restart-report                 # a screen for a person
update-clean --restart-report --json          # for a script or an agent
cat /var/log/update-clean/last-run.json       # the "restart" object, after any run
update-clean --yes | tail -1                  # the last line of a run, never coloured:
# update-clean-restart: action=reboot services=docker.service,ssh.service reasons=2 blockers=0
```

JSON (abridged): `{"restart": {"action": "reboot", "reasons": [...], "services": [...],
"reboot_safe": true, "blockers": [], "guests_stopped_first": ["libvirt:macOS"],
"notes": [...], "next_steps": ["sudo update-clean --restart reboot"]}}`.

An agent should treat `action` as the decision, `reboot_safe: false` as "do not reboot", show the
`notes` to the operator, and use `next_steps` verbatim. It must not restart anything unprompted
unless its operator has told it to.

## 2. Acting on it: `--restart`

```bash
sudo update-clean --restart recommended --plan   # preview what would happen (no root needed)
sudo update-clean --restart recommended          # do what the verdict says, after a confirmation
sudo update-clean --restart services --yes       # restart the services; no questions
sudo update-clean --restart reboot               # reboot, gracefully
```

`recommended` follows the verdict (it does nothing when none is needed). `services` restarts the
stale services that are safe to restart and leaves the rest for a reboot. `reboot` reboots.
`--yes` skips the confirmation; the restart is still refused if a hook or health check says no.

The pipeline, in order:

1. **Pre-restart hooks** (below). A failing hook stops everything before anything is touched.
2. **Graceful stops**, for the handlers the policy enables with `graceful`:
   * `libvirt`: every running guest gets `virsh shutdown --mode agent,acpi` (guest agent, then
     ACPI) and is waited for, up to `graceful-timeout` minutes (default 5). A guest that does not
     stop **aborts the restart**: there is no `virsh destroy` and no kill.
   * `docker`: running containers get `docker stop -t <timeout>`, a grace period before any
     SIGKILL. For a services restart this applies only when docker itself is restarting, and the
     containers are started again afterwards. After a reboot they come back through their own
     restart policies.
3. **The restart**: `systemctl try-restart` per service (it never starts a stopped service), or
   `systemctl reboot` (graceful; never a forced power-off). The summary and log are written
   *before* the reboot command.
4. **Services only:** post-restart hooks, then the `require-service` health check.

A reboot is **refused** when the health checks say it is not safe (for example a DKMS module
missing for the newest kernel). `--ignore-blockers` overrides that, deliberately and visibly.

The run is serialised by the same lock as upgrades, logs to the same directory, and writes
`last-restart.json` (not `last-run.json`, which stays the record of the last upgrade).

## 3. Hooks: for what only your site knows how to stop

Some things need their own shutdown path: a database, a queue, or guests that need a *guest-native*
shutdown (SSH or WinRM) rather than ACPI. Put executable scripts in:

```
/etc/update-clean/hooks.d/pre-restart.d/    run before anything is stopped, in name order
/etc/update-clean/hooks.d/post-restart.d/   run after a services restart
```

(`--hooks-dir` or `$UPDATE_CLEAN_HOOKS_DIR` points somewhere else.) A hook receives
`UPDATE_CLEAN_ACTION` (`reboot` or `services`), `UPDATE_CLEAN_PHASE`, `UPDATE_CLEAN_SERVICES`,
`UPDATE_CLEAN_TIMEOUT` (seconds) and `UPDATE_CLEAN_HOST`. Its output is shown and logged. A pre
hook that exits non-zero, or runs past the timeout, **aborts the restart**; a failing post hook is
a recorded problem.

Hooks are the one place a command comes from outside the program, so they are held to a standard:
each hook must be a **regular file owned by root, executable, and not writable by group or
others**, in a directory that is also root-owned and not writable by others. A symlink, or any
other hook, is refused and **blocks the restart** (`--plan` shows it under "Refused"). Backup
files (`~`, `.bak`, `.dpkg-old`...) and dotfiles are skipped. The policy file itself still runs no
commands. Examples: [examples/hooks/](../examples/hooks/).

## 4. Guests that need a native shutdown

The built-in libvirt step uses the guest agent and ACPI, which suit most guests. For guests that
need their own shutdown path (macOS and Windows guests driven over SSH or WinRM, say), that path
usually lives on the orchestrator that manages them, not on the host. Keep it there and let the
verdict point at it with a policy note:

```text
@builder  restart-note "Before rebooting, shut win-guest and macOS down natively with vm-shutdown --execute."
@builder  graceful libvirt
```

The note travels with every verdict (screen, JSON, `last-run.json`), so the person or agent reading
"reboot recommended" also reads what to run first, and `graceful libvirt` is the safety net: if the
guests are already off it does nothing, and if one is still running it shuts it down gracefully or
stops the reboot.

## Policy rules

| Rule | Effect |
|---|---|
| `graceful libvirt docker` | Which built-in graceful handlers `--restart` runs. |
| `graceful-timeout MINUTES` | How long guests, containers and hooks get (default 5). |
| `restart-note TEXT` | Shown with every verdict. Repeatable. |
| `never-restart UNIT...` | Units that only a reboot may fix, in addition to the built-in list. |
