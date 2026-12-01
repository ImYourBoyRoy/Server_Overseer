# Running update-clean unattended

`update-clean --yes` is built to run with nobody watching: nothing it runs can wait on a prompt,
it verifies the result, and it reports what needs a reboot instead of rebooting.

## Schedule it

Install the example units and enable the timer:

```bash
sudo install -m 0644 examples/systemd/update-clean.service examples/systemd/update-clean.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now update-clean.timer
systemctl list-timers update-clean.timer        # when is the next run?
sudo systemctl start update-clean.service       # run it now
```

The service is a `oneshot` that exits with update-clean's exit code, so a run that was blocked by
the policy (`3`), finished with problems (`4`) or could not get the package lock (`75`) is a
**failed unit** and shows in `systemctl --failed`. `KillMode=process` and `SendSIGKILL=no` mean a
stop or a timeout never kills apt or dpkg mid-transaction.

## What an unattended run does and never does

| It does | It never does |
|---|---|
| `full-upgrade`: kernels, Docker, containerd, libvirt, QEMU, drivers, firmware packages | Reboot the machine |
| Check the plan against the policy before applying (exit `3`, nothing applied, on a violation) | Prompt: debconf, conffile, ucf, needrestart and apt-listchanges dialogs are all off, and child processes get no terminal input |
| Prove the result: DKMS modules are built for the newest kernel, `require-service` units are still running, GPUs still answer | Restart services behind your back (unless `needrestart auto`) |
| Report the reboot, with every reason, and the services still running old code | Flash firmware (unless `firmware auto`) |
| Remove old kernels and unused packages; clean disabled snap revisions | Take a package that the policy `protect`s or `forbid`s |

A health failure after the upgrade (a service that stopped, a missing DKMS module, a lost GPU) does
not roll anything back, but it is a recorded problem: exit `4`, a failed unit, and a line in
`last-run.json`. A pending reboot is **not** a failure; it is reported in the result block and in
`reboot.required` / `reboot.reasons` of the summary.

## unattended-upgrades is probably already running

Ubuntu installs `unattended-upgrades` and enables it. On a stock host it runs daily around
06:00-07:00 UTC, installs security *and* `-updates`, removes unused kernels and dependencies, and
does **not** reboot (`Automatic-Reboot "false"`). Check yours:

```bash
systemctl list-timers apt-daily-upgrade.timer
grep -v '^\s*//' /etc/apt/apt.conf.d/50unattended-upgrades | grep -E 'Automatic-Reboot|Remove-Unused|updates'
```

It does not read the update-clean policy and cannot check DKMS, services or GPUs, and it never
tells you why a reboot is needed. Two ways to run both:

**Keep both (the default).** unattended-upgrades patches at dawn; update-clean runs at 03:30 and
does the rest. If they ever overlap, update-clean waits for the dpkg lock instead of failing:
`lock-wait` in the policy (default 10 minutes) sets how long. This is the least change.

**Make update-clean the only updater** (recommended for hosts with GPUs, VMs or containers, where
the policy and the health checks matter). Turn off the daily unattended upgrade once update-clean's
timer is installed and has run successfully:

```bash
sudo systemctl disable --now apt-daily-upgrade.timer      # stop unattended-upgrades' daily run
# keep apt-daily.timer: it only refreshes package lists
# to go back:  sudo systemctl enable --now apt-daily-upgrade.timer
```

Do it only after update-clean is scheduled and verified, or the host stops patching itself.

## Monitoring

- **Exit code / unit state:** `systemctl is-failed update-clean.service`.
- **Last run:** `/var/log/update-clean/last-run.json` (mode 0600, root). Useful fields: `ok`,
  `exit_code`, `problems`, `changes`, `reboot.required`, `reboot.reasons`, `restart_services`,
  `kernel.running` and `kernel.newest_installed`, `firmware_pending`.
- **Before a run:** `update-clean --plan` (no root needed) exits `10` when something is pending.

## A person or an agent reading the result

The verdict is built to be read by whoever started the run:

```bash
sudo update-clean --yes | tail -1
# update-clean-restart: action=reboot services=docker.service reasons=2 blockers=0
update-clean --restart-report --json      # exit 0 none, 11 restart services, 12 reboot
```

`last-run.json` has the same data under `restart` (`action`, `reasons`, `services`, `reboot_safe`,
`blockers`, `guests_stopped_first`, `notes`, `next_steps`). Acting on it is
`update-clean --restart ...`: see [RESTARTS.md](RESTARTS.md).

## Reboots

A reboot is a decision, not a side effect. update-clean tells you when one is needed and why
(a new kernel is installed, a package asked for one, the NVIDIA libraries are newer than the loaded
module, firmware is staged). When the DKMS check passed, the new kernel's driver is already built,
so it is safe to reboot into it. Reboot in your own maintenance window, then check `nvidia-smi` and
your services.
