#!/bin/sh
# A stand-in for docker: containers_running.txt lists running containers; stop and start edit it (and are logged; reads are not).
DIR=$(dirname "$0")
case "$1" in stop|start) echo "docker $*" >> "$DIR/calls.log" ;; esac
STATE="$DIR/containers_running.txt"
touch "$STATE"
case "$1" in
  ps) cat "$STATE" ;;
  stop)
    shift
    while [ $# -gt 0 ]; do case "$1" in -t) shift 2; continue ;; --) shift; continue ;; esac; grep -vx "$1" "$STATE" > "$STATE.new"; mv "$STATE.new" "$STATE"; shift; done ;;
  start) shift; for c in "$@"; do grep -qx "$c" "$STATE" || echo "$c" >> "$STATE"; done ;;
esac
exit 0
