#!/bin/sh
# A stand-in for systemctl: records every call, and answers show, cat and daemon-reload from files in
# the test's own directory. fake.conf can set OVERSEERD_DOWN=1, RELOAD_FAIL=1, IGNORE_DROPIN=1, MISSING=<unit>,
# REBOOT_FAIL=1 (`reboot` exits 1), FAIL_RESTART=<unit> (`try-restart` of it exits 1), BREAK_AFTER=<unit> (after a `try-restart`
# of it, `is-active` reports it as failed) or INACTIVE=<unit> (`is-active` reports it as failed).
DIR=$(dirname "$0")
CONF="$DIR/fake.conf"
echo "systemctl $*" >> "$DIR/calls.log"
verb=$1
case "$verb" in
  is-active)
    if grep -q '^OVERSEERD_DOWN=1' "$CONF" 2>/dev/null; then exit 3; fi
    rc=0
    for u in "$@"; do
      case "$u" in is-active|-*) continue ;; esac
      if grep -q "^INACTIVE=$u\$" "$CONF" 2>/dev/null; then echo failed; rc=3; else echo active; fi
    done
    exit $rc ;;
  try-restart)
    for a in "$@"; do unit=$a; done
    if grep -q "^FAIL_RESTART=$unit\$" "$CONF" 2>/dev/null; then echo "Job for $unit failed" >&2; exit 1; fi
    if grep -q "^BREAK_AFTER=$unit\$" "$CONF" 2>/dev/null; then echo "INACTIVE=$unit" >> "$CONF"; fi
    exit 0 ;;
  reboot)
    if grep -q '^REBOOT_FAIL=1' "$CONF" 2>/dev/null; then echo "Failed to reboot" >&2; exit 1; fi
    exit 0 ;;
  daemon-reload)
    if grep -q '^RELOAD_FAIL=1' "$CONF" 2>/dev/null; then echo "Failed to reload daemon" >&2; exit 1; fi
    exit 0 ;;
  show|cat)
    for a in "$@"; do unit=$a; done
    drop="$DIR/units/$unit.d/overseer.conf"
    if grep -q "^MISSING=$unit\$" "$CONF" 2>/dev/null; then
      [ "$verb" = show ] && { echo "LoadState=not-found"; exit 0; }
      exit 1
    fi
    if [ "$verb" = show ]; then
      echo "LoadState=loaded"
      echo "Description=Fake $unit"
      echo "ActiveState=active"
      echo "SubState=running"
      echo "UnitFileState=enabled"
      echo "FragmentPath=/lib/systemd/system/$unit"
      if [ -f "$drop" ] && ! grep -q '^IGNORE_DROPIN=1' "$CONF" 2>/dev/null; then echo "DropInPaths=$drop"; else echo "DropInPaths="; fi
      echo "Documentation=man:fake(8) https://example.invalid/doc"
      echo "Triggers="
      echo "TriggeredBy="
      echo "ActiveEnterTimestamp=Mon 2026-11-30 06:00:00 UTC"
    else
      echo "# /lib/systemd/system/$unit"
      echo "[Unit]"
      echo "Description=Fake $unit"
      if [ -f "$drop" ]; then echo; echo "# $drop"; cat "$drop"; fi
    fi
    exit 0 ;;
esac
exit 0
