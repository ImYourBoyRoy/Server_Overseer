# Policy file reference

A policy file tells update-clean what it must leave alone. Every rule *restricts* the tool; no
rule makes it do something it would not otherwise do, except `hold`, which applies
`apt-mark hold`.

## Where it is read from

The first file that exists wins (files are not merged):

1. `--policy FILE`
2. `$UPDATE_CLEAN_POLICY`
3. `/etc/update-clean/policy.conf`
4. `update-clean.policy` in the same directory as the program

A file named by `--policy` or the environment variable must exist. With none found, the policy
is empty and nothing is restricted. A maintenance run warns when the file is owned by someone
other than root or the running user, or is writable by everyone.

## Syntax

- One rule per line. `#` starts a comment. Values are shell-quoted (`"Tesla P40"`).
- A rule may start with `@hostglob[,hostglob...]`. It then applies only where the short or full
  hostname matches (`fnmatch`, case-insensitive). Rules for other hosts are still validated.
- Package and snap names are `fnmatch` globs. A rule for `libfoo` also matches `libfoo:amd64`.
- Errors are reported as `file:line: message` and exit with code 2 before anything runs.

## Rules

### `hold PKG...`

Installed packages matching these globs are kept under `apt-mark hold`. A run adds any missing
holds (logged) before upgrading; `--plan` lists them under "Holds the policy would add". Because
it is a real APT hold, `apt`, `unattended-upgrades` and other tools respect it as well.

### `limit PKG OPERATOR VERSION`

Before applying, every package the plan would install or upgrade that matches `PKG` is compared
with `VERSION`, using `dpkg --compare-versions`. If the new version is outside the limit, the
run stops with exit code 3 and **nothing is applied**. Operators: `<` `<<` (strictly less),
`<=`, `=`, `==`, `>=`, `>` `>>` (strictly greater), `!=`. Both `limit foo < 7.1` and
`limit foo "<7.1"` work.

A violation does not skip the one package and carry on; it blocks the whole plan, because a
half-applied upgrade is worse than none. To proceed, add a `hold` for the package (it then
stays at its current version) or relax the limit.

### `protect PKG...`

A plan that would remove or purge a matching package is a violation. In the upgrade or
broken-dependency stages it blocks the run (exit 3). In the unused-dependency stage it skips that
stage, leaving everything installed. Residual-config purging never selects protected packages.

### `forbid PKG...`

A plan that would **newly install** a matching package is a violation. Upgrading a package that
is already installed is not affected (use `limit` for that). Use it for "never let this appear",
for example `forbid nvidia-*-open nvidia-*-open-*` on a host whose GPU needs the proprietary
driver. It blocks the run in the upgrade and broken-dependency stages (exit 3).

### `snap-skip NAME...`

These snaps are never refreshed and their disabled old revisions are never removed.

### `skip-stage STAGE...`

Skips whole stages. Valid stages: `upgrade`, `autoremove`, `rc-purge`, `cache-clean`,
`snap-refresh`, `snap-prune`. A skipped stage is not even inspected in `--plan`.

### `require-service UNIT...`

After the upgrade, every listed unit that was **running before the run** must still be running
(a restarted service gets up to 30 seconds to settle). One that is not is a recorded problem (exit
`4`, listed in the summary). A unit that was not running before is noted and not blamed. Use it for
what you cannot afford to lose: Docker, libvirt, the NVIDIA persistence daemon, a fan controller,
`tailscaled`. It checks `systemctl is-active`, nothing more, and runs no command from the file.

### `needrestart list|auto`

`list` (default) suspends needrestart's apt hook during an unattended run, so no dialog appears and
no service is restarted behind your back (a Docker restart stops containers); the services that
still run old code are *reported* at the end. `auto` lets the hook restart them during the run.

### `firmware report|auto|off`

`report` (default) lists the firmware updates fwupd offers and applies none. `auto` installs them
(`fwupdmgr update`); a staged update is reported as a reboot reason. `off` skips the stage. Most
server boards are not covered by fwupd; that is noted, not an error.

### `lock-wait MINUTES`

How long to wait for another package manager (usually `unattended-upgrades`) to release the
dpkg lock before giving up with exit `75`. Default 10; `0` fails immediately.

### `graceful libvirt docker`

Which built-in graceful handlers `update-clean --restart` runs before it restarts: `libvirt` shuts
running guests down (guest agent, then ACPI) and waits; `docker` stops running containers with a
grace period. Neither forces anything: a guest that will not stop aborts the restart. See
[RESTARTS.md](RESTARTS.md).

### `graceful-timeout MINUTES`

How long guests, containers and restart hooks get before the restart is abandoned (default 5).

### `restart-note TEXT`

A sentence shown with every restart verdict (screen, `last-run.json`, `--restart-report --json`).
Use it for what the person or agent acting on the verdict must do first, such as running an
orchestrator's native guest shutdown. Repeatable.

### `never-restart UNIT...`

Units that only a reboot may fix, in addition to the built-in list (systemd, dbus, the network,
the display manager, user sessions). A stale one turns the verdict into "reboot".

### `block-unattended-full-if-pci REGEX`

Optional, and **not** what you want if the goal is unattended full-upgrades everywhere (the
verification checks above are the better safety net). With `--yes` and `full-upgrade`, refuse to run (exit 3) if the regular expression
(case-insensitive) matches the output of `lspci -nn` or `nvidia-smi`. Interactive runs and
`--safe-upgrade --yes` are not affected. This replaces the P40 check hard-coded in 2.x.

### `log-keep N` and `log-max-age-days DAYS`

Log rotation. The command-line options override these; the defaults are 30 and 90. `log-keep`
counts the current run's log.

## Checking a policy

`update-clean --show-policy --policy FILE --host NAME` prints the rules that would apply on host
`NAME` (default: this host) and exits 2 with a `file:line` message if the file is invalid. Use it
to validate a shared fleet file from anywhere before deploying it.

When a plan violates the policy, each violation is followed by a hint, for example
`to keep nvidia-driver-535 at its current version, add the rule: hold nvidia-driver-535`.

## Example

```text
# /etc/update-clean/policy.conf on a GPU host
hold nvidia-* libnvidia-*
limit nvidia-driver-* < 536
protect linux-image-generic
block-unattended-full-if-pci "Tesla P40"
snap-skip firefox
```

More in [`examples/policy/`](../examples/policy/).

## What `limit` cannot do

`limit` inspects the plan APT proposes; it cannot make APT choose a different one. Held packages
are the way to make APT itself keep a version. The recommended pairing is `hold` for what must
stay, plus `limit` as a safety net that stops a run if a hold is ever lost.
