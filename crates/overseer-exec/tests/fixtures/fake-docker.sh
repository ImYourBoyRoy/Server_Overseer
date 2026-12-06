#!/bin/sh
# A stand-in for docker: containers_running.txt lists running containers; stop and start edit it (and are logged; reads are not).
# fake.conf can set STUBBORN_CONTAINER=<name> (`stop` leaves it running), STOP_DELAY=<seconds> (`stop` waits first) or DOCKER_PS_FAIL=1.
DIR=$(dirname "$0")
case "$1" in stop|start) echo "docker $*" >> "$DIR/calls.log" ;; esac
STATE="$DIR/containers_running.txt"
touch "$STATE"
case "$1" in
  ps)
    if grep -q '^DOCKER_PS_FAIL=1' "$DIR/fake.conf" 2>/dev/null; then echo "Cannot connect to the Docker daemon" >&2; exit 1; fi
    cat "$STATE" ;;
  stop)
    shift
    delay=$(sed -n 's/^STOP_DELAY=//p' "$DIR/fake.conf" 2>/dev/null | tail -n 1)
    [ -n "$delay" ] && sleep "$delay"
    while [ $# -gt 0 ]; do
      case "$1" in -t) shift 2; continue ;; --) shift; continue ;; esac
      if ! grep -q "^STUBBORN_CONTAINER=$1\$" "$DIR/fake.conf" 2>/dev/null; then grep -vx "$1" "$STATE" > "$STATE.new"; mv "$STATE.new" "$STATE"; fi
      shift
    done ;;
  start) shift; for c in "$@"; do grep -qx "$c" "$STATE" || echo "$c" >> "$STATE"; done ;;
esac
exit 0
