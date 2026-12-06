#!/bin/sh
# Records `apt-mark <hold|unhold> NAME` in calls.log. FAIL_HOLD=<name> (in fake.conf) makes that name fail;
# FAIL_UNHOLD=<name> makes only `unhold <name>` fail (a mark that cannot be put back);
# MARK_DELAY=<seconds> makes every call take that long, so a test can act while a settings change is in progress.
DIR=$(dirname "$0")
[ -f "$DIR/fake.conf" ] && . "$DIR/fake.conf"
echo "apt-mark $*" >> "$DIR/calls.log"
[ -n "$MARK_DELAY" ] && sleep "$MARK_DELAY"
for a in "$@"; do
  if [ -n "$FAIL_HOLD" ] && [ "$a" = "$FAIL_HOLD" ]; then
    echo "E: Can't select installed nor candidate version from package '$a'" >&2
    exit 100
  fi
done
if [ "$1" = unhold ] && [ -n "$FAIL_UNHOLD" ] && [ "$2" = "$FAIL_UNHOLD" ]; then
  echo "E: could not release $2" >&2
  exit 100
fi
echo "$2 set on hold."
exit 0
