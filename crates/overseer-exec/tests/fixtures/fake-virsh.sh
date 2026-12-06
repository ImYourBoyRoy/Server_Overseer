#!/bin/sh
# A stand-in for virsh. vms_running.txt lists running guests, one per line. `shutdown NAME` marks a guest
# off unless fake.conf says STUBBORN=NAME; `start NAME` marks it running. Only changes are logged.
DIR=$(dirname "$0")
STATE="$DIR/vms_running.txt"
touch "$STATE"
verb=""
for a in "$@"; do case "$a" in list|shutdown|domstate|start) verb=$a ;; esac; done
for a in "$@"; do name=$a; done
case "$verb" in shutdown|start) echo "virsh $verb $name" >> "$DIR/calls.log" ;; esac
case "$verb" in
  list)
    if grep -q '^VIRSH_LIST_FAIL=1' "$DIR/fake.conf" 2>/dev/null; then echo "error: failed to connect to the hypervisor" >&2; exit 1; fi
    cat "$STATE" ;;
  shutdown)
    if grep -q "^STUBBORN=$name\$" "$DIR/fake.conf" 2>/dev/null; then exit 0; fi
    grep -vx "$name" "$STATE" > "$STATE.new"; mv "$STATE.new" "$STATE"; exit 0 ;;
  domstate) if grep -qx "$name" "$STATE"; then echo running; else echo "shut off"; fi ;;
  start) grep -qx "$name" "$STATE" || echo "$name" >> "$STATE"; exit 0 ;;
esac
exit 0
