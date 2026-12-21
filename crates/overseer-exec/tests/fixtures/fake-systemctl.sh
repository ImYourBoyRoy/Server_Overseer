#!/bin/sh
# A stand-in for systemctl: records every call and keeps a little state, so post-conditions are real.
#
# State: `start`, `stop`, `restart`, `reload`, `reset-failed`, `enable [--now]` and `disable [--now]` write small files
# under $DIR/fakestate/<unit>/ (`active`, `enabled`); `is-active`, `is-enabled` and `show` read them. A unit with no state file is
# active and enabled, as before.
#
# Reads: `show` answers one unit, several units (one block each, blank-line separated) or, when an argument is a glob
# (`'*.service'`), the whole list: the blocks of $DIR/units.show when it exists, else three synthetic units.
# $DIR/units/<name>.show replaces one unit's block outright. `list-unit-files` prints $DIR/unit-files.txt.
#
# fake.conf switches (one per line): OVERSEERD_DOWN=1, RELOAD_FAIL=1, IGNORE_DROPIN=1, MISSING=<unit>, REBOOT_FAIL=1,
# FAIL_RESTART=<unit> (`try-restart` exits 1), BREAK_AFTER=<unit> (after a `try-restart`/`restart` it reports failed),
# INACTIVE=<unit> (reported as failed), ALIAS=<alias>:<id>, REQUIRED_BY=<unit>:<other>, TRIGGERS=<unit>:<other>,
# MASKED=<unit>, STATIC=<unit>, TRANSIENT=<unit>, NO_RELOAD=<unit>, FAIL_VERB=<verb>:<unit>, STOPS=<unit>:<other> (stopping
# or restarting one marks the other inactive: the collateral case), SLOW=<verb>:<seconds>, NOT_SET_MEMORY=1,
# ONESHOT=<unit> (Type=oneshot; after `start` it is inactive with Result=success), EXITS_CLEAN=<unit> (a Type=simple daemon that
# exits 0 right after `start` or `restart`: inactive with Result=success), START_FAILS=<unit> (after `start` it is failed),
# PORT_UNIT=<unit> (reported in the ControlGroup as /system.slice/<unit>, for the reserved-port fixture).
DIR=$(dirname "$0")
CONF="$DIR/fake.conf"
printf 'systemctl %s\n' "$*" >> "$DIR/calls.log"
verb=$1

conf_has() { grep -Fxq "$1" "$CONF" 2>/dev/null; }
conf_values() { sed -n "s/^$1=//p" "$CONF" 2>/dev/null; }
st() { f="$DIR/fakestate/$1/$2"; if [ -f "$f" ]; then cat "$f"; else printf '%s' "$3"; fi; }
set_st() { mkdir -p "$DIR/fakestate/$1"; printf '%s' "$3" > "$DIR/fakestate/$1/$2"; }

active_of() {
  a=$(st "$1" active "")
  if [ -n "$a" ]; then printf '%s' "$a"
  elif conf_has "INACTIVE=$1"; then printf failed
  else printf active; fi
}
sub_of() { case "$1" in active) printf running ;; failed) printf failed ;; *) printf dead ;; esac; }
enabled_of() {
  if conf_has "MASKED=$1"; then printf masked
  elif conf_has "STATIC=$1"; then printf static
  else st "$1" enabled enabled; fi
}

block() { # one unit's `show` block
  u=$1
  if [ -f "$DIR/units/$u.show" ]; then cat "$DIR/units/$u.show"; return; fi
  if conf_has "MISSING=$u"; then printf 'Id=%s\nLoadState=not-found\nActiveState=inactive\nSubState=dead\n' "$u"; return; fi
  id=$u; names=$u
  target=$(conf_values "ALIAS" | sed -n "s/^$u://p" | head -n 1)
  if [ -n "$target" ]; then id=$target; names="$target $u"; fi
  for a in $(conf_values "ALIAS" | sed -n "s/^\\([^:]*\\):$u\$/\\1/p"); do names="$names $a"; done
  act=$(active_of "$id")
  load=loaded; conf_has "MASKED=$u" && load=masked
  trig=; for t in $(conf_values "TRIGGERS" | sed -n "s/^$u://p"); do trig="$trig $t"; done
  trby=; for t in $(conf_values "TRIGGERS" | sed -n "s/^\\([^:]*\\):$u\$/\\1/p"); do trby="$trby $t"; done
  reqby=; for t in $(conf_values "REQUIRED_BY" | sed -n "s/^$u://p"); do reqby="$reqby $t"; done
  canreload=yes; conf_has "NO_RELOAD=$u" && canreload=no
  transient=no; conf_has "TRANSIENT=$u" && transient=yes
  drop="$DIR/units/$u.d/overseer.conf"
  mem=1048576; cpu=5000000000
  if conf_has "NOT_SET_MEMORY=1"; then mem="[not set]"; cpu=18446744073709551615; fi
  pid=1234; [ "$act" = active ] || pid=0
  result=success; [ "$act" = failed ] && result=exit-code
  printf 'Id=%s\nNames=%s\nLoadState=%s\nDescription=Fake %s\nActiveState=%s\nSubState=%s\nUnitFileState=%s\n' \
    "$id" "$names" "$load" "$u" "$act" "$(sub_of "$act")" "$(enabled_of "$id")"
  if [ "$transient" = yes ]; then printf 'FragmentPath=\n'; else printf 'FragmentPath=/lib/systemd/system/%s\n' "$u"; fi
  if [ -f "$drop" ] && ! conf_has "IGNORE_DROPIN=1"; then printf 'DropInPaths=%s\n' "$drop"; else printf 'DropInPaths=\n'; fi
  printf 'Documentation=man:fake(8) https://example.invalid/doc\n'
  printf 'Triggers=%s\nTriggeredBy=%s\nRequiredBy=%s\nRequisiteOf=\nBoundBy=\nConsistsOf=\nRequires=\nWantedBy=multi-user.target\n' \
    "${trig# }" "${trby# }" "${reqby# }"
  printf 'ActiveEnterTimestamp=Mon 2026-11-30 06:00:00 UTC\nActiveEnterTimestampMonotonic=3600000000\n'
  printf 'MainPID=%s\nMemoryCurrent=%s\nCPUUsageNSec=%s\nResult=%s\nNRestarts=0\nCanReload=%s\nTransient=%s\nNeedDaemonReload=no\n' \
    "$pid" "$mem" "$cpu" "$result" "$canreload" "$transient"
  printf 'ControlGroup=/system.slice/%s\n' "$u"
  if conf_has "ONESHOT=$u"; then printf 'Type=oneshot\n'; else printf 'Type=simple\n'; fi
}

apply_stops() { # a unit was stopped: whatever STOPS= names goes down with it
  for o in $(conf_values "STOPS" | sed -n "s/^$1://p"); do set_st "$o" active inactive; done
}

case "$verb" in
  is-active)
    if conf_has "OVERSEERD_DOWN=1"; then exit 3; fi
    rc=0
    for u in "$@"; do
      case "$u" in is-active|-*) continue ;; esac
      a=$(active_of "$u"); printf '%s\n' "$a"; [ "$a" = active ] || rc=3
    done
    exit $rc ;;
  is-enabled)
    for u in "$@"; do case "$u" in is-enabled|-*) continue ;; esac; printf '%s\n' "$(enabled_of "$u")"; done
    exit 0 ;;
  try-restart)
    for a in "$@"; do unit=$a; done
    if conf_has "FAIL_RESTART=$unit"; then echo "Job for $unit failed" >&2; exit 1; fi
    if conf_has "BREAK_AFTER=$unit"; then echo "INACTIVE=$unit" >> "$CONF"; fi
    exit 0 ;;
  start|stop|restart|reload|reset-failed|enable|disable)
    for a in "$@"; do unit=$a; done
    now=no; for a in "$@"; do [ "$a" = "--now" ] && now=yes; done
    for s in $(conf_values "SLOW" | sed -n "s/^$verb://p"); do sleep "$s"; done
    if conf_has "FAIL_VERB=$verb:$unit"; then printf 'Failed to %s %s: fake failure\n' "$verb" "$unit" >&2; exit 1; fi
    case "$verb" in
      start)
        if conf_has "START_FAILS=$unit"; then set_st "$unit" active failed
        elif conf_has "ONESHOT=$unit" || conf_has "EXITS_CLEAN=$unit"; then set_st "$unit" active inactive
        else set_st "$unit" active active; fi ;;
      restart)
        apply_stops "$unit"
        if conf_has "BREAK_AFTER=$unit"; then set_st "$unit" active failed
        elif conf_has "EXITS_CLEAN=$unit"; then set_st "$unit" active inactive
        else set_st "$unit" active active; fi ;;
      stop) set_st "$unit" active inactive; apply_stops "$unit" ;;
      reset-failed) [ "$(active_of "$unit")" = failed ] && set_st "$unit" active inactive ;;
      enable) set_st "$unit" enabled enabled; [ "$now" = yes ] && set_st "$unit" active active ;;
      disable) set_st "$unit" enabled disabled; if [ "$now" = yes ]; then set_st "$unit" active inactive; apply_stops "$unit"; fi ;;
    esac
    exit 0 ;;
  reboot)
    if conf_has "REBOOT_FAIL=1"; then echo "Failed to reboot" >&2; exit 1; fi
    exit 0 ;;
  daemon-reload)
    if conf_has "RELOAD_FAIL=1"; then echo "Failed to reload daemon" >&2; exit 1; fi
    exit 0 ;;
  list-unit-files)
    [ -f "$DIR/unit-files.txt" ] && cat "$DIR/unit-files.txt"
    exit 0 ;;
  show)
    names=; glob=no; after=no; skip=no
    shift
    for a in "$@"; do
      if [ "$skip" = yes ]; then skip=no; continue; fi
      if [ "$after" = no ]; then
        case "$a" in -p) skip=yes; continue ;; --) after=yes; continue ;; -*) continue ;; esac
      fi
      case "$a" in *'*'*) glob=yes ;; *) names="$names $a" ;; esac
    done
    if [ "$glob" = yes ]; then
      if conf_has "LIST_FAIL=1"; then echo "Unit glob not supported" >&2; exit 1; fi
      if [ -f "$DIR/units.show" ]; then cat "$DIR/units.show"
      else
        first=yes
        for u in cups.service smbd.service apt-daily.timer; do
          [ "$first" = yes ] || printf '\n'; first=no
          block "$u"
        done
      fi
      exit 0
    fi
    first=yes
    for u in $names; do
      [ "$first" = yes ] || printf '\n'; first=no
      block "$u"
    done
    exit 0 ;;
  cat)
    for a in "$@"; do unit=$a; done
    drop="$DIR/units/$unit.d/overseer.conf"
    if conf_has "MISSING=$unit"; then exit 1; fi
    printf '# /lib/systemd/system/%s\n[Unit]\nDescription=Fake %s\n' "$unit" "$unit"
    if [ -f "$drop" ]; then printf '\n# %s\n' "$drop"; cat "$drop"; fi
    exit 0 ;;
esac
exit 0
