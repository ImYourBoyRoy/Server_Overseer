# Stopping a host's virtual machines cleanly before a restart

For a host that runs libvirt guests (a build host, say). The aim: rebooting the host never power-cuts a guest.
Nothing here forces anything: no `virsh destroy`, no killing QEMU, no host-reboot fallback (hard rule 4).
Real host names, guest names and addresses belong in the private runbooks under `docs/rollouts/`, not here.

## What is true of guests

- **Windows guests** honour libvirt's shutdown request (an ACPI power-button press), so the policy task
  “Shut down virtual machines” works for them.
- **macOS guests on QEMU do not.** The ACPI request is ignored or takes minutes, and the guest agent is not usable
  there. The reliable way is a native shutdown from *inside* the guest (`shutdown -h now` over SSH), then a check that
  libvirt reports `shut off`.
- **Transient CI guests** (created per run) are never stopped by hand. Wait for the run to end; they disappear on their own.
- **`libvirt-guests.service`**, if enabled without `ON_SHUTDOWN` set, would by default *suspend* (save) any guest still
  running when the host goes down. Saving a macOS guest that way is not something to rely on; the native shutdown must
  come first so the unit finds nothing running. Setting `ON_SHUTDOWN=shutdown` in `/etc/default/libvirt-guests` as a
  backstop is the owner's decision; it is not made for you.

## The order (stop at the first failure; the reboot is then not started)

1. **Quiet check.** No queued or running CI job, no lease, no transient guest. Read-only, from the account that owns the
   CI service (it talks to a user service, which a root hook cannot reach).
2. **Stop the guests natively** (hook `stop-guests`): the guest-shutdown tool runs as its owner, in parallel for every
   guest, and the hook polls libvirt until each reads `shut off` (up to 120 s). At most one further ACPI request.
3. **Guard** (hook `guard-guests-off`): a check that exits non-zero if any guest is still running. It stops nothing.
4. Only then the engine's own graceful step and the reboot.

## Wiring it with Overseer

The hooks are scripts a person with root installs; the policy can only name them. Templates, with no secret in either:

| File | Role |
|---|---|
| `deploy/hooks/stop-guests.example` | Edit the owner and the tool path, install as `stop-guests`. Runs the guest-shutdown tool as its owner and waits for `shut off`. |
| `deploy/hooks/guard-guests-off` | Install as-is. Fails the reboot while any guest runs. |

```bash
sudo install -d -m 0755 /etc/overseer/hooks
sudo install -m 0755 -o root -g root deploy/hooks/guard-guests-off /etc/overseer/hooks/guard-guests-off
sudo install -m 0755 -o root -g root stop-guests /etc/overseer/hooks/stop-guests   # your edited copy
```

Then, on the Rules tab (or with `overseer task add`), before the reboot, in this order: **Run a hook** `stop-guests`
(allow 10 minutes), then **Run a hook** `guard-guests-off`. After the reboot, **Start virtual machines** with no names
starts the ones that were running. Guests set to autostart come back by themselves.

The guest credentials stay with the guest-shutdown tool's owner (a vault or environment of that account). They never
enter the daemon, a policy, an argv or a log.

## After the host is back

`virsh -c qemu:///system list --all` (autostart guests are up; ones that are off by design stay off), then the CI
service's own health check. If a production guest comes up after an unclean stop, say so in the report.

## Not verified here

- The templates were exercised against a fake `virsh` only; neither is installed on any host.
- Whether `libvirt-guests` would really suspend a macOS guest (unset `ON_SHUTDOWN` implies it).
- Whether the guest-shutdown tool's Windows path still works after recent guest changes.
- Whether the CI service clears leftover run directories after a host reboot mid-run (check its fleet view afterwards).
