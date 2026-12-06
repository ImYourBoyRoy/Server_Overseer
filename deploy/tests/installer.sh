#!/bin/bash
# Tests for deploy/install.sh and deploy/uninstall.sh. Nothing real is touched: every account, systemd and process
# command is a shim on PATH working on a fake account database, and OVERSEER_FS_ROOT points the scripts at a temp tree.
#   deploy/tests/installer.sh
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "${T:?}"' EXIT
PASS=0; FAIL=0

ok() { PASS=$((PASS+1)); }
bad() { FAIL=$((FAIL+1)); printf 'FAIL: %s\n' "$*" >&2; }
check() { local what="$1"; shift; if "$@"; then ok; else bad "$what"; fi; }
has() { grep -qs -- "$2" "$1"; }
hasnt() { ! grep -qs -- "$2" "$1"; }

# ---- shims ----------------------------------------------------------------------------------------------------------
mkdir -p "$T/bin"
cat > "$T/bin/id" <<'SH'
#!/bin/bash
db="$SHIM_DB"
if [ $# -eq 1 ] && [ "$1" = -u ]; then echo 0; exit 0; fi
name="${2:-}"
line="$(grep "^$name:" "$db/passwd" || true)"
[ -n "$line" ] || exit 1
case "$1" in
  -u) echo "$line" | cut -d: -f3 ;;
  -gn) gid="$(echo "$line" | cut -d: -f4)"; grep ":x:$gid:" "$db/group" | cut -d: -f1 ;;
esac
SH
cat > "$T/bin/getent" <<'SH'
#!/bin/bash
db="$SHIM_DB"
case "$1" in
  passwd) if [ -n "${2:-}" ]; then grep "^$2:" "$db/passwd"; else cat "$db/passwd"; fi ;;
  group)  if [ -n "${2:-}" ]; then grep -E "^$2:|^[^:]*:x:$2:" "$db/group"; else cat "$db/group"; fi ;;
esac
exit $?
SH
cat > "$T/bin/accounttool" <<'SH'
#!/bin/bash
# One shim for the commands that change accounts or services: logs the call, edits the fake database.
tool="$(basename "$0")"; db="$SHIM_DB"
echo "$tool $*" >> "$SHIM_LOG"
case "$tool" in
  groupadd) n="${!#}"; echo "$n:x:$((900 + $(wc -l < "$db/group"))):" >> "$db/group" ;;
  useradd)
    n="${!#}"; g=""
    while [ $# -gt 0 ]; do [ "$1" = --gid ] && g="$2"; shift; done
    gid="$(grep "^$g:" "$db/group" | cut -d: -f3)"
    echo "$n:x:$((800 + $(wc -l < "$db/passwd"))):$gid::/nonexistent:/usr/sbin/nologin" >> "$db/passwd" ;;
  userdel)
    n="${!#}"; gid="$(grep "^$n:" "$db/passwd" | cut -d: -f4)"; sed -i "/^$n:/d" "$db/passwd"
    if [ -n "${SHIM_USERDEL_REMOVES_GROUP:-}" ]; then sed -i "/^$n:x:$gid:/d" "$db/group"; fi ;;
  groupdel) n="${!#}"; sed -i "/^$n:/d" "$db/group" ;;
  usermod|gpasswd|adduser) echo "FORBIDDEN: $tool $*" >> "$SHIM_LOG.forbidden"; exit 1 ;;
esac
exit 0
SH
chmod +x "$T/bin/accounttool"
for tool in useradd groupadd userdel groupdel systemctl usermod gpasswd adduser; do ln -s accounttool "$T/bin/$tool"; done
cat > "$T/bin/install" <<'SH'
#!/bin/bash
# The tests run unprivileged: drop the owner options, keep everything else (modes, directories, copies).
args=(); while [ $# -gt 0 ]; do case "$1" in -o|-g) shift 2 ;; *) args+=("$1"); shift ;; esac; done
# SHIM_INSTALL_FAIL_ON makes any install whose arguments contain it fail (a disk error half way through).
if [ -n "${SHIM_INSTALL_FAIL_ON:-}" ] && [[ "${args[*]}" == *"$SHIM_INSTALL_FAIL_ON"* ]]; then echo "install: simulated failure" >&2; exit 1; fi
exec "$REAL_INSTALL" "${args[@]}"
SH
cat > "$T/bin/pgrep" <<'SH'
#!/bin/bash
[ "$1" = -u ] && grep -qx "$2" "$SHIM_PROCS" 2>/dev/null && echo 4242
exit 0
SH
cat > "$T/bin/findmnt" <<'SH'
#!/bin/bash
echo /
SH
cat > "$T/bin/find" <<'SH'
#!/bin/bash
# Reports a file for `-user NAME` / `-group NAME` when the test planted one.
while [ $# -gt 0 ]; do
  case "$1" in -user) f="$SHIM_OWNED/user.$2" ;; -group) f="$SHIM_OWNED/group.$2" ;; esac
  shift
done
[ -n "${f:-}" ] && [ -f "$f" ] && cat "$f"
exit 0
SH
REAL_INSTALL="$(command -v install)"; export REAL_INSTALL
chmod +x "$T/bin/"*
export PATH="$T/bin:$PATH"

# ---- a bundle and a fresh fake host ----------------------------------------------------------------------------------
BUNDLE="$T/bundle"; mkdir -p "$BUNDLE"
for f in overseer-exec overseerd overseer; do printf '#!/bin/sh\necho %s\n' "$f" > "$BUNDLE/$f"; done
cp "$HERE/overseerd.service.in" "$HERE/overseer-exec.service.in" "$HERE/install.sh" "$HERE/uninstall.sh" "$BUNDLE/"
echo "readme" > "$BUNDLE/README.md"
mkdir -p "$BUNDLE/policy"; echo "# bundled policy" > "$BUNDLE/policy/fleet.policy"
( cd "$BUNDLE" && sha256sum overseer-exec overseerd overseer overseerd.service.in overseer-exec.service.in install.sh uninstall.sh README.md policy/fleet.policy > SHA256SUMS )

fresh_host() {
  export OVERSEER_FS_ROOT="$T/root"; export SHIM_DB="$T/db"; export SHIM_LOG="$T/calls.log"
  export SHIM_PROCS="$T/procs"; export SHIM_OWNED="$T/owned"
  rm -rf "${T:?}/root" "${T:?}/db" "${T:?}/calls.log" "${T:?}/calls.log.forbidden" "${T:?}/procs" "${T:?}/owned" "${T:?}/out"
  mkdir -p "$T/db" "$T/owned" "$T/root"; : > "$SHIM_LOG"; : > "$SHIM_PROCS"
  printf 'root:x:0:0::/root:/bin/bash\nalice:x:1000:1000::/home/alice:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/bash\nsvc-build:x:990:985::/var/lib/build:/usr/sbin/nologin\n' > "$T/db/passwd"
  printf 'root:x:0:\nalice:x:1000:\nbob:x:1001:\nops:x:1500:alice,bob\nsvc-build:x:985:\n' > "$T/db/group"
}
inst() { ( cd "$BUNDLE" && bash ./install.sh "$@" ) > "$T/out" 2>&1; RC=$?; }
uninst() { ( cd "$BUNDLE" && bash ./uninstall.sh "$@" ) > "$T/out" 2>&1 < /dev/null; RC=$?; }
F="$T/root"
UNIT="$F/etc/systemd/system/overseerd.service"; EXEC="$F/etc/systemd/system/overseer-exec.service"; REC="$F/etc/overseer/install.json"
account_calls() { grep -cE '^(useradd|groupadd|userdel|groupdel) ' "$SHIM_LOG" || true; }
nothing_changed() { [ ! -e "$UNIT" ] && [ "$(account_calls)" = 0 ]; }

# ---- install: choosing the account -------------------------------------------------------------------------------------
fresh_host; inst --allow-user alice
check "no account choice stops a script" [ "$RC" != 0 ]
check "  and says what to pass" has "$T/out" "--run-as USER"
check "  and changes nothing" nothing_changed

fresh_host; inst --run-as alice --create-account
check "both choices at once are refused" [ "$RC" != 0 ]

fresh_host; inst --create-account
check "create-account defaults to the name overseer" [ "$RC" = 0 ]
check "  creates that user and group once" [ "$(grep -c '^useradd ' "$SHIM_LOG")" = 1 ] && [ "$(grep -c '^groupadd ' "$SHIM_LOG")" = 1 ]
check "  the user is a system account without login or home" has "$SHIM_LOG" "useradd --system --gid overseer --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin overseer"
check "  the unit runs as it" has "$UNIT" "^User=overseer$"
check "  the executor is told the same account" has "$EXEC" "--service-user overseer"
check "  the record says created" has "$REC" '"mode":"created","user_created":true,"group_created":true'
check "  nobody was added to any group" [ ! -e "$SHIM_LOG.forbidden" ]
check "  no update-clean anywhere in the unit" hasnt "$EXEC" "update-clean"

fresh_host; inst --create-account svc-overseer
check "create-account takes any valid name" has "$UNIT" "^User=svc-overseer$"

fresh_host; inst --create-account bob
check "an account that already exists is never adopted by --create-account" [ "$RC" != 0 ]
check "  and the message points at --run-as" has "$T/out" "--run-as bob"
check "  and changes nothing" nothing_changed

fresh_host; inst --create-account ops
check "a group that already exists is refused" [ "$RC" != 0 ]
check "  and changes nothing" nothing_changed

fresh_host; inst --create-account 'bad name'
check "an unusable name is refused" [ "$RC" != 0 ]
fresh_host; inst --create-account root
check "root is refused" [ "$RC" != 0 ]

fresh_host; inst --run-as svc-build --allow-user alice
check "run-as an existing service account" [ "$RC" = 0 ]
check "  creates nothing" [ "$(account_calls)" = 0 ]
check "  uses its primary group" has "$UNIT" "^Group=svc-build$"
check "  records it as existing" has "$REC" '"mode":"existing","user_created":false,"group_created":false'

fresh_host; inst --run-as alice --allow-user alice
check "run-as a human account works" [ "$RC" = 0 ] && has "$UNIT" "^User=alice$" && has "$UNIT" "^Group=alice$"
fresh_host; inst --run-as nobody-here
check "run-as a missing account is refused" [ "$RC" != 0 ]
fresh_host; inst --run-as root
check "run-as root is refused" [ "$RC" != 0 ]

# ---- install: who may call ---------------------------------------------------------------------------------------------
fresh_host; inst --run-as svc-build --allow-user alice --allow-user bob --allow-group ops
check "the daemon reads who may call it from the record" has "$UNIT" "overseerd --access-file /etc/overseer/install.json$" && ! has "$UNIT" "--allow-user"
check "  and the unit templates stay on the host for an account switch" [ -f "$F/usr/local/lib/overseer/overseerd.service.in" ] && [ -f "$F/usr/local/lib/overseer/overseer-exec.service.in" ]
check "  and the record" has "$REC" '"users":\["alice","bob"\],"groups":\["ops"\]'
fresh_host; inst --run-as svc-build --allow-user ghost
check "an unknown allowed user is refused" [ "$RC" != 0 ]
fresh_host; inst --run-as svc-build --allow-group ghost
check "an unknown allowed group is refused" [ "$RC" != 0 ]
fresh_host; inst --run-as svc-build --allow-user -x
check "an option-like name is refused" [ "$RC" != 0 ]
fresh_host; SUDO_USER=alice inst --run-as svc-build
check "without --allow the person who ran sudo is allowed, and it says so" has "$REC" '"users":\["alice"\]' && has "$T/out" "who ran sudo"
# a re-run keeps what an account or access change recorded
printf '%s\n' '{"schema":1,"account":{"user":"svc-build","group":"svc-build","mode":"existing","user_created":false,"group_created":false},"access":{"users":["alice"],"groups":[]},"previous_account":"old-svc","previous_origin":"created","access_revision":4}' > "$REC"
inst --run-as svc-build
check "a re-run keeps the previous account and the access revision" has "$REC" '"previous_account":"old-svc"' && has "$REC" '"previous_origin":"created"' && has "$REC" '"access_revision":4' && [ "$(wc -l < "$REC")" = 1 ]
fresh_host; SUDO_USER= inst --run-as svc-build
check "nobody allowed is a warning, not silence" [ "$RC" = 0 ] && has "$T/out" "warning: nobody is allowed"

# ---- install: re-run, switch, dry run, legacy -------------------------------------------------------------------------
fresh_host; inst --create-account --allow-user alice; : > "$SHIM_LOG"; inst
check "a plain re-run keeps the recorded account and access" [ "$RC" = 0 ] && has "$UNIT" "^User=overseer$" && has "$UNIT" "--allow-user alice"
check "  without creating anything" [ "$(account_calls)" = 0 ]
check "  and still created, not adopted" has "$REC" '"mode":"created"'
inst --run-as alice
check "switching accounts needs an uninstall first" [ "$RC" != 0 ] && has "$T/out" "uninstall first"

fresh_host; inst --create-account --dry-run
check "dry run succeeds" [ "$RC" = 0 ]
check "  writes nothing and creates nothing" [ ! -e "$UNIT" ] && [ ! -e "$REC" ] && [ ! -e "$F/usr/local/lib/overseer" ] && [ "$(account_calls)" = 0 ]
check "  and says what it would do" has "$T/out" "dry-run"

fresh_host
printf 'overseer:x:800:900::/nonexistent:/usr/sbin/nologin\n' >> "$T/db/passwd"; printf 'overseer:x:900:alice\n' >> "$T/db/group"
mkdir -p "$F/etc/systemd/system"; printf '[Service]\nUser=overseer\nGroup=overseer\n' > "$UNIT"
inst --create-account --allow-user alice
check "the account an old installer made is recognised, not re-created" [ "$RC" = 0 ] && [ "$(account_calls)" = 0 ] && has "$REC" '"mode":"created"' && has "$T/out" "earlier Overseer installer"
fresh_host
printf 'overseer:x:800:900::/nonexistent:/usr/sbin/nologin\n' >> "$T/db/passwd"; printf 'overseer:x:900:\n' >> "$T/db/group"
inst --create-account
check "a lookalike without Overseer's unit is not adopted" [ "$RC" != 0 ]

# ---- install: failure half way, and the fleet policy ---------------------------------------------------------------------
fresh_host; SHIM_INSTALL_FAIL_ON=README.md inst --create-account --allow-user alice
check "a failure after the account was made fails the install" [ "$RC" != 0 ]
check "  but the record already says Overseer made the account" has "$REC" '"mode":"created","user_created":true,"group_created":true'
inst --create-account --allow-user alice
check "  so a re-run finishes instead of refusing the name as someone else's" [ "$RC" = 0 ] && [ "$(grep -c '^useradd ' "$SHIM_LOG")" = 1 ] && has "$UNIT" "^User=overseer$"
uninst --remove-account --yes
check "  and uninstall can still remove it" [ "$RC" = 0 ] && has "$SHIM_LOG" "^userdel overseer$"

fresh_host; inst --run-as svc-build --allow-user alice
check "the policy is not installed unless asked" [ ! -e "$F/etc/update-clean/policy.conf" ]
inst --run-as svc-build --install-policy
check "--install-policy installs the bundled policy" [ "$RC" = 0 ] && has "$F/etc/update-clean/policy.conf" "bundled policy"
echo "# edited by the owner" > "$F/etc/update-clean/policy.conf"
inst --run-as svc-build --install-policy
check "  and never overwrites an existing one" [ "$RC" = 0 ] && has "$F/etc/update-clean/policy.conf" "edited by the owner" && has "$T/out" "kept the existing"

# ---- uninstall -------------------------------------------------------------------------------------------------------
setup_created() {
  fresh_host; inst --create-account --allow-user alice
  mkdir -p "$F/var/lib/overseer" "$F/var/lib/overseerd" "$F/etc/overseer/hooks"; echo x > "$F/etc/overseer/hooks/mine"; : > "$SHIM_LOG"
}

setup_created; uninst
check "plain uninstall succeeds" [ "$RC" = 0 ]
check "  removes the binaries and units" [ ! -e "$UNIT" ] && [ ! -e "$EXEC" ] && [ ! -e "$F/usr/local/bin/overseer" ]
check "  keeps state, hooks and the account" [ -d "$F/var/lib/overseer" ] && [ -e "$F/etc/overseer/hooks/mine" ] && [ "$(account_calls)" = 0 ]
check "  keeps the record of what Overseer created" [ -f "$REC" ]

setup_created; uninst --purge
check "purge removes state but never the account" [ "$RC" = 0 ] && [ ! -d "$F/var/lib/overseer" ] && [ "$(account_calls)" = 0 ] && [ -e "$F/etc/overseer/hooks/mine" ]

setup_created; uninst --remove-account --yes
check "remove-account on an account Overseer created, used by nothing else" [ "$RC" = 0 ]
check "  removes the user and the group" has "$SHIM_LOG" "^userdel overseer$" && has "$SHIM_LOG" "^groupdel overseer$"
check "  and the state, but not the hooks" [ ! -d "$F/var/lib/overseerd" ] && [ -e "$F/etc/overseer/hooks/mine" ]
check "  and the record" [ ! -f "$REC" ]
check "  and only those two account commands ran" [ "$(account_calls)" = 2 ] && [ ! -e "$SHIM_LOG.forbidden" ]

setup_created; SHIM_USERDEL_REMOVES_GROUP=1 uninst --remove-account --yes
check "a group the system removed with the user is not removed twice" [ "$RC" = 0 ] && ! has "$SHIM_LOG" "^groupdel"

setup_created; uninst --remove-account
check "without --yes and without a terminal, nothing is changed" [ "$RC" = 1 ] && [ -e "$UNIT" ] && [ "$(account_calls)" = 0 ]
check "  and it explains" has "$T/out" "--yes"

setup_created; uninst --remove-account --yes --dry-run
check "dry run removes nothing" [ "$RC" = 0 ] && [ -e "$UNIT" ] && [ "$(account_calls)" = 0 ]
check "  and asks the question in the owner's words" has "$T/out" "Remove the overseer service account and the overseer group"

fresh_host; inst --run-as svc-build --allow-user alice; : > "$SHIM_LOG"; uninst --remove-account --yes
check "an account that existed before is never removed" [ "$RC" = 3 ] && [ "$(account_calls)" = 0 ] && has "$T/out" "never removed"
check "  yet the rest is removed" [ ! -e "$UNIT" ] && [ ! -e "$F/usr/local/bin/overseer" ]

for entry in "process|it still has running processes" "file|owns files" "unit|another service runs as it" "cron|crontab" "sudo|sudoers"; do
  kind="${entry%%|*}"; why="${entry#*|}"
  setup_created
  case "$kind" in
    process) echo overseer > "$SHIM_PROCS" ;;
    file) echo /srv/data/thing > "$SHIM_OWNED/user.overseer" ;;
    unit) mkdir -p "$F/etc/systemd/system"; printf '[Service]\nUser=overseer\n' > "$F/etc/systemd/system/other.service" ;;
    cron) mkdir -p "$F/var/spool/cron/crontabs"; : > "$F/var/spool/cron/crontabs/overseer" ;;
    sudo) mkdir -p "$F/etc/sudoers.d"; echo "overseer ALL=(ALL) NOPASSWD: ALL" > "$F/etc/sudoers.d/x" ;;
  esac
  uninst --remove-account --yes
  check "another use of the account ($kind) keeps it" [ "$RC" = 3 ] && has "$T/out" "$why" && [ "$(account_calls)" = 0 ]
  check "  ($kind) while the rest is removed" [ ! -e "$UNIT" ] && [ -f "$REC" ]
done

setup_created; sed -i 's/^overseer:x:\([0-9]*\):$/overseer:x:\1:carol/' "$T/db/group"
uninst --remove-account --yes
check "a member of the group keeps the group, the account still goes" [ "$RC" = 3 ] && has "$SHIM_LOG" "^userdel overseer$" && ! has "$SHIM_LOG" "^groupdel" && has "$T/out" "carol is a member"

setup_created; gid="$(grep '^overseer:' "$T/db/passwd" | cut -d: -f4)"; echo "carol:x:1300:$gid::/home/carol:/bin/bash" >> "$T/db/passwd"
uninst --remove-account --yes
check "another user's main group keeps the group" [ "$RC" = 3 ] && ! has "$SHIM_LOG" "^groupdel" && has "$T/out" "main group of carol"

setup_created; echo /srv/x > "$SHIM_OWNED/group.overseer"
uninst --remove-account --yes
check "files owned by the group keep the group" [ "$RC" = 3 ] && ! has "$SHIM_LOG" "^groupdel" && has "$SHIM_LOG" "^userdel overseer$"

echo
echo "installer tests: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
