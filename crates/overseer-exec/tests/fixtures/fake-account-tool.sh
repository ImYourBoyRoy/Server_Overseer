#!/bin/sh
# Stands in for useradd, groupadd, groupdel and systemd-run: records the call, creates nothing. fake.conf can set
# USERADD_FAIL=1 or SYSTEMD_RUN_FAIL=1.
DIR=$(dirname "$0")
CONF="$DIR/fake.conf"
tool=$(basename "$0" .sh)
echo "$tool $*" >> "$DIR/calls.log"
case "$tool" in
  fake-useradd) grep -q '^USERADD_FAIL=1' "$CONF" 2>/dev/null && { echo "useradd: cannot lock /etc/passwd" >&2; exit 1; } ;;
  fake-systemd-run) grep -q '^SYSTEMD_RUN_FAIL=1' "$CONF" 2>/dev/null && { echo "Failed to start transient timer unit" >&2; exit 1; } ;;
esac
exit 0
