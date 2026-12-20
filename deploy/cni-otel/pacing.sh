#!/bin/sh
# Run on the Mac mini. The daemon rereads the setting at the next sweep.
set -eu
case "${1:-}" in
  trial) value="trial $(($(date +%s) + 72*3600))" ;;
  0|250|500) value=$1 ;;
  *) echo 'usage: sh pacing.sh trial|0|250|500' >&2; exit 2 ;;
esac
docker exec cbus sh -ec '
  test "$CMQTTD_SWEEP_PACING_FILE" = /var/lib/cmqttd/sweep-pacing
  cd /var/lib/cmqttd
  umask 077
  temp=$(mktemp ./sweep-pacing.XXXXXX)
  printf "%s\n" "$1" > "$temp"
  mv -f "$temp" sweep-pacing
  cat sweep-pacing
' sh "$value"
printf '%s %s\n' "$(date -u +%FT%TZ)" "$value" >> pacing-history.txt
