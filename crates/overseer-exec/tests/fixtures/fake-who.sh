#!/bin/sh
DIR=$(dirname "$0")
cat "$DIR/who.txt" 2>/dev/null
exit 0
