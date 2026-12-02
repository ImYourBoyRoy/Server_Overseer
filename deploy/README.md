# Server Overseer daemon (install bundle)

Three programs, two services, one system account. Nothing else on the host changes.

| Piece | Runs as | Does |
|---|---|---|
| `overseer-exec` | root | the only part that changes the machine; accepts a fixed list of typed operations over a unix socket from the `overseer` user only; runs the update engine |
| `overseerd` | `overseer` (sandboxed, unix sockets only) | decides who may call (members of the `overseer` group, and root), audits every state-changing request, forwards to the executor |
| `overseer` | the caller | the command line; `overseer bridge` relays the protocol over SSH for remote apps |

No network port is opened and no firewall rule is touched. Remote clients reach the daemon through SSH
(`ssh host overseer bridge`), so access is controlled by SSH keys plus membership in the `overseer` group.

## Install, check, remove

```bash
sudo ./install.sh --admin <your-user> --install-engine --install-policy   # add --dry-run to see every step first
overseer status                              # new login session needed for group membership
sudo ./uninstall.sh                          # keeps jobs and audit log; --purge removes them
```

The engine is `update-clean` at `/usr/local/bin/update-clean` (override with `--engine`). `--install-engine` installs the bundled
3.x engine (keeping any existing one as `.bak-*`); `--install-policy` installs the fleet policy only if the host has none.

## Policy: busy rules and before/after reboot tasks

The host keeps one policy (`/var/lib/overseer/policy.json`, root only, with a revision number). The daemon enforces it:

- **Busy rules** decide what counts as work in progress (watched program names, any program over a CPU threshold, running
  VMs, logins). With the rule set to *block*, a reboot or service restart is refused while the host is busy, whoever asks.
- **Before-reboot tasks** run in order, then the engine reboots: wait until idle, shut down VMs (asked to stop and waited
  for, never forced), stop containers, run a hook. A failed task stops the reboot unless it is set to carry on.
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

## Safety properties

- State-changing requests are written to `/var/lib/overseerd/audit.jsonl` (inside the daemon's own state directory: a hardened host can make `/var/log` unreachable for service accounts, which refused every change on one host until this moved) before they are forwarded; if the
  log cannot be written, they are refused.
- One job at a time. `overseer hold` refuses new jobs. `overseer interrupt` sends SIGINT, then SIGTERM after
  120 s; nothing is ever SIGKILLed.
- Individual package updates are limited to packages in the current plan, never remove anything, and never
  touch packages outside the plan. A reboot needs the id of the verdict you reviewed.
- Stopping `overseer-exec` waits for a running job (`TimeoutStopSec=30min`); it does not kill it.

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
