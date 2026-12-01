#!/bin/sh
# A stand-in for update-clean. Behaviour comes from fake.conf next to this script (the executor clears the
# environment, so configuration cannot come from env vars).
DIR=$(dirname "$0")
[ -f "$DIR/fake.conf" ] && . "$DIR/fake.conf"
ACTION=${ACTION:-none}; VIOLATIONS=${VIOLATIONS:-0}; STEPS=${STEPS:-3}; DELAY=${DELAY:-0.05}; BLOCKERS=${BLOCKERS:-0}
case "$1" in
  --version) echo "update-clean 3.0.0a1-fake"; exit 0 ;;
  --plan)
    V='[]'; [ "$VIOLATIONS" = 1 ] && V='[{"package":"nvidia-driver-590","rule":"limit < 581"}]'
    cat <<JSON
{"pending":true,"violations":$V,"apt":{"upgrade":[{"kind":"upgrade","package":"libtiff6","old":"1","new":"2"},{"kind":"upgrade","package":"python3-jwt","old":"1","new":"2"}],"autoremove":[],"fix_broken":[],"rc_purge":{"eligible":[],"protected":[]},"index_age_hours":1.0},"snap":{"available":true,"refresh":[],"prune":[],"error":null},"system":{"dkms_problems":[],"required_services_down":[],"firmware":{"updates":[]}},"notes":[]}
JSON
    exit 10 ;;
  --restart-report)
    B='[]'; [ "$BLOCKERS" = 1 ] && B='["DKMS: nvidia missing for the newest kernel"]'
    S='["smbd.service","dbus.service","gdm3"]'; [ "$NO_SERVICES" = 1 ] && S='[]'
    cat <<JSON
{"restart":{"action":"$ACTION","headline":"x","reasons":["kernel"],"services":$S,"unsafe_services":["dbus.service"],"services_known":true,"blockers":$B,"reboot_safe":true,"guests_stopped_first":[],"notes":[],"next_steps":[]}}
JSON
    case "$ACTION" in reboot) exit 12 ;; services) exit 11 ;; *) exit 0 ;; esac ;;
  --yes)
    echo "apply all" >> "$DIR/calls.log"
    trap 'echo "got SIGINT"; exit 130' INT
    i=1
    while [ "$i" -le "$STEPS" ]; do echo "stage $i"; sleep "$DELAY" & wait $!; i=$((i+1)); done
    echo "done"; exit "${APPLY_EXIT:-0}" ;;
  --restart) echo "restart $2 $3"; echo "engine $*" >> "$DIR/calls.log"; exit "${RESTART_EXIT:-0}" ;;
esac
echo "unknown args: $*" >&2; exit 2
