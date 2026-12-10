#!/bin/sh
# A stand-in for journalctl: records the call and serves the last N lines of journal/<unit>.jsonl from the test's own
# directory (`-u UNIT -n N [-p warning] -o json --no-pager`). JOURNAL_FAIL=<unit> in fake.conf makes it exit 1.
DIR=$(dirname "$0")
echo "journalctl $*" >> "$DIR/calls.log"
unit=; n=100; prio=
while [ $# -gt 0 ]; do
  case "$1" in
    -u) unit=$2; shift ;;
    -n) n=$2; shift ;;
    -p) prio=$2; shift ;;
  esac
  shift
done
if grep -q "^JOURNAL_FAIL=$unit\$" "$DIR/fake.conf" 2>/dev/null; then echo "Failed to read the journal" >&2; exit 1; fi
file="$DIR/journal/$unit.jsonl"
[ -f "$file" ] || exit 0
if [ -n "$prio" ]; then
  grep -E '"PRIORITY":"[0-4]"' "$file" | tail -n "$n"
else
  tail -n "$n" "$file"
fi
exit 0
