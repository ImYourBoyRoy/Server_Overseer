#!/bin/bash
# Install Server Overseer's daemon on this host. Run as root from the unpacked bundle:
#   sudo ./install.sh --admin <user> [--install-engine] [--install-policy] [--engine PATH] [--dry-run]
# Idempotent. Changes only: one system user and group, three binaries, two systemd units, two services.
# It opens no network port and touches no firewall, fan, BMC or VM configuration.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ENGINE=/usr/local/bin/update-clean
ADMINS=()
DRY=0
ALLOW_NO_ENGINE=0
INSTALL_ENGINE=0
INSTALL_POLICY=0

usage() { sed -n '2,6p' "$0"; exit "${1:-0}"; }
while [ $# -gt 0 ]; do
  case "$1" in
    --admin) ADMINS+=("${2:?--admin needs a user name}"); shift 2 ;;
    --engine) ENGINE="${2:?--engine needs a path}"; shift 2 ;;
    --dry-run) DRY=1; shift ;;
    --allow-missing-engine) ALLOW_NO_ENGINE=1; shift ;;
    --install-engine) INSTALL_ENGINE=1; shift ;;
    --install-policy) INSTALL_POLICY=1; shift ;;
    -h|--help) usage 0 ;;
    *) echo "unknown option: $1" >&2; usage 2 ;;
  esac
done

say() { printf '%s\n' "$*"; }
run() { if [ "$DRY" = 1 ]; then say "  [dry-run] $*"; else "$@"; fi; }

if [ "$DRY" = 0 ] && [ "$(id -u)" != 0 ]; then say "run as root: sudo $0 $*" >&2; exit 1; fi

say "== verifying the bundle"
( cd "$HERE" && sha256sum --check --quiet SHA256SUMS ) && say "checksums OK"

say "== update engine"
if [ "$INSTALL_ENGINE" = 1 ]; then
  [ -f "$HERE/engine/update-clean" ] || { say "this bundle has no engine/update-clean" >&2; exit 1; }
  if [ -e "$ENGINE" ] && cmp -s "$HERE/engine/update-clean" "$ENGINE"; then
    say "the installed engine is already this version"
  else
    if [ -e "$ENGINE" ]; then run cp -p "$ENGINE" "$ENGINE.bak-$(date +%Y%m%d%H%M%S)"; say "kept the previous engine as $ENGINE.bak-*"; fi
    run install -m 0755 -o root -g root "$HERE/engine/update-clean" "$ENGINE"
  fi
fi
if [ "$INSTALL_POLICY" = 1 ]; then
  [ -f "$HERE/policy/fleet.policy" ] || { say "this bundle has no policy/fleet.policy" >&2; exit 1; }
  if [ -e /etc/update-clean/policy.conf ]; then
    say "kept the existing /etc/update-clean/policy.conf"
  else
    run install -d -m 0755 -o root -g root /etc/update-clean
    run install -m 0644 -o root -g root "$HERE/policy/fleet.policy" /etc/update-clean/policy.conf
  fi
fi

say "== checks"
if [ "$DRY" = 1 ] && [ "$INSTALL_ENGINE" = 1 ]; then say "engine: will be installed at $ENGINE"
elif [ ! -x "$ENGINE" ]; then
  if [ "$ALLOW_NO_ENGINE" = 1 ]; then say "warning: engine $ENGINE not found; plans and updates will report it unavailable"
  else say "the update engine $ENGINE is not installed (use --engine PATH, or --allow-missing-engine)" >&2; exit 1; fi
else say "engine: $ENGINE ($("$ENGINE" --version 2>/dev/null | head -n 1))"; fi
for a in "${ADMINS[@]:-}"; do [ -z "$a" ] || id -u "$a" >/dev/null 2>&1 || { say "no such user: $a" >&2; exit 1; }; done
command -v systemctl >/dev/null || { say "systemd is required" >&2; exit 1; }

say "== account"
getent group overseer >/dev/null || run groupadd --system overseer
getent passwd overseer >/dev/null || run useradd --system --gid overseer --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin overseer
for a in "${ADMINS[@]:-}"; do [ -z "$a" ] || run usermod --append --groups overseer "$a"; done

say "== files"
run install -d -m 0755 -o root -g root /usr/local/lib/overseer
run install -m 0755 -o root -g root "$HERE/overseer-exec" "$HERE/overseerd" /usr/local/lib/overseer/
run install -m 0755 -o root -g root "$HERE/overseer" /usr/local/bin/overseer
run install -m 0644 -o root -g root "$HERE/overseer-exec.service" "$HERE/overseerd.service" /etc/systemd/system/
run install -m 0644 -o root -g root "$HERE/README.md" /usr/local/lib/overseer/README
run install -m 0755 -o root -g root "$HERE/uninstall.sh" /usr/local/lib/overseer/uninstall.sh
# Hooks are scripts a person puts here (root-owned); a reboot task can run one by name. Created empty, never removed.
run install -d -m 0755 -o root -g root /etc/overseer/hooks
if [ "$DRY" = 0 ]; then
  printf '%s\n' /usr/local/lib/overseer/overseer-exec /usr/local/lib/overseer/overseerd /usr/local/bin/overseer \
    /etc/systemd/system/overseer-exec.service /etc/systemd/system/overseerd.service /usr/local/lib/overseer/README /usr/local/lib/overseer/uninstall.sh > /usr/local/lib/overseer/MANIFEST
fi

say "== services"
run systemctl daemon-reload
run systemctl enable overseer-exec.service overseerd.service
run systemctl restart overseer-exec.service
run systemctl restart overseerd.service

if [ "$DRY" = 0 ]; then
  say "== waiting for the daemon"
  for _ in $(seq 1 30); do [ -S /run/overseerd/overseerd.sock ] && break; sleep 0.5; done
  OVERSEER_SOCKET=/run/overseerd/overseerd.sock /usr/local/bin/overseer status
fi

say ""
if [ "$DRY" = 1 ]; then
  say "Dry run complete: nothing was changed."
else
  say "Installed. Users added to the 'overseer' group need a new login session before they can use it."
  say "Check:     overseer status        Remove: sudo /usr/local/lib/overseer/uninstall.sh   (add --purge to also remove state and logs)"
fi
