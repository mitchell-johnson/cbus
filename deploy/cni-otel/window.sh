#!/bin/sh
# Write only the daemon's opt-in flow limit. No lighting commands.
set -eu
case "${1:-}" in
  auto) value=auto ;;
  1|2|4) value=$1 ;;
  *) echo "usage: sh window.sh auto|1|2|4 [temporary]" >&2; exit 2 ;;
esac
case "${2:-}" in
  temporary) value="$value $(($(date +%s) + 600))" ;;
  "") ;;
  *) exit 2 ;;
esac
docker exec cbus sh -ec '
  test "$CMQTTD_WINDOW_FILE" = /var/lib/cmqttd/window-limit
  cd /var/lib/cmqttd
  umask 077
  temp=$(mktemp ./window-limit.XXXXXX)
  printf "%s\n" "$1" > "$temp"
  mv -f "$temp" window-limit
  cat window-limit
' sh "$value"
printf '%s %s\n' "$(date -u +%FT%TZ)" "$value" >> window-history.txt
