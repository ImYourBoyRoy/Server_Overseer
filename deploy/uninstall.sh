#!/bin/bash
# Remove Server Overseer from this host. Stops the services (a running update finishes first), removes the
# binaries and units. State and logs are kept unless --purge is given.
set -euo pipefail
DRY=0; PURGE=0
for a in "$@"; do case "$a" in --dry-run) DRY=1 ;; --purge) PURGE=1 ;; -h|--help) sed -n '2,4p' "$0"; exit 0 ;; *) echo "unknown option: $a" >&2; exit 2 ;; esac; done
say() { printf '%s\n' "$*"; }
run() { if [ "$DRY" = 1 ]; then say "  [dry-run] $*"; else "$@"; fi; }
if [ "$DRY" = 0 ] && [ "$(id -u)" != 0 ]; then say "run as root" >&2; exit 1; fi

say "== stopping services"
run systemctl disable --now overseerd.service || true
run systemctl disable --now overseer-exec.service || true
say "== removing files"
for f in /usr/local/lib/overseer/overseer-exec /usr/local/lib/overseer/overseerd /usr/local/bin/overseer /etc/systemd/system/overseer-exec.service /etc/systemd/system/overseerd.service /usr/local/lib/overseer/README /usr/local/lib/overseer/uninstall.sh /usr/local/lib/overseer/MANIFEST; do
  [ -e "$f" ] && run rm -f "$f"
done
run rmdir /usr/local/lib/overseer 2>/dev/null || true
run systemctl daemon-reload
if [ "$PURGE" = 1 ]; then
  say "== purging state, logs, account"
  run rm -rf /var/lib/overseer /var/lib/overseerd /var/log/overseer
  getent passwd overseer >/dev/null && run userdel overseer || true
  getent group overseer >/dev/null && run groupdel overseer || true
else
  say "kept: /var/lib/overseer (jobs and the policy), /etc/overseer/hooks (your hook scripts), /var/lib/overseerd (audit log), the overseer user and group (use --purge to remove)"
fi
say "Removed. (update-clean and /etc/update-clean are not Overseer's and were left in place.)"
