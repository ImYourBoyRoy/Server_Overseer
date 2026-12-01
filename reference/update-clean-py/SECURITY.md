# Security

## Trust model

update-clean runs as **root** and executes `apt-get`, `dpkg`, `apt-mark`, `snap` and
`needrestart`. It makes no network requests of its own and runs no command taken from the policy
file: policy rules only name packages, snaps, stages, version bounds and a hardware regex.

The one exception is **restart hooks**: `update-clean --restart` runs executables from
`/etc/update-clean/hooks.d/{pre,post}-restart.d/` as root, because only a site knows how to shut
some things down. A hook is run only if it is a regular file owned by root, executable and not
writable by group or others, in a directory with the same properties; a symlink or anything else is
refused and blocks the restart. Hooks run only on an explicit `--restart`, never during an upgrade.

What a tampered policy file can do is switch guards off (remove a `hold`, `limit` or the
unattended-upgrade block). Keep `/etc/update-clean/policy.conf` owned by root and not writable by
others; a run warns when it is not. Be aware that a `update-clean.policy` placed *next to the
program* is read when no other policy exists, so install the program in a root-owned directory
(for example `/usr/local/bin`).

Logs are written with mode 0600 in a 0700 directory. They contain package names and versions,
and the output of the commands that ran.

`--yes` runs unattended and auto-approves the plans it displays, including removals that APT
proposes. Use the policy file (`protect`, `hold`, `limit`, `skip-stage`) to bound what unattended
runs may do, and `--plan` to review beforehand.

## Reporting a vulnerability

Please report suspected vulnerabilities privately through GitHub's "Report a vulnerability"
(private security advisory) on this repository rather than a public issue.
