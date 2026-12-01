#!/bin/sh
# A stand-in for ps. Output comes from files in the test directory: ps_comm.txt (one program name per
# line) and ps_cpu.txt (`pcpu name` lines) and ps_args.txt (command lines). Missing files mean an idle host.
DIR=$(dirname "$0")
case "$*" in
  *args*) cat "$DIR/ps_args.txt" 2>/dev/null ;;
  *pcpu*) cat "$DIR/ps_cpu.txt" 2>/dev/null ;;
  *) cat "$DIR/ps_comm.txt" 2>/dev/null ;;
esac
exit 0
