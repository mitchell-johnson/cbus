# CNI transmission window benchmark

**One outstanding request gave the most consistent switching under this load.**
Across two runs at that limit, the gateway confirmed all 60 commands in order
without a retry. Two confirmations took longer than 500 ms. At limits of two
and four, 29 of 60 confirmations exceeded 500 ms and the transport retried
four times in total.

The deployment retained a limit of one. This result applies to the tested
interface and workload. It does not establish a universal setting for other
interfaces or a preferred background polling interval.

## Results

The table pools individual command timings by window limit. Times are in
milliseconds from MQTT command enqueue in the Rust gateway to PCI delivery
confirmation, including queueing and excluding the subsequent state readback.

| Window limit | Confirmed | p50 | p95 | Maximum | Over 500 ms | Retries | Observed transitions |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 60/60 | 228 | 445 | 524 | 2 | 0 | 58 |
| 2 | 30/30 | 467 | 2,461 | 2,815 | 15 | 2 | 26 |
| 4 | 30/30 | 450 | 2,367 | 2,727 | 14 | 2 | 26 |

All 120 commands received delivery confirmations in order. Bus reports
showed 110 distinct transitions. Intermediate states can change before a
readback arrives, so the remaining ten transitions are unverified. A response
slot timeout can precede a successful confirmation. Each larger window had
one interactive timeout, and the two-slot run also had one level readback
timeout.

### Individual runs in test order

| Run | Window limit | p50 (ms) | p95 (ms) | Maximum (ms) | Over 500 ms | Observed transitions |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 1 | 294 | 497 | 524 | 1 | 28 |
| 2 | 4 | 450 | 2,367 | 2,727 | 14 | 26 |
| 3 | 2 | 467 | 2,461 | 2,815 | 15 | 26 |
| 4 | 1 | 161 | 445 | 505 | 1 | 30 |

Both one-slot runs had lower p95 latency than either larger window.
The difference between the two one-slot runs also shows why a single short
run is insufficient for estimating typical latency. The larger windows
were each tested once. No scheduled sweep overlapped these bursts.

## Method

- Send 30 alternating ON and OFF commands per run, with a 500 ms pause
  between publishes. Measured median publish intervals ranged from 511 to
  513 ms. Keep the target, gateway build and request sequence constant.
- Start each burst between periodic sweeps. Keep the 60-second resync interval,
  500 ms extra gap between background sweep requests and 30 ms transport
  minimum write gap constant. Leave post-command readbacks enabled.
- Verify the active window on every interactive response or timeout.
  The limit counts outstanding response slots. Retransmits use a separate
  lane and remain subject to the minimum write gap and busy pause.
- Record OpenTelemetry `cni.switch` elapsed times and count transport
  retries and timeouts separately. Match MQTT delivery results in request
  order. Count bus-originated state changes from the initial state, excluding
  command echoes and repeated reports of the same state. Verify the final
  state after each burst.

## Data and reproduction

[Command timings](cni-window-commands.csv) contains one row per confirmed
command in sequence order. [Run totals](cni-window-runs.csv) includes
transport counters, observed transitions and MQTT round-trip timings.
The latter measure from broker-observed publication to the command result,
which includes additional messaging overhead.

Percentiles use nearest rank, taking the value at one-based position
`ceil(p × N)` after sorting. For even sample counts this p50 is the lower
middle value. Run the following from this directory with Python 3 to
reproduce the pooled latency results.

```python
import csv
from collections import defaultdict
from math import ceil

samples = defaultdict(list)
with open("cni-window-commands.csv", newline="") as stream:
    for row in csv.DictReader(stream):
        samples[int(row["window_cap"])].append(int(row["confirmation_ms"]))

for cap, values in sorted(samples.items()):
    values.sort()
    n = len(values)
    p50, p95 = (values[ceil(p * n) - 1] for p in (0.50, 0.95))
    print(cap, n, p50, p95, max(values), sum(ms > 500 for ms in values))
```
