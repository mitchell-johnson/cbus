"""Compare matched CNI pacing intervals. Read only. All times are UTC."""
from collections import Counter, defaultdict
from pathlib import Path
from datetime import datetime, timezone
import argparse
import time
from report import read_spans, stats


def compare(rows):
    groups = defaultdict(list)
    poll = None
    for timestamp, name, attrs in sorted(rows, key=lambda row: row[0]):
        if name == "start":
            poll = None
        if "cni.sweep_gap_ms" not in attrs:
            continue
        gap = int(attrs["cni.sweep_gap_ms"])
        if name == "resync":
            poll = timestamp
        if poll is not None:
            groups[gap].append((timestamp, name, attrs, timestamp - poll))

    for gap, group in sorted(groups.items()):
        counts = Counter()
        times = defaultdict(list)
        for t, name, attrs, since in group:
            if name == "switch":
                status = attrs["cni.delivery"]
                counts["switch_" + status] += 1
                if status == "confirmed":
                    ms = int(attrs["cni.elapsed_ms"])
                    times["switch"].append(ms)
                    times["switch_during_poll" if since <= 5 else "switch_outside_poll"].append(ms)
            elif name in ("response", "timeout"):
                kind = attrs["cni.kind"]
                counts[kind + "_" + name] += 1
                if kind == "interactive":
                    queued = int(attrs["cni.queue_ms"])
                    times["interactive_queue"].append(queued)
                    if name == "response":
                        times["interactive_total"].append(queued + int(attrs["cni.elapsed_ms"]))
            else:
                counts[name] += 1
        print("gap_ms", gap, "events", dict(sorted(counts.items())))
        if counts["resync"]:
            for key in ["collapse", "binary_timeout", "level_timeout", "busy", "disconnect"]:
                print(f"{key}/100 polls {100*counts[key]/counts['resync']:.2f}", end="  ")
            print()
        for metric, values in sorted(times.items()):
            print(metric, "ms n", len(values), stats(values))


if __name__ == "__main__":
    args = argparse.ArgumentParser()
    args.add_argument("--hours", type=float, default=96)
    args.add_argument("--after", type=float, default=0)
    args.add_argument("--cap", type=int, choices=[1, 2, 4])
    options = args.parse_args()
    now = time.time()
    cutoff = max(options.after, now - options.hours * 3600)
    rows = [row for row in read_spans(Path(__file__).resolve().parent / "records", cutoff)
            if options.cap is None or int(row[2].get("cni.window_cap", -1)) == options.cap]
    polls = sorted(t for t, n, a in rows if n == "resync" and "cni.sweep_gap_ms" in a)
    if not polls:
        raise SystemExit("No instrumented polls in this interval")
    print("First poll", datetime.fromtimestamp(polls[0], timezone.utc).isoformat(),
          "latest age seconds", round(now - polls[-1]), "gaps >90 seconds",
          sum(b-a > 90 for a, b in zip(polls, polls[1:])))
    compare(rows)
