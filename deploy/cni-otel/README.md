# CNI telemetry

The optional OpenTelemetry exporter runs in cmqttd. A bounded SDK batch
processor sends OTLP/HTTP protobuf to the local Collector. No PCI operation
waits on an HTTP response. Telemetry may be lost on crashes or prolonged
export failures. No bus payloads, labels or addresses are added to spans.

## Install on the Docker host

Run the main Compose stack first to create `cbus_default`. In this directory
(or a private copy with the three YAML files and report.py) run

```sh
mkdir -p records tempo-data
export CNI_UID=$(id -u) CNI_GID=$(id -g)
docker compose up -d
curl -fsS http://127.0.0.1:13200/ready
```

Readiness takes about 20 seconds. The defaults for bind mounts are UID 501
and GID 20. Persist overrides in the telemetry directory's .env when needed.
Use only on trusted Docker networks. The Collector is reachable at
`cni-collector:4318` on the C-Bus network. Tempo HTTP is bound to host
loopback on port 13200. Neither receiver requires authentication.

With an instrumented cmqttd image, set the following in the main stack's
private .env and recreate only cbus. This briefly disconnects C-Gate clients.

```dotenv
OTEL_EXPORTER_OTLP_TRACES_ENDPOINT=http://cni-collector:4318/v1/traces
```

Unset the variable and recreate cbus to disable tracing. Bring down this
telemetry stack before removing the main stack's network. Local Tempo blocks
have 10-day retention. The Collector also rotates JSON at 32 MiB with eight
backups and a 10-day age limit. Keep both storage directories private.
Monitor disk space. Tempo retention is time-based.

## Review

```sh
python3 report.py
curl -fsSG http://127.0.0.1:13200/api/search --data-urlencode 'q={ resource.service.name = "cmqttd" }' --data-urlencode 'limit=5'
docker compose ps
```

The report uses the Collector copy for full counts over the preceding
seven days. Compare first and last UTC times and resync gaps with uptime.
Gap detection assumes one resync per minute. Check Tempo separately for
ingestion. Individual traces cover one event or one response slot.

- `cni.response` measures time from a flushed write to the first matching
  status report or confirmation, including negative confirmations. It does
  not prove the command succeeded or the entire block arrived.
- `cni.timeout` means a response slot expired. Both spans carry kind,
  elapsed milliseconds, window limit at send, queued jobs including the
  current job, and milliseconds from transport enqueue through flush.
  Silent frames have no response measurement.
- `cni.busy` records an explicit PCI rejection. `cni.collapse` and
  `cni.recovery` mark window reduction and first regrowth. `cni.retry`
  records a retransmission. `cni.confirmation_expired` records a code
  reservation timeout, which can also follow cancellation or a late ACK.
- `cni.give_up`, `cni.disconnect`, `cni.reconnect` and `cni.start` track
  failures and service lifecycle. `cni.resync` marks periodic sweep enqueue.
- The 400 ms slow-response flag and three-second post-resync interval are
  reporting thresholds only. Correlation alone cannot identify the cause.
  Compare collapses per 100 polls and separate startup from steady state.

## Optional sweep pacing trial

Set `CMQTTD_SWEEP_PACING_FILE=/var/lib/cmqttd/sweep-pacing` in the daemon
environment to opt in. The file lives in the persistent state volume. With
no file or an expired or invalid setting, the extra gap is zero. On the Docker
host, `sh pacing.sh trial` starts a 72-hour trial. Every seven minutes the
selected extra interval cycles through 0, 250 and 500 milliseconds. The daemon
loads it at periodic resync or reconnect. Each sweep uses one setting. Batches
over eight requests skip extra pacing. The trial is intended for the site's
four-request, 60-second sweep. Do not run it on a shorter cycle than the sweep.
Use `sh pacing.sh 0` to restore normal operation or pass 250 or 500 to hold
a measured setting. Failed MQTT lighting delivery during added pacing suspends
the extra gap for an hour in the current process. Interactive sends, readbacks
and retries never sleep on the sweep timer.

Run `python3 compare.py --hours 12` and `python3 compare.py --hours 96` for
recent and cumulative timing by gap. The report excludes pre-instrumentation
and initial startup. Spans carry the pacing setting at completion, so an
operation crossing a change can be attributed to the next setting.

- `cni.switch` measures MQTT command enqueue through PCI confirmation,
  rejection or uncertainty. It includes command queueing and excludes the
  subsequent physical readback. Check delivery failures before latency.
- Interactive transport responses cover more than lighting and may include
  negative replies. `cni.negative_ack` counts negative confirmations.
- Compare confirmation percentiles during the first five seconds after each
  resync and outside it. Check sample sizes, coverage and network failures.
  A missing status reply is separate from a failed switch. The same actions
  may appear in both transport and MQTT spans. Do not sum them.

## Transmission window

Set `CMQTTD_WINDOW_FILE=/var/lib/cmqttd/window-limit` in the cmqttd
environment to enable runtime changes. On the Docker host use
`sh window.sh 2 temporary` for a ten-minute test, `sh window.sh 1` to
persist a cap of one, or `sh window.sh auto` to restore the default
adaptive policy. The setting is checked every second. Accepted numeric
limits are 1, 2 and 4, optionally followed by an expiry Unix timestamp
no more than 900 seconds ahead. Empty, invalid, missing or expired
settings revert to the default policy. No restart is needed after opt-in.

A numeric setting requests that initial window and ceiling. Pending replies
drain normally. Existing congestion pauses and collapsed windows still apply.
New busy indications and repeated timeouts can reduce the window. The
retransmit lane still bypasses the window. Check actual `cni.window` on
interactive responses as well as `cni.window_cap` on all new spans. A limit
of four and the default policy share the same ceiling. Inspect
`window-history.txt` to distinguish them.

Use `python3 -B compare.py --after UNIX_SECONDS --cap 1` to exclude
deliberate load tests and earlier settings from comparisons. Supply the
epoch at which the setting was selected and its numeric ceiling. Keep
background pacing and test cadence comparable. Check MQTT confirmations,
bus state transitions and missed replies separately. The history files
contain settings and timestamps only.
