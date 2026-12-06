# update-clean

Portable Ubuntu/Debian maintenance for APT packages and Snap packages. It repairs package state, previews APT changes, applies upgrades and cleanup, refreshes installed snaps when `snapd` is available, audits package state, and reports reboot requirements.

**Source version:** 2.5.0 (adds disabled Snap revision cleanup; source only, not yet deployed to any host)  
**Deployment status:** (the host-by-host record was removed from this tracked copy because it names real machines; it stays in the owner's Server_Manager repository.)

## Quick start

```bash
# Preview and approve each change interactively
sudo update-clean

# Unattended maintenance, including Snap when installed
sudo update-clean --full --yes

# Keep the upgrade stage from removing installed packages
sudo update-clean --safe-upgrade

# Skip Snap refreshes and old-revision cleanup for one run
sudo update-clean --full --yes --no-snap

# Refresh Snaps but keep disabled old revisions (rollback copies)
sudo update-clean --no-snap-prune
```

`--yes` removes package-manager confirmation prompts and permits non-TTY use. It may still need sudo authorization; for unattended jobs, run as root or configure appropriate non-interactive sudo access. Logs are written under `~/.local/state/update-clean/` (or `/root/.local/state/update-clean/` when run as root).

## What it updates

- APT package indexes and upgrades. `--full` uses `apt-get full-upgrade`; `--safe-upgrade` uses `upgrade --with-new-pkgs`.
- APT unused dependencies (`autoremove --purge`), residual `rc` package configurations, and the downloaded package cache.
- Every installed Snap through `snap refresh`, when the `snap` command and responsive `snapd` service are present. The utility previews with `snap refresh --list`, then checks again after refresh. It does not change Snap channels or remove refresh holds.
- Disabled old Snap revisions. After the refresh stage, it lists every revision `snap list --all` marks `disabled` (superseded, not running; the active revision is never selected), asks for approval, then runs `snap remove NAME --revision=REV` for each. These are the rollback copies snapd keeps (default `refresh.retain=3`), and they commonly hold several GB under `/var/lib/snapd`. Removed revisions can no longer be rolled back to. The utility does not change `refresh.retain`; to cap future retention, an operator can run `sudo snap set system refresh.retain=2`.

APT index refresh uses `--error-on=any`, so a failed repository does not silently leave stale indexes in use for the upgrade stage.

On a host without Snap, it logs that Snap is absent and continues. If the Snap command exists but `snapd` is unavailable, or refreshable snaps remain after a refresh, the run exits with an error so the incomplete result is visible. Review the log and rerun after resolving the cause.

`--yes` accepts the simulated APT repair, upgrade, unused-dependency purge, and residual-configuration purge plans. Read the package lists in the log when investigating a removal. `--full` can remove installed packages when APT requires it; `--safe-upgrade` avoids removals in its upgrade stage. Bootloader residual configurations remain excluded from automatic residual purge.

Unattended `--full` is blocked when a Tesla P40 is detected. Follow the project's P40 driver assessment and pin plan in [`docs/UBUNTU_UPGRADE.md`](../../docs/UBUNTU_UPGRADE.md) before an operator-run upgrade. The utility does not perform Ubuntu release upgrades, update Flatpak packages or device firmware, or reboot the host. It reports a pending reboot when `/var/run/reboot-required` exists.

## Options

| Option | Behavior |
|---|---|
| `--full` | APT `full-upgrade` (default); APT may remove installed packages. |
| `--safe-upgrade` / `--safe` | APT `upgrade --with-new-pkgs`; no upgrade-stage removals. |
| `--clean-cache` | Remove all cached APT package archives (default). |
| `--autoclean` | Remove only obsolete or unavailable APT archives. |
| `--no-snap` | Skip Snap refreshes and disabled-revision cleanup for this run. Both are otherwise enabled by default. |
| `--no-snap-prune` | Refresh Snaps but keep disabled old revisions. |
| `--no-rc-purge` | Skip residual `rc` configuration purging. |
| `--yes` / `--unattended` / `-y` | Auto-approve displayed APT and Snap plans and allow non-TTY operation. |
| `--help`, `--version` | Show usage or source version. |

## Install on another Ubuntu/Debian host

```bash
scp tools/update-clean/update-clean USER@HOST:/tmp/update-clean
ssh USER@HOST 'sudo install -m 0755 /tmp/update-clean /usr/local/bin/update-clean && update-clean --version'
```

From this project, the owner's Server_Manager deploy script copies it to a default set of hosts and to others only when they are named explicitly. Deployment changes installed executables and is separate from editing this source. Password-authenticated deployment uses strict `known_hosts` verification; key-based hosts use their inventory SSH keys.

## Runtime behavior and limitations

- Requires APT 2.1.10 or newer (for `apt-get --error-on=any`), dpkg, and root privileges. Interactive mode requires a terminal; `--yes` supports non-TTY runs.
- Uses `systemd-inhibit` when available to prevent sleep or shutdown during maintenance; it does not reboot.
- Reports held APT packages and asks APT to preserve existing local conffiles in unattended mode.
- Runs `apt-get check` and `dpkg --audit` after package changes; runs `needrestart -r l` when available.
- A successful unattended result with Snap enabled means the package-manager checks passed and no Snap refresh candidates remained. A failed `snap remove` of an old revision is reported and makes the run exit nonzero after the remaining revisions are attempted. Interactive users can decline a Snap plan and still finish the APT maintenance run. The utility does not verify application-level health, GPU workload continuity, service availability, or post-reboot behavior.
- On Tesla P40 systems, unattended full-upgrade is intentionally refused. For the T630, see the current project safety and upgrade-assessment runbooks before changing the proprietary NVIDIA driver or kernel path.

Snap commands follow Canonical's [`Manage updates`](https://snapcraft.io/docs/how-to-guides/manage-snaps/manage-updates/) guidance: `snap refresh --list` previews candidates and `snap refresh` requests a general refresh.
