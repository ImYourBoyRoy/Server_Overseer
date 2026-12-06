#!/bin/bash
# Install Server Overseer's daemon on this host. Run as root from the unpacked bundle:
#   sudo ./install.sh (--run-as USER | --create-account [NAME]) [--allow-user USER]... [--allow-group GROUP]... [--install-policy] [--dry-run]
#
# You choose the account the daemon runs as; Overseer never picks one for you:
#   --run-as USER           run as an account that already exists (a service account or your own). Nothing about it is changed.
#   --create-account [NAME] create a dedicated system account and group called NAME (default: overseer).
# With neither option the installer asks (in a terminal) or stops (in a script).
#
# Who may call the daemon is separate from who it runs as: --allow-user / --allow-group (repeatable). The installer never
# adds anyone to any group. Idempotent: re-running upgrades in place and keeps the account recorded in /etc/overseer/install.json.
# It opens no network port and touches no firewall, fan, BMC or VM configuration.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# OVERSEER_FS_ROOT prefixes every path this script writes. It exists for the script's own tests, never set it on a real host.
R="${OVERSEER_FS_ROOT:-}"
LIB="$R/usr/local/lib/overseer"
BINDIR="$R/usr/local/bin"
UNITDIR="$R/etc/systemd/system"
ETC="$R/etc/overseer"
RECORD="$ETC/install.json"
POLICY="$R/etc/update-clean/policy.conf"

RUN_AS=""; CREATE=0; CREATE_NAME=""
ALLOW_USERS=(); ALLOW_GROUPS=()
DRY=0; INSTALL_POLICY=0

usage() { sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit "${1:-0}"; }
need() { [ -n "${2:-}" ] || { echo "$1 needs a value" >&2; exit 2; }; }
while [ $# -gt 0 ]; do
  case "$1" in
    --run-as) need "$1" "${2:-}"; RUN_AS="$2"; shift 2 ;;
    --create-account)
      CREATE=1
      if [ $# -gt 1 ] && [ "${2#-}" = "$2" ]; then CREATE_NAME="$2"; shift 2; else shift; fi ;;
    --allow-user) need "$1" "${2:-}"; ALLOW_USERS+=("$2"); shift 2 ;;
    --allow-group) need "$1" "${2:-}"; ALLOW_GROUPS+=("$2"); shift 2 ;;
    --install-policy) INSTALL_POLICY=1; shift ;;
    --dry-run) DRY=1; shift ;;
    -h|--help) usage 0 ;;
    *) echo "unknown option: $1" >&2; usage 2 ;;
  esac
done

say() { printf '%s\n' "$*"; }
die() { say "$*" >&2; exit 1; }
run() { if [ "$DRY" = 1 ]; then say "  [dry-run] $*"; else "$@"; fi; }
NAME_RE='^[A-Za-z_][A-Za-z0-9_.-]{0,31}$'
valid_name() { [[ "$1" =~ $NAME_RE ]]; }
user_exists() { getent passwd "$1" >/dev/null 2>&1; }
group_exists() { getent group "$1" >/dev/null 2>&1; }

if [ "$DRY" = 0 ] && [ "$(id -u)" != 0 ]; then say "run as root: sudo $0 $*" >&2; exit 1; fi
[ -z "$RUN_AS" ] || [ "$CREATE" = 0 ] || die "choose one: --run-as USER or --create-account [NAME], not both"

say "== verifying the bundle"
( cd "$HERE" && sha256sum --check --quiet SHA256SUMS ) && say "checksums OK"
[ "$DRY" = 1 ] || command -v systemctl >/dev/null || die "systemd is required"

# ---- the account --------------------------------------------------------------------------------------------------
# A record from an earlier install says which account is in use and whether Overseer created it.
rec_field() { [ -f "$RECORD" ] && sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p" "$RECORD" | head -n 1 || true; }
rec_bool() { [ -f "$RECORD" ] && sed -n "s/.*\"$1\":\\(true\\|false\\).*/\\1/p" "$RECORD" | head -n 1 || true; }
REC_USER="$(rec_field user)"; REC_GROUP="$(rec_field group)"; REC_MODE="$(rec_field mode)"
REC_UC="$(rec_bool user_created)"; REC_GC="$(rec_bool group_created)"

say "== account"
MODE=""; USER_CREATED=false; GROUP_CREATED=false; RUN_USER=""; RUN_GROUP=""; NEED_USERADD=0; NEED_GROUPADD=0
want_user="$RUN_AS"; [ "$CREATE" = 1 ] && want_user="${CREATE_NAME:-overseer}"

if [ -z "$want_user" ] && [ -n "$REC_USER" ] && [ -n "$REC_MODE" ]; then
  want_user="$REC_USER"
  say "keeping the account this host was installed with: $REC_USER ($REC_MODE)"
elif [ -z "$want_user" ]; then
  if [ -t 0 ] && [ -t 1 ]; then
    say "Which account should the daemon run as? (Overseer changes nothing about an account you pick.)"
    say "  1) create a dedicated service account called 'overseer' (the default)"
    say "  2) create a dedicated service account with another name"
    say "  3) use an account that already exists"
    read -r -p "Choose 1, 2 or 3: " choice
    case "$choice" in
      1) CREATE=1; want_user=overseer ;;
      2) read -r -p "Name for the new account: " want_user; CREATE=1 ;;
      3) read -r -p "Existing account to run as: " want_user; RUN_AS="$want_user" ;;
      *) die "no account chosen; nothing was changed" ;;
    esac
  else
    die "no account chosen. Pass --run-as USER (an existing account) or --create-account [NAME] (default name: overseer).
Nothing was changed."
  fi
fi
valid_name "$want_user" || die "'$want_user' is not a usable account name (letters, digits, _ . - ; at most 32 characters)"
[ "$want_user" != root ] || die "the daemon must not run as root; its root part is overseer-exec"
if [ -n "$REC_USER" ] && [ "$REC_USER" != "$want_user" ]; then
  die "this host is installed to run as '$REC_USER' ($REC_MODE); uninstall first to switch to '$want_user' (nothing was changed)"
fi

if [ "$CREATE" = 0 ]; then
  # Use an existing account, or the account recorded earlier.
  user_exists "$want_user" || die "no such user: $want_user (to have Overseer create it, use --create-account $want_user)"
  [ "$(id -u "$want_user")" != 0 ] || die "$want_user is root; choose an unprivileged account"
  RUN_USER="$want_user"; RUN_GROUP="$(id -gn "$want_user")"
  valid_name "$RUN_GROUP" || die "the primary group '$RUN_GROUP' of $RUN_USER has a name this installer will not use"
  if [ "$REC_USER" = "$want_user" ] && [ "$REC_MODE" = created ]; then
    MODE=created; USER_CREATED="${REC_UC:-true}"; GROUP_CREATED="${REC_GC:-true}"
    say "$RUN_USER was created by an earlier Overseer install and stays recorded as its own."
  else
    MODE=existing
    say "using the existing account $RUN_USER (group $RUN_GROUP); it will not be changed or removed by Overseer."
  fi
else
  RUN_USER="$want_user"; RUN_GROUP="$want_user"
  if user_exists "$RUN_USER"; then
    if [ "$REC_USER" = "$RUN_USER" ] && [ "$REC_MODE" = created ]; then
      MODE=created; USER_CREATED="${REC_UC:-true}"; GROUP_CREATED="${REC_GC:-true}"
      RUN_GROUP="${REC_GROUP:-$RUN_GROUP}"
      say "account $RUN_USER already exists (created by this Overseer install)."
    else
      # Recognise only the exact shape of the account an earlier installer made, and only when its unit still names it.
      line="$(getent passwd "$RUN_USER")"; uid="$(printf '%s' "$line" | cut -d: -f3)"; home="$(printf '%s' "$line" | cut -d: -f6)"; shell="$(printf '%s' "$line" | cut -d: -f7)"
      pg="$(id -gn "$RUN_USER" 2>/dev/null || true)"
      if [ -z "$REC_MODE" ] && [ "$uid" -lt 1000 ] && [ "$home" = /nonexistent ] && [[ "$shell" == */nologin || "$shell" == */false ]] \
         && [ "$pg" = "$RUN_USER" ] && grep -qs "^User=$RUN_USER\$" "$UNITDIR/overseerd.service"; then
        MODE=created; USER_CREATED=true; GROUP_CREATED=true; RUN_GROUP="$pg"
        say "account $RUN_USER matches the one an earlier Overseer installer created (no record existed); Overseer will manage it as its own."
      else
        die "an account called '$RUN_USER' already exists and Overseer did not create it. To run as it, use --run-as $RUN_USER (it is then never changed or removed); or pick another name for --create-account. Nothing was changed."
      fi
    fi
  else
    group_exists "$RUN_GROUP" && die "a group called '$RUN_GROUP' already exists, so a new account of that name would join a group Overseer did not make. Pick another name for --create-account, or use --run-as with an existing account. Nothing was changed."
    MODE=created; USER_CREATED=true; GROUP_CREATED=true; NEED_USERADD=1; NEED_GROUPADD=1
    say "creating system account $RUN_USER and group $RUN_GROUP (no login, no home)."
  fi
fi

# ---- who may call the daemon ---------------------------------------------------------------------------------------
if [ ${#ALLOW_USERS[@]} -eq 0 ] && [ ${#ALLOW_GROUPS[@]} -eq 0 ]; then
  # Keep the access list of a previous install on a plain re-run; otherwise default to whoever ran sudo.
  if [ -f "$RECORD" ]; then
    prev_u="$(sed -n 's/.*"users":\[\([^]]*\)\].*/\1/p' "$RECORD" | tr -d '" ' | tr ',' ' ')"
    prev_g="$(sed -n 's/.*"groups":\[\([^]]*\)\].*/\1/p' "$RECORD" | tr -d '" ' | tr ',' ' ')"
    # shellcheck disable=SC2206
    ALLOW_USERS=($prev_u); ALLOW_GROUPS=($prev_g)
    [ ${#ALLOW_USERS[@]} -eq 0 ] && [ ${#ALLOW_GROUPS[@]} -eq 0 ] || say "keeping the earlier access list"
  fi
  if [ ${#ALLOW_USERS[@]} -eq 0 ] && [ ${#ALLOW_GROUPS[@]} -eq 0 ] && [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
    ALLOW_USERS=("$SUDO_USER"); say "no --allow-user given: allowing $SUDO_USER, who ran sudo"
  fi
fi
for u in "${ALLOW_USERS[@]:-}"; do
  [ -z "$u" ] && continue
  valid_name "$u" || die "--allow-user '$u' is not a usable name"
  if ! user_exists "$u" && ! { [ "$NEED_USERADD" = 1 ] && [ "$u" = "$RUN_USER" ]; }; then die "no such user: $u"; fi
done
for g in "${ALLOW_GROUPS[@]:-}"; do
  [ -z "$g" ] && continue
  valid_name "$g" || die "--allow-group '$g' is not a usable name"
  group_exists "$g" || die "no such group: $g"
done
[ ${#ALLOW_USERS[@]} -gt 0 ] || [ ${#ALLOW_GROUPS[@]} -gt 0 ] || say "warning: nobody is allowed to call the daemon except root (use --allow-user / --allow-group)"
# The daemon reads who may call it from the install record each time someone connects (it trusts the file only because root
# owns it), so `overseer access ...` and the app change it without editing a unit or restarting anything.
ALLOW_ARGS=" --access-file /etc/overseer/install.json"

if [ "$NEED_GROUPADD" = 1 ]; then run groupadd --system "$RUN_GROUP"; fi
if [ "$NEED_USERADD" = 1 ]; then
  run useradd --system --gid "$RUN_GROUP" --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin "$RUN_USER"
fi

# The record is written the moment the account exists, before any file is installed: if anything below fails, a re-run
# still knows Overseer made the account (it would otherwise refuse the name as someone else's).
run install -d -m 0755 -o root -g root "$ETC"
# Keep what a later account or access change recorded, so re-running the installer does not forget it.
EXTRA=""
for k in previous_account previous_origin switched_at; do
  v="$(rec_field "$k")"; [ -z "$v" ] || EXTRA="$EXTRA,\"$k\":\"$v\""
done
rev="$(sed -n 's/.*"access_revision":\([0-9][0-9]*\).*/\1/p' "$RECORD" 2>/dev/null | head -n 1 || true)"
[ -z "$rev" ] || EXTRA="$EXTRA,\"access_revision\":$rev"
json_list() { local out="" x; for x in "$@"; do [ -z "$x" ] || out="$out${out:+,}\"$x\""; done; printf '[%s]' "$out"; }
if [ "$DRY" = 0 ]; then
  printf '{"schema":1,"installed":"%s","account":{"user":"%s","group":"%s","mode":"%s","user_created":%s,"group_created":%s},"access":{"users":%s,"groups":%s}%s}\n' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$RUN_USER" "$RUN_GROUP" "$MODE" "$USER_CREATED" "$GROUP_CREATED" \
    "$(json_list "${ALLOW_USERS[@]:-}")" "$(json_list "${ALLOW_GROUPS[@]:-}")" "$EXTRA" > "$RECORD.tmp"
  chmod 0644 "$RECORD.tmp"; mv "$RECORD.tmp" "$RECORD"
else
  say "  [dry-run] write $RECORD (account $RUN_USER, $MODE)"
fi

# ---- the fleet policy (optional) ------------------------------------------------------------------------------------
if [ "$INSTALL_POLICY" = 1 ]; then
  say "== fleet policy"
  [ -f "$HERE/policy/fleet.policy" ] || die "this bundle has no policy/fleet.policy"
  if [ -e "$POLICY" ]; then say "kept the existing $POLICY"
  else
    run install -d -m 0755 -o root -g root "$(dirname "$POLICY")"
    run install -m 0644 -o root -g root "$HERE/policy/fleet.policy" "$POLICY"
  fi
fi

# ---- files ---------------------------------------------------------------------------------------------------------
say "== files"
render() { # template destination
  if [ "$DRY" = 1 ]; then say "  [dry-run] write $2 (User=$RUN_USER Group=$RUN_GROUP${ALLOW_ARGS:+, $ALLOW_ARGS})"; return; fi
  local tmp; tmp="$(mktemp)"
  sed -e "s|@RUN_USER@|$RUN_USER|g" -e "s|@RUN_GROUP@|$RUN_GROUP|g" -e "s|@ALLOW_ARGS@|$ALLOW_ARGS|g" "$1" > "$tmp"
  install -m 0644 -o root -g root "$tmp" "$2"; rm -f "$tmp"
}
run install -d -m 0755 -o root -g root "$LIB" "$UNITDIR" "$BINDIR" "$ETC"
run install -m 0755 -o root -g root "$HERE/overseer-exec" "$HERE/overseerd" "$LIB/"
run install -m 0755 -o root -g root "$HERE/overseer" "$BINDIR/overseer"
render "$HERE/overseer-exec.service.in" "$UNITDIR/overseer-exec.service"
render "$HERE/overseerd.service.in" "$UNITDIR/overseerd.service"
# The templates stay on the host so the daemon can rewrite the units when the account is switched (it never edits them in place).
run install -m 0644 -o root -g root "$HERE/overseer-exec.service.in" "$HERE/overseerd.service.in" "$LIB/"
run install -m 0644 -o root -g root "$HERE/README.md" "$LIB/README"
run install -m 0755 -o root -g root "$HERE/uninstall.sh" "$LIB/uninstall.sh"
# Hooks are scripts a person puts here (root-owned); a reboot task can run one by name. Created empty, never removed.
run install -d -m 0755 -o root -g root "$ETC/hooks"

if [ "$DRY" = 0 ]; then
  printf '%s\n' "$LIB/overseer-exec" "$LIB/overseerd" "$BINDIR/overseer" "$UNITDIR/overseer-exec.service" "$UNITDIR/overseerd.service" \
    "$LIB/overseer-exec.service.in" "$LIB/overseerd.service.in" "$LIB/README" "$LIB/uninstall.sh" "$RECORD" > "$LIB/MANIFEST"
fi

# ---- services ------------------------------------------------------------------------------------------------------
say "== services"
run systemctl daemon-reload
run systemctl enable overseer-exec.service overseerd.service
run systemctl restart overseer-exec.service
run systemctl restart overseerd.service

if [ "$DRY" = 0 ] && [ -z "${OVERSEER_FS_ROOT:-}" ]; then
  say "== waiting for the daemon"
  for _ in $(seq 1 30); do [ -S /run/overseerd/overseerd.sock ] && break; sleep 0.5; done
  OVERSEER_SOCKET=/run/overseerd/overseerd.sock /usr/local/bin/overseer status || true
fi

say ""
if [ "$DRY" = 1 ]; then
  say "Dry run complete: nothing was changed."
else
  say "Installed. The daemon runs as $RUN_USER (group $RUN_GROUP, $MODE). Nobody was added to any group."
  say "Check:  overseer status      Remove:  sudo /usr/local/lib/overseer/uninstall.sh   (--purge removes state and logs; --remove-account also removes an account Overseer created, if nothing else uses it)"
fi
