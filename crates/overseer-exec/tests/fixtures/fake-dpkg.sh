#!/bin/sh
# A stand-in for dpkg: records the call and says which package owns a path. fake.conf can set
# OWNER=<package> (default: none, as for a file nobody packaged).
DIR=$(dirname "$0")
echo "dpkg $*" >> "$DIR/calls.log"
for a in "$@"; do path=$a; done
owner=$(sed -n 's/^OWNER=//p' "$DIR/fake.conf" 2>/dev/null | head -n1)
if [ -n "$owner" ]; then echo "$owner: $path"; exit 0; fi
echo "dpkg-query: no path found matching pattern $path" >&2
exit 1
