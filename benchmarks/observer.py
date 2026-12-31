"""Pair the checked hybrid workload with and without in-flight process sampling."""

import argparse
import csv
from pathlib import Path
import statistics
import sys

from measure import measure


def pair(args, engine, replicate, sample_first):
    results = {}
    for sampling in (sample_first, not sample_first):
        print(engine, replicate, "sampling" if sampling else "control", flush=True)
        row = measure(args, "hybrid", engine, 2, 64, replicate, sample_during_work=sampling)
        results[sampling] = row
    # measure() independently validates both batches, including group shutdown.
    summary = {"platform": sys.platform, "engine": engine, "replicate": replicate,
               "first": "sampled" if sample_first else "control"}
    for enabled, label in [(True, "sampled"), (False, "control")]:
        for k in ("results", "verified_exchanges", "checked_bytes", "errors", "children_after_close",
                  "rate", "elapsed_ns", "p95_us", "group_cpu_s", "monitor_cpu_s"):
            summary[f"{label}_{k}"] = results[enabled][k]
    summary["rate_change_pct"] = round(100 * (results[True]["rate"] / results[False]["rate"] - 1), 4)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--engines", nargs="+", default=["obscura", "chrome"],
                        choices=["obscura", "chrome", "patched"])
    args = parser.parse_args()
    if len(args.engines) != len(set(args.engines)):
        parser.error("choose each profile at most once")
    args.binary = str(args.binary.resolve(strict=True))
    profiles = {name: [] for name in args.engines}
    with args.output.open("x", encoding="utf8", newline="") as stream:
        writer = None
        for r in range(5):
            offset = r % len(args.engines)
            for engine in args.engines[offset:] + args.engines[:offset]:
                row = pair(args, engine, r + 1, (r + args.engines.index(engine)) % 2 == 0)
                if writer is None:
                    writer = csv.DictWriter(stream, fieldnames=list(row), lineterminator="\n")
                    writer.writeheader()
                writer.writerow(row)
                stream.flush()
                profiles[engine].append(row["rate_change_pct"])
    for engine, changes in profiles.items():
        print(f"{engine} median rate change {statistics.median(changes):+.2f}% "
              f"[{min(changes):+.2f}%, {max(changes):+.2f}%]")


if __name__ == "__main__":
    main()
