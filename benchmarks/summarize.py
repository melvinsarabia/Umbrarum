"""Validate a full release measurement set and print reproducible Markdown tables."""

import argparse
import csv
import math
import statistics
from collections import defaultdict
from pathlib import Path

MODES = {"http": (1, 2), "browser": (2,), "hybrid": (1, 2), "pressure": (2,)}
PLATFORMS = {"win32": "Windows", "linux": "Linux under WSL2"}
ENGINES = {"none": "Direct", "obscura": "Obscura", "chrome": "Chrome", "patched": "Extension"}
STAGES = ("open", "seed", "export", "view", "capture", "import", "done", "close")
MIB = 1 << 20
WINDOWS_COUNTERS = {"controller_cycles", "fixture_cycles", "observed_browser_cycles",
                    "cycle_access_failures"}
PSS_COUNTERS = {"browser_pss_warm", "browser_pss_idle", "browser_pss_peak"}
PRIMARY = set("""
    platform mode engine concurrency replicate checked_bytes elapsed_ns errors max_us
    p50_us p95_us peak_reserved reported_drops results first_us rate external_s
    group_cpu_s controller_cpu_s fixture_cpu_s monitor_cpu_s group_memory_peak
    controller_rss_peak handles_ready handles_warm handles_end handles_stopped
    rss_ready rss_warm rss_end rss_stopped samples browser_processes_peak
    browser_rss_peak pss_samples tree_rss_peak controller_handles_peak
    browser_handles_peak access_denials sampling_races browser_rss_warm
    browser_rss_idle browser_handles_warm browser_handles_idle browser_processes_idle
    idle_denied verified_exchanges children_after_close
""".split()) | WINDOWS_COUNTERS | PSS_COUNTERS | {f"{stage}_mean_us" for stage in STAGES}
CHECKPOINT = set("""
    platform mode engine state block flows verified_exchanges checked_bytes reported_drops
    controller_rss controller_handles browser_processes browser_rss browser_pss browser_handles
    sampling_races access_denials group_peak_to_date
""".split())
PAIRED = {"platform", "engine", "replicate", "first", "rate_change_pct"} | {
    f"{side}_{field}" for side in ("sampled", "control")
    for field in ("results", "verified_exchanges", "checked_bytes", "errors", "children_after_close",
                  "rate", "elapsed_ns", "p95_us", "group_cpu_s", "monitor_cpu_s")
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def number(text):
    value = float(text)
    require(math.isfinite(value) and value >= 0, "negative or non-finite result")
    return value


def checked_rows(reader, columns, optional=frozenset()):
    """Reject ambiguous headers before DictReader can collapse duplicate names."""
    header = reader.fieldnames or []
    require(len(header) == len(columns) and set(header) == columns, "incorrect CSV columns")
    for row in reader:
        require(None not in row and None not in row.values(), f"truncated row {reader.line_num}")
        missing = {key for key in columns if not row[key].strip()}
        require(missing <= optional, f"missing fields in row {reader.line_num}: {sorted(missing - optional)}")
        yield row


def groups(files):
    """Reject partial or duplicate batches, inconsistent counts, and unrelated columns."""
    batches = defaultdict(list)
    raw = []
    schema = None
    for file in files:
        with file.open(newline="", encoding="utf-8") as stream:
            reader = csv.DictReader(stream)
            if schema is None:
                schema = reader.fieldnames
            require(reader.fieldnames == schema, "CSV columns differ between runs")
            for values in checked_rows(reader, PRIMARY, WINDOWS_COUNTERS | PSS_COUNTERS):
                platform, mode, engine = (values[k] for k in ("platform", "mode", "engine"))
                require(platform in PLATFORMS and mode in MODES and engine in ENGINES, "unknown profile")
                level = int(values["concurrency"])
                require(level in MODES[mode], "unknown concurrency")
                require((mode == "http") == (engine == "none"), "wrong engine for this mode")
                row = {k: number(v) if v else None for k, v in values.items()
                       if k not in ("platform", "mode", "engine")}
                count = row["results"]
                require(count == int(count) and count >= level, "invalid result count")
                require(row["verified_exchanges"] == count * 4, "wrong exchange count")
                require(row["checked_bytes"] == count * 65536, "wrong payload size")
                require(row["errors"] == row["children_after_close"] == 0, "failed work or cleanup")
                require(row["reported_drops"] == (count if mode == "pressure" else 0),
                        "wrong pressure loss count")
                require(row["p50_us"] <= row["p95_us"] <= row["max_us"], "invalid latency quantiles")
                require(row["first_us"] > 0 and row["elapsed_ns"] > 0, "invalid timing")
                elapsed = row["elapsed_ns"] / 1e9
                require(abs(count / elapsed - row["rate"]) <= 0.00001, "rate mismatch")
                # The external seconds field is rounded to six decimal places.
                require(row["external_s"] + 0.000000501 >= elapsed, "controller timer exceeds external timer")
                require(row["group_memory_peak"] and row["controller_rss_peak"] and row["samples"] > 0,
                        "missing resource observations")
                require((row["browser_processes_peak"] > 0) == (engine != "none"), "browser was not sampled")
                if engine == "none":
                    require(row["peak_reserved"] == row["browser_rss_peak"] == 0, "unexpected browser")
                else:
                    require(65536 <= row["peak_reserved"] <= 131072, "primary capture outside budget")
                    require(row["browser_rss_peak"] > 0, "no browser memory sample")
                if platform == "linux":
                    require((row["pss_samples"] > 0) == bool(row["browser_pss_peak"]), "inconsistent PSS")
                    require(all(row[k] is None for k in WINDOWS_COUNTERS), "unexpected Windows counters")
                else:
                    require(all(row[k] is not None for k in WINDOWS_COUNTERS), "missing Windows counters")
                    require(row["controller_cycles"] and row["fixture_cycles"], "missing cycle counters")
                stages = sum(row[f"{stage}_mean_us"] for stage in STAGES)
                require(stages * count / 1e6 <= elapsed * level + 0.001, "stage times exceed concurrency")
                key = (platform, mode, level, engine)
                batches[key].append(row)
                raw.append(values)
    require(raw, "empty measurement set")
    for key, rows in batches.items():
        reps = sorted(r["replicate"] for r in rows)
        require(len(reps) >= 5 and reps == list(range(1, len(reps) + 1)), f"replicate mismatch for {key}")
    for platform in {k[0] for k in batches}:
        engines = {k[3] for k in batches if k[0] == platform and k[3] != "none"}
        require(engines >= {"chrome","obscura"}, "missing a stock engine")
        for mode, levels in MODES.items():
            for level in levels:
                expected = engines if mode != "http" else ["none"]
                records = [batches[(platform, mode, level, engine)] for engine in expected]
                require(all(records), f"missing {mode} x {level}")
                require(len({len(r) for r in records}) == 1, "unbalanced replicates")
                require(len({r["results"] for rows in records for r in rows}) == 1, "unequal flows")
    return batches, raw


def series(rows, key, scale, per_flow):
    return [row[key] * scale / (row["results"] if per_flow else 1) for row in rows if row[key] is not None]


def median(rows, key, scale=1, digits=1, per_flow=False):
    values = series(rows, key, scale, per_flow)
    if not values:
        return "—"
    value = f"{statistics.median(values):.{digits}f}"
    return value if len(values) == len(rows) else f"{value} ({len(values)}/{len(rows)})"


def spread(rows, key, scale=1, digits=1, per_flow=False):
    values = series(rows, key, scale, per_flow)
    if not values:
        return "—"
    middle = median(rows, key, scale, digits, per_flow)
    return f"{middle} [{min(values):.{digits}f}–{max(values):.{digits}f}]"


def line(*items):
    print("| " + " | ".join(map(str, items)) + " |")


def header(*items):
    print()
    line("Profile", "C", *items)
    line("---", "---:", *(["---:"] * len(items)))


def table(batches, platform):
    for mode, levels in MODES.items():
        for level in levels:
            for engine, label in ENGINES.items():
                rows = batches.get((platform, mode, level, engine))
                if rows:
                    yield "HTTP" if mode == "http" else f"{label} {mode}", level, rows


def report(batches):
    for platform, title in PLATFORMS.items():
        sets = list(table(batches, platform))
        if not sets:
            continue
        print(f"\n## {title}")
        print("\n### End-to-end results")
        header("Flows/s", "First ms", "p50 ms", "p95 ms", "Group CPU ms/flow")
        for name, level, rows in sets:
            line(name, level, spread(rows, "rate", digits=2),
                 median(rows, "first_us", 0.001, 2), median(rows, "p50_us", 0.001, 2),
                 spread(rows, "p95_us", 0.001, 2), spread(rows, "group_cpu_s", 1000, 3, True))
        if platform == "win32":
            print("\n### Windows CPU cycles\n")
            print("Millions of cycles per verified flow. Job CPU time can report zero even "
                  "for a nonempty batch. Use these counts to inspect CPU work on this host. "
                  "Short-lived child processes can escape sampling.")
            header("Controller", "Observed children", "Controller + observed children", "Fixture")
            for name, level, rows in sets:
                costs = [dict(r, total_cycles=r["controller_cycles"] + r["observed_browser_cycles"])
                         for r in rows]
                line(name, level, *(spread(costs, key, 1e-6, 2, True) for key in
                                    ("controller_cycles", "observed_browser_cycles", "total_cycles", "fixture_cycles")))
        print("\n### Memory and processes")
        columns = ["Group peak MiB", "Controller RSS MiB", "Browser RSS MiB"]
        if platform == "linux":
            columns.append("Browser PSS MiB")
        header(*columns, "Max children", "Max controller / browser handles")
        for name, level, rows in sets:
            values = [spread(rows, "group_memory_peak", 1/MIB), median(rows, "controller_rss_peak", 1/MIB),
                      median(rows, "browser_rss_peak", 1/MIB)]
            if platform == "linux":
                values.append(median(rows, "browser_pss_peak", 1/MIB))
            peaks = [int(max(r[k] for r in rows)) for k in
                     ["browser_processes_peak", "controller_handles_peak", "browser_handles_peak"]]
            line(name, level, *values, peaks[0], f"{peaks[1]} / {peaks[2]}")
        print("\n### Time by operation")
        header(*[stage.title() + " ms" for stage in STAGES])
        for name, level, rows in sets:
            line(name, level, *(median(rows, f"{s}_mean_us", 0.001, 3) for s in STAGES))
        print("\n### Accounting checks")
        header("Controller CPU ms/flow", "Fixture CPU ms/flow", "Observer CPU ms/flow",
               "Controller MiB warm → stopped", "Handles warm → stopped", "Browser MiB warm → idle")
        for name, level, rows in sets:
            def change(before, after, scale, precision):
                return " → ".join(median(rows, key, scale, precision) for key in (before, after))
            line(name, level, *(median(rows, key, 1000, 3, True)
                               for key in ["controller_cpu_s", "fixture_cpu_s", "monitor_cpu_s"]),
                 change("rss_warm", "rss_stopped", 1/MIB, 1), change("handles_warm", "handles_stopped", 1, 0),
                 change("browser_rss_warm", "browser_rss_idle", 1/MIB, 1))
        included = [row for _, _, rows in sets for row in rows]
        print(f"\n{len(included):,} batches, {int(sum(r['results'] for r in included)):,} verified flows, "
              f"{int(sum(r['verified_exchanges'] for r in included)):,} checked exchanges and "
              f"{int(sum(r['reported_drops'] for r in included)):,} intentional secondary-queue drops. "
              "No failed flows or remaining browser children at the shutdown checks.")
        print(f"\n{int(sum(r['samples'] for r in included)):,} group samples, "
              f"{int(sum(r['sampling_races'] for r in included)):,} process-read races and "
              f"{int(sum(r['access_denials'] for r in included)):,} sampling permission denials.")
        if platform == "linux":
            print(f"{int(sum(r['pss_samples'] for r in included)):,} complete browser PSS samples.")
        else:
            print(f"{int(sum(r['cycle_access_failures'] for r in included)):,} missed process cycle queries.")
            print(f"{sum(r['group_cpu_s'] == 0 for r in included)} batches with zero recorded job CPU time.")


def checkpoints(files):
    """Verify a complete sequence per long-lived controller, including shutdown."""
    data = defaultdict(list)
    raw = []
    schema = None
    for file in files:
        with file.open(newline="", encoding="utf-8") as stream:
            reader = csv.DictReader(stream)
            schema = schema or reader.fieldnames
            require(schema == reader.fieldnames, "checkpoint schemas differ")
            for values in checked_rows(reader, CHECKPOINT, {"browser_pss"}):
                platform, mode, engine, state = (values[k] for k in ("platform", "mode", "engine", "state"))
                require(platform in PLATFORMS and engine in ENGINES, "unknown checkpoint profile")
                browser = engine != "none"
                require(mode == ("pressure" if browser else "http"), "wrong checkpoint mode")
                row = {k: number(v) if v else None for k, v in values.items()
                       if k not in ("platform", "mode", "engine", "state")}
                flows = row["block"] * (32 if browser else 2048)
                require(row["flows"] == flows and row["verified_exchanges"] == 4 * flows,
                        "incorrect checkpoint exchanges")
                require(row["checked_bytes"] == flows * 65536, "incorrect checkpoint payload")
                require(row["reported_drops"] == (flows if browser else 0), "incorrect checkpoint drops")
                require(row["controller_rss"] and row["controller_handles"] and row["group_peak_to_date"],
                        "missing controller measurements")
                require((row["browser_processes"] > 0) == (browser and state != "stopped"),
                        "unexpected worker count")
                if not browser or state == "stopped":
                    require(row["browser_handles"] == row["browser_rss"] == 0, "unexpected browser resources")
                data[platform, engine].append(dict(row, state=state))
                raw.append(values)
    require(raw and len({len(seq) for seq in data.values()}) == 1, "missing or unequal checkpoint counts")
    for platform in {key[0] for key in data}:
        require(all((platform, engine) in data for engine in ("none", "obscura", "chrome")),
                "incomplete stock checkpoint profiles")
    blocks = len(next(iter(data.values()))) - 2
    require(blocks >= 2, "at least two consecutive blocks are required")
    expected = [("warm", 0), *(("idle", i) for i in range(1, blocks + 1)), ("stopped", blocks)]
    for profile, seq in data.items():
        require([(r["state"], r["block"]) for r in seq] == expected,
                f"missing or out of order checkpoints for {profile}")
        peaks = [r["group_peak_to_date"] for r in seq]
        require(peaks == sorted(peaks), f"decreasing high-water mark for {profile}")
    return data, raw


def checkpoint_report(data):
    print("\n## Repeated-use checkpoints")
    blocks = len(next(iter(data.values()))) - 2
    print(f"\nEach cell shows warmup, block {blocks // 2}, block {blocks} and shutdown, "
          "in that order. Flow totals exclude warmup. "
          "RSS is sampled at idle checkpoints. Handles are file descriptors on Linux.")
    for platform, title in PLATFORMS.items():
        if (platform, "none") not in data:
            continue
        print(f"\n### {title} repeated use\n")
        line("Profile", "Flows", "Controller MiB", "Controller handles",
             "Browser MiB", "Browser handles", "Children")
        line("---", *(["---:"] * 6))
        for engine, label in ENGINES.items():
            seq = data.get((platform, engine))
            if not seq:
                continue
            points = [seq[0], seq[blocks // 2], seq[-2], seq[-1]]

            def readings(key):
                memory = key.endswith("rss")
                return " → ".join(f"{r[key]/MIB:.1f}" if memory else str(int(r[key])) for r in points)

            line(label, int(seq[-1]["flows"]), *(readings(k) for k in (
                "controller_rss", "controller_handles", "browser_rss", "browser_handles", "browser_processes")))


def pairs(files):
    """Validate the five alternating runs of each observer comparison."""
    data = defaultdict(list)
    raw = []
    schema = None
    profiles = defaultdict(list)
    for file in files:
        with file.open(newline="", encoding="utf-8") as stream:
            reader = csv.DictReader(stream)
            schema = schema or reader.fieldnames
            require(schema == reader.fieldnames, "observer schemas differ")
            for values in checked_rows(reader, PAIRED):
                platform, engine = values["platform"], values["engine"]
                require(platform in PLATFORMS and engine in ENGINES and engine != "none",
                        "unknown observer profile")
                if engine not in profiles[platform]:
                    profiles[platform].append(engine)
                rows = data[platform, engine]
                index = profiles[platform].index(engine)
                first = "sampled" if (len(rows) + index) % 2 == 0 else "control"
                require(int(values["replicate"]) == len(rows) + 1 and values["first"] == first,
                        "wrong pair sequence")
                row = {}
                for side in ("sampled", "control"):
                    trial = {k.removeprefix(side + "_"): number(v) for k, v in values.items()
                             if k.startswith(side + "_")}
                    require(trial["results"] == 64 and trial["verified_exchanges"] == 256
                            and trial["checked_bytes"] == 64 * 65536, "incomplete pair workload")
                    require(trial["errors"] == trial["children_after_close"] == 0,
                            "failed pair or incomplete shutdown")
                    require(trial["elapsed_ns"] > 0 and trial["p95_us"] > 0 and trial["rate"] > 0
                            and abs(64e9 / trial["elapsed_ns"] - trial["rate"]) <= 0.00001,
                            "invalid pair timing")
                    require(platform == "win32" or trial["group_cpu_s"] > 0, "missing group CPU")
                    row[side] = trial["rate"]
                    row[side + "_cores"] = trial["monitor_cpu_s"] * 1e9 / trial["elapsed_ns"]
                row["change"] = float(values["rate_change_pct"])
                change = 100 * (row["sampled"] / row["control"] - 1)
                require(abs(change - row["change"]) <= 0.000051, "incorrect paired rate change")
                rows.append(row)
                raw.append(values)
    require(raw and all(len(rows) == 5 for rows in data.values()), "expected five pairs per profile")
    for engines in profiles.values():
        require({"chrome", "obscura"}.issubset(engines), "missing a stock observer profile")
    return data, raw


def pair_report(data):
    print("\n## Sensitivity to sampling\n")
    print("Five two-session hybrid pairs per profile, with 64 flows per side. "
          "The percentage is the median of paired rate changes, with the minimum "
          "and maximum in brackets. Observer CPU is CPU seconds per second of "
          "measured work. Windows CPU times can be underreported.\n")
    line("Platform", "Engine", "Sampled flows/s", "Control flows/s", "Change %",
         "Observer CPU sampled / control")
    line("---", "---", *(["---:"] * 4))
    for (platform, engine), rows in data.items():
        cores = " / ".join(median(rows, side + "_cores", digits=3) for side in ("sampled", "control"))
        changes = [r["change"] for r in rows]
        change = (f"{statistics.median(changes):+.2f} "
                  f"[{min(changes):+.2f} to {max(changes):+.2f}]")
        line(PLATFORMS[platform], ENGINES[engine], median(rows, "sampled", digits=2),
             median(rows, "control", digits=2), change, cores)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--combine", type=Path, help="Write validated batches to a new CSV file")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--soak", action="store_true", help="Validate repeated-use idle checkpoints")
    mode.add_argument("--observer", action="store_true", help="Validate paired sampling comparisons")
    args = parser.parse_args()
    validate, display = groups, report
    if args.soak:
        validate, display = checkpoints, checkpoint_report
    elif args.observer:
        validate, display = pairs, pair_report
    batches, rows = validate(args.files)
    if args.combine:
        with args.combine.open("x", newline="", encoding="utf-8") as output:
            writer = csv.DictWriter(output, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    display(batches)


if __name__ == "__main__":
    main()
