#!/bin/sh
DIR=$(dirname "$0")
[ -f "$DIR/fake.conf" ] && . "$DIR/fake.conf"
if [ "$1" = "-s" ]; then
  for a in "$@"; do case "$a" in -*|install|Debug::NoLocking=1) ;; *) echo "Inst $a [1] (2 Fake [amd64])" ;; esac; done
  [ "$SIM_REMOVE" = 1 ] && echo "Remv oldlib [1]"
  [ "$SIM_EXTRA" = 1 ] && echo "Inst extradep [1] (2 Fake [amd64])"
  exit 0
fi
echo "apt $*" >> "$DIR/calls.log"
echo "Setting up packages"
exit "${APT_EXIT:-0}"
