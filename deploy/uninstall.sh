#!/bin/bash
# Remove Server Overseer from this host:  sudo uninstall.sh [--purge] [--remove-account] [--yes] [--dry-run]
# Stops the services (a running update finishes first), removes the binaries and units. State, logs and your hook scripts
# are kept unless asked for. Exit status 3 means everything else was removed but the account was kept (see why above it).
#   --purge           also remove Overseer's state and logs (/var/lib/overseer, /var/lib/overseerd, /var/log/overseer).
#   --remove-account  also remove the service account and group, but only when Overseer created them and nothing else on the
#                     host uses them. Implies --purge (the account owns the audit log). An account that already existed
#                     before Overseer, such as your own, is never removed.
#   --yes             answer the account confirmation for a script; without it the question is asked in a terminal.
set -euo pipefail
R="${OVERSEER_FS_ROOT:-}"   # prefix for the script's own tests; never set it on a real host
LIB="$R/usr/local/lib/overseer"; BINDIR="$R/usr/local/bin"; UNITDIR="$R/etc/systemd/system"; ETC="$R/etc/overseer"
RECORD="$ETC/install.json"
DRY=0; PURGE=0; RMACCT=0; YES=0
for a in "$@"; do
  case "$a" in
    --dry-run) DRY=1 ;; --purge) PURGE=1 ;; --remove-account) RMACCT=1; PURGE=1 ;; --yes) YES=1 ;;
    -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done
say() { printf '%s\n' "$*"; }
run() { if [ "$DRY" = 1 ]; then say "  [dry-run] $*"; else "$@"; fi; }
if [ "$DRY" = 0 ] && [ "$(id -u)" != 0 ]; then say "run as root" >&2; exit 1; fi

rec_field() { [ -f "$RECORD" ] && sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p" "$RECORD" | head -n 1 || true; }
rec_bool() { [ -f "$RECORD" ] && sed -n "s/.*\"$1\":\\(true\\|false\\).*/\\1/p" "$RECORD" | head -n 1 || true; }
ACCT="$(rec_field user)"; GRP="$(rec_field group)"; MODE="$(rec_field mode)"
UCREATED="$(rec_bool user_created)"; GCREATED="$(rec_bool group_created)"

# ---- may the account go at all? (decided, and confirmed, before anything is changed) -------------------------------------
WANT_ACCT_REMOVAL=0
if [ "$RMACCT" = 1 ]; then
  if [ -z "$ACCT" ] || [ "$MODE" != created ] || [ "$UCREATED" != true ]; then
    if [ -n "$ACCT" ]; then say "account: not removed. '$ACCT' was not created by Overseer, so it is never removed."
    else say "account: not removed. There is no install record naming an account Overseer created."; fi
    ACCOUNT_NOTE=1
  elif ! getent passwd "$ACCT" >/dev/null 2>&1; then
    say "account: '$ACCT' no longer exists; nothing to remove."
  elif [ "$(id -u "$ACCT")" -ge 1000 ]; then
    say "account: not removed. '$ACCT' has a regular user id, which a service account made by Overseer never has."
    ACCOUNT_NOTE=1
  else
    WANT_ACCT_REMOVAL=1
    q="Remove the $ACCT service account"; [ "$GCREATED" = true ] && [ -n "$GRP" ] && q="$q and the $GRP group"
    q="$q, and Overseer's state and logs?"
    if [ "$DRY" = 1 ]; then say "$q (dry run: not asked)"
    elif [ "$YES" = 1 ]; then say "$q yes (--yes)"
    elif [ -t 0 ] && [ -t 1 ]; then
      read -r -p "$q [y/N] " ans
      case "$ans" in y|Y|yes|YES) ;; *) say "Not confirmed: nothing was changed."; exit 1 ;; esac
    else
      say "Removing an account needs a confirmation: run this in a terminal, or add --yes. Nothing was changed." >&2; exit 1
    fi
  fi
fi
ACCOUNT_NOTE="${ACCOUNT_NOTE:-0}"

say "== stopping services"
run systemctl disable --now overseerd.service || true
run systemctl disable --now overseer-exec.service || true
say "== removing files"
for f in "$LIB/overseer-exec" "$LIB/overseerd" "$BINDIR/overseer" "$UNITDIR/overseer-exec.service" "$UNITDIR/overseerd.service" \
         "$LIB/overseer-exec.service.in" "$LIB/overseerd.service.in" "$LIB/README" "$LIB/uninstall.sh" "$LIB/MANIFEST"; do
  [ -e "$f" ] && run rm -f "$f"
done
run rmdir "$LIB" 2>/dev/null || true
run systemctl daemon-reload
if [ "$PURGE" = 1 ]; then
  say "== purging state and logs"
  run rm -rf "$R/var/lib/overseer" "$R/var/lib/overseerd" "$R/var/log/overseer"
else
  say "kept: /var/lib/overseer (jobs and the policy), /etc/overseer/hooks (your hook scripts), /var/lib/overseerd (audit log), the service account (use --purge / --remove-account to remove)"
fi

# ---- the account: remove only what Overseer made and nothing else uses -----------------------------------------------------
KEEP_RECORD=0
USER_GONE=0
if [ "$WANT_ACCT_REMOVAL" = 1 ]; then
  say "== checking that nothing else uses the account"
  BLOCK_USER=(); BLOCK_GROUP=()
  gid="$(getent passwd "$ACCT" | cut -d: -f4)"
  [ -n "$GRP" ] || GRP="$(getent group "$gid" | cut -d: -f1)"

  if [ -n "$(pgrep -u "$ACCT" 2>/dev/null || true)" ]; then BLOCK_USER+=("it still has running processes"); fi
  roots="$(findmnt -rn -o TARGET -t ext2,ext3,ext4,xfs,btrfs,f2fs,zfs,jfs,reiserfs 2>/dev/null || true)"; [ -n "$roots" ] || roots="/"
  # shellcheck disable=SC2086
  owned="$(find $roots -xdev \( -path "$R/var/lib/overseer" -o -path "$R/var/lib/overseerd" -o -path "$R/var/log/overseer" \) -prune -o -user "$ACCT" -print -quit 2>/dev/null || true)"
  [ -z "$owned" ] || BLOCK_USER+=("it owns files outside Overseer's own folders (for example $owned)")
  units="$(grep -lsE "^[[:space:]]*User=$ACCT[[:space:]]*\$" "$R"/etc/systemd/system/*.service "$R"/usr/lib/systemd/system/*.service "$R"/lib/systemd/system/*.service 2>/dev/null | grep -v -e "/overseerd\.service\$" -e "/overseer-exec\.service\$" | head -n 1 || true)"
  [ -z "$units" ] || BLOCK_USER+=("another service runs as it ($units)")
  for c in "$R/var/spool/cron/crontabs/$ACCT" "$R/var/spool/cron/$ACCT"; do [ -e "$c" ] && BLOCK_USER+=("it has a crontab ($c)"); done
  if grep -rwqs -- "$ACCT" "$R/etc/sudoers" "$R/etc/sudoers.d" 2>/dev/null; then BLOCK_USER+=("sudoers mentions it"); fi

  if [ "$GCREATED" = true ] && [ -n "$GRP" ]; then
    others="$(getent passwd | awk -F: -v g="$gid" -v u="$ACCT" '$4==g && $1!=u {print $1}' | head -n 1)"
    [ -z "$others" ] || BLOCK_GROUP+=("it is the main group of $others")
    members="$(getent group "$GRP" | cut -d: -f4 | tr ',' '\n' | grep -vx "$ACCT" | grep -v '^$' | head -n 1 || true)"
    [ -z "$members" ] || BLOCK_GROUP+=("$members is a member")
    # shellcheck disable=SC2086
    gowned="$(find $roots -xdev \( -path "$R/var/lib/overseer" -o -path "$R/var/lib/overseerd" -o -path "$R/var/log/overseer" \) -prune -o -group "$GRP" -print -quit 2>/dev/null || true)"
    [ -z "$gowned" ] || BLOCK_GROUP+=("it owns files (for example $gowned)")
    gunits="$(grep -lsE "^[[:space:]]*Group=$GRP[[:space:]]*\$" "$R"/etc/systemd/system/*.service "$R"/usr/lib/systemd/system/*.service "$R"/lib/systemd/system/*.service 2>/dev/null | grep -v -e "/overseerd\.service\$" -e "/overseer-exec\.service\$" | head -n 1 || true)"
    [ -z "$gunits" ] || BLOCK_GROUP+=("another service uses it ($gunits)")
  fi

  if [ ${#BLOCK_USER[@]} -gt 0 ]; then
    say "account kept: '$ACCT' is not used by Overseer alone:"
    for b in "${BLOCK_USER[@]}"; do say "  - $b"; done
    ACCOUNT_NOTE=1; KEEP_RECORD=1
  else
    say "  nothing else uses '$ACCT'"
    run userdel "$ACCT"; USER_GONE=1
    if [ "$GCREATED" = true ] && [ -n "$GRP" ]; then
      if [ ${#BLOCK_GROUP[@]} -gt 0 ]; then
        say "group kept: '$GRP' is not used by Overseer alone:"
        for b in "${BLOCK_GROUP[@]}"; do say "  - $b"; done
        ACCOUNT_NOTE=1
      elif getent group "$GRP" >/dev/null 2>&1 || [ "$DRY" = 1 ]; then
        say "  nothing else uses the '$GRP' group"
        run groupdel "$GRP" || say "  (the group was already removed with the account)"
      fi
    fi
    say "removed the $ACCT service account"
  fi
elif [ "$RMACCT" = 0 ] && [ -n "$ACCT" ]; then
  say "kept the account $ACCT ($MODE)"
fi

# The record stays while an account Overseer created is still on the host, so a later install knows it is Overseer's.
if [ "$MODE" = created ] && [ "$USER_GONE" = 0 ] && [ -n "$ACCT" ] && getent passwd "$ACCT" >/dev/null 2>&1; then KEEP_RECORD=1; fi
if [ "$KEEP_RECORD" = 0 ]; then
  run rm -f "$RECORD"
  run rmdir "$ETC" 2>/dev/null || true
elif [ -f "$RECORD" ]; then
  say "kept $RECORD (it records that Overseer created $ACCT)"
fi
if [ "$DRY" = 1 ]; then say "Dry run complete: nothing was changed."; else say "Removed. (update-clean and /etc/update-clean are not Overseer's and were left in place.)"; fi
[ "$ACCOUNT_NOTE" = 0 ] || exit 3
