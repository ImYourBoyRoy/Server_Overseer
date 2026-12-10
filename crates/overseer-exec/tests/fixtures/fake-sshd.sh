#!/bin/sh
# A stand-in for `sshd`: only `-t` (check the configuration) is ever run. Records the call; fake.conf can set SSHD_T=bad to make the
# check fail the way a real one does (a line number and a reason on stderr, exit 255).
DIR=$(dirname "$0")
printf 'sshd %s\n' "$*" >> "$DIR/calls.log"
case "$1" in
  -t)
    if grep -Fxq 'SSHD_T=bad' "$DIR/fake.conf" 2>/dev/null; then
      echo "/etc/ssh/sshd_config line 3: Bad configuration option: Bogus" >&2
      echo "/etc/ssh/sshd_config: terminating, 1 bad configuration options" >&2
      exit 255
    fi
    exit 0 ;;
esac
echo "fake sshd: only -t is supported" >&2
exit 2
