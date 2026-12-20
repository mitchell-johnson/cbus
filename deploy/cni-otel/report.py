#!/usr/bin/env python3
"""Summarise a rolling week of Collector JSON spans without Tempo search limits."""
from bisect import bisect_right
from collections import Counter, defaultdict
from datetime import datetime, timezone
import json
import math
from pathlib import Path
import time


def read_spans(root, cutoff):
    for path in root.glob("cni*.json"):
        with path.open() as stream:
            for line in stream:
                if not line.endswith("\n"):  # live exporter may be appending
                    continue
                for resource in json.loads(line)["resourceSpans"]:
                    for scope in resource["scopeSpans"]:
                        for span in scope["spans"]:
                            end = int(span["endTimeUnixNano"]) / 1e9
                            if end >= cutoff and span["name"].startswith("cni."):
                                attrs = {a["key"]: next(iter(a["value"].values()))
                                         for a in span.get("attributes", [])}
                                yield end, span["name"][4:], attrs


def stats(values):
    values = sorted(values)
    return " ".join(f"{k}={values[math.ceil(p*len(values))-1]}"
                    for k, p in [("p50", .5), ("p95", .95), ("p99", .99), ("max", 1)])


def report(rows, now):
    rows = sorted(rows, key=lambda row: row[0])
    if not rows:
        raise SystemExit("No CNI spans found in the last seven days")
    utc = lambda t: datetime.fromtimestamp(t, timezone.utc).isoformat(timespec="seconds")
    print("UTC", utc(rows[0][0]), "to", utc(rows[-1][0]),
          "latest age (s)", round(now - rows[-1][0]))
    polls = [t for t, name, _ in rows if name == "resync"]
    gaps = [b-a for a, b in zip(polls, polls[1:]) if b-a > 90]
    print("Resync gaps >90s", len(gaps), "longest gap (s)", round(max(gaps, default=0)))
    print("Events", dict(Counter(name for _, name, _ in rows)))
    near, affected, daily = Counter(), set(), defaultdict(Counter)
    times, queues, depths, failures = defaultdict(list), [], [], Counter()
    for t, name, attrs in rows:
        day = daily[utc(t)[:10]]
        day[name] += 1
        i = bisect_right(polls, t)-1
        if i >= 0 and t-polls[i] <= 3:
            near[name] += 1
            if name in {"timeout", "collapse", "busy", "disconnect"}:
                affected.add(i)
        if name in {"response", "timeout"}:
            kind = attrs["cni.kind"]
            queues.append(int(attrs["cni.queue_ms"]))
            depths.append(int(attrs["cni.queue_depth"]))
            if name == "response":
                ms = int(attrs["cni.elapsed_ms"])
                times[kind].append(ms)
                if ms >= 400:
                    day["responses_ge_400ms"] += 1
            else:
                failures[kind] += 1
    print("Events within 3s of poll", dict(near))
    print("Polls followed by timeout, collapse, busy or disconnect", len(affected), "/", len(polls))
    for kind in sorted(set(times) | set(failures)):
        vals = times[kind]
        print(kind, "responses", len(vals), "timeouts", failures[kind],
              "response ms", stats(vals) if vals else "n/a")
    if queues:
        print("Queue ms", stats(queues), "peak depth including current job", max(depths))
    for day, counts in daily.items():
        print(day, dict(counts))


if __name__ == "__main__":
    now = time.time()
    report(read_spans(Path(__file__).resolve().parent / "records", now-7*86400), now)
