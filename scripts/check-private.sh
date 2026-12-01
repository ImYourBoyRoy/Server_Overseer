#!/bin/bash
# Scan everything git would commit (tracked, plus untracked and not ignored) for private values.
#
# Generic checks always run: private keys, well-known token shapes, home-directory paths, MAC addresses.
# Private checks run when their sources exist on this machine (they are git-ignored and never in CI):
#   config/private-terms.txt              one term per line (names, hosts, addresses); '#' starts a comment
#   ~/.config/overseer/{hosts.yaml,accounts.json}   host ids, addresses and account names the app saved
# Exit 0 = clean, 1 = a match was found, 2 = usage error. Matching lines are printed with their file and
# line number; the private terms themselves are never echoed, only the match location.
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT" || exit 2
[ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ] && { sed -n '2,9p' "$0"; exit 0; }

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
git ls-files -co --exclude-standard -z | while IFS= read -r -d '' f; do [ -f "$f" ] && [ ! -L "$f" ] && printf '%s\0' "$f"; done > "$TMP/files"
[ -s "$TMP/files" ] || { echo "check-private: no files to scan (is this a git checkout?)" >&2; exit 2; }
found=0

scan() { # label, extended regex
  local out; out="$(xargs -0 grep -InE -e "$2" < "$TMP/files" 2>/dev/null | cut -c1-160)"
  if [ -n "$out" ]; then echo "== $1"; echo "$out"; found=1; fi
}

scan "private key" 'BEGIN (RSA |OPENSSH |EC |DSA |PGP )?PRIVATE KEY'
scan "token shape" 'ghp_[A-Za-z0-9]{20}|github_pat_[A-Za-z0-9_]{20}|AKIA[0-9A-Z]{16}|xox[baprs]-[A-Za-z0-9-]{10}|sk-[A-Za-z0-9]{24,}|AIza[0-9A-Za-z_-]{30}'
scan "home-directory path" '/home/[a-z][a-z0-9_-]*/|/Users/[A-Za-z][A-Za-z0-9_-]*/'
scan "MAC address" '\b([0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}\b'

# Private terms: build one fixed-string list, never printed.
: > "$TMP/terms"
[ -f config/private-terms.txt ] && grep -vE '^\s*(#|$)' config/private-terms.txt >> "$TMP/terms"
CFG="${OVERSEER_CONFIG_DIR:-$HOME/.config/overseer}"
if [ -f "$CFG/hosts.yaml" ]; then
  grep -oE '\b([0-9]{1,3}\.){3}[0-9]{1,3}\b|[A-Za-z0-9][A-Za-z0-9_.-]*\.ts\.net' "$CFG/hosts.yaml" >> "$TMP/terms"
  sed -nE 's/^[[:space:]-]*(id|name|host|user|ssh_user|label):[[:space:]]*"?([A-Za-z0-9_.-]{3,})"?[[:space:]]*$/\2/p' "$CFG/hosts.yaml" >> "$TMP/terms"
fi
[ -f "$CFG/accounts.json" ] && python3 - "$CFG/accounts.json" >> "$TMP/terms" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1]))
except Exception:
    sys.exit(0)
for a in d.get("accounts", []):
    for k in ("label", "username"):
        if len(str(a.get(k, ""))) >= 3: print(a[k])
for k in d.get("assign", {}):
    if len(k) >= 3: print(k)
PY
# Drop words too generic to be a signal, and the neutral names the repository uses on purpose.
grep -viE '^(true|false|null|none|root|admin|host|hosts|name|user|ssh|sudo|local|lan|home|alice|builder|fileserver|spare|laptop|primary|alternate|tailscale|192\.168\.1\.0|127\.0\.0\.1|0\.0\.0\.0)$' "$TMP/terms" | sort -u > "$TMP/terms.clean"
if [ -s "$TMP/terms.clean" ]; then
  n="$(wc -l < "$TMP/terms.clean")"
  hits="$(xargs -0 grep -InoiF -f "$TMP/terms.clean" < "$TMP/files" 2>/dev/null | cut -d: -f1,2 | sort -u)"
  if [ -n "$hits" ]; then echo "== private terms ($n checked): matches at"; echo "$hits"; found=1; fi
  echo "check-private: $n private terms checked"
else
  echo "check-private: no private terms found on this machine (generic checks only)"
fi

[ "$found" = 0 ] && echo "check-private: clean ($(tr -cd '\0' < "$TMP/files" | wc -c) files)" || echo "check-private: FOUND private values above" >&2
exit "$found"
