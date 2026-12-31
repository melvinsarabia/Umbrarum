"""Observe idle resources after consecutive batches in one process. See README.md."""

import argparse
import csv
import json
import sys
import time
from pathlib import Path

from accounting import Group, Samples, footprint
from measure import Endpoint, check, check_batch, command_for, stop


def series(binary, engine, blocks, size, settle=0):
    mode = "http" if engine == "none" else "pressure"
    with Endpoint([binary, "site"]) as server:
        origin = server.receive("site")["origin"]
        args = [*command_for(binary), origin, mode, engine, "2", str(size), str(blocks)]
        with Endpoint(args) as worker:
            pid = worker.receive("ready")["pid"]
            group = Group(pid)
            rows = []
            try:
                worker.send("start")
                warm = worker.receive("warm")
                leader = warm["browser_pid"]
                if warm["count"] != 5 or bool(leader) != (mode == "pressure"):
                    raise ValueError("wrong warmup or process ownership")
                check(server, 5)

                def snapshot(state, block, delay=0.25):
                    # There are no in-flight workflows while the driver is idle.
                    if state != "stopped":
                        time.sleep(delay)
                        if leader and leader not in group.pids():
                            raise RuntimeError("lost the original browser process")
                    current = Samples(pid, group)
                    current.sample()
                    if (state == "stopped" or not leader) and current.procs:
                        raise RuntimeError("unexpected child at idle checkpoint")
                    rss, handles = footprint(pid)
                    count = block * size
                    row = {
                        "platform": sys.platform, "mode": mode, "engine": engine,
                        "state": state, "block": block, "flows": count,
                        "verified_exchanges": count * 4, "checked_bytes": count * 65536,
                        "reported_drops": count if mode == "pressure" else 0,
                        "controller_rss": rss, "controller_handles": handles,
                        "browser_processes": current.procs, "browser_rss": current.rss,
                        "browser_pss": current.pss if current.pss_samples else "",
                        "browser_handles": current.handles, "sampling_races": current.races,
                        "access_denials": current.denied, "group_peak_to_date": group.usage()[1],
                    }
                    if settle:
                        print(json.dumps(row), flush=True)
                    # Only complete blocks and shutdown contribute to the CSV.
                    if state != "settled":
                        rows.append(row)

                snapshot("warm", 0)
                for block in range(1, blocks + 1):
                    worker.send("run")
                    check_batch(worker.receive("measured"), mode, size)
                    check(server, 5 + block * size)
                    snapshot("idle", block)
                    print(engine, block, "checked", block * size, "flows", flush=True)
                if settle:
                    snapshot("settled", blocks, delay=settle)
                    check(server, 5 + blocks * size)
                stop(worker, group, pid)
                snapshot("stopped", blocks)
                return rows
            finally:
                group.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--blocks", type=int, default=16)
    parser.add_argument("--settle", type=int, default=0, metavar="SECONDS",
                        help="Log JSON checkpoints and an extra sample after this much idle time")
    parser.add_argument("--engines", nargs="+", choices=["none", "obscura", "chrome", "patched"],
                        default=["none", "obscura", "chrome"])
    args = parser.parse_args()
    if args.settle < 0:
        parser.error("--settle must be nonnegative")
    if len(args.engines) != len(set(args.engines)) or not 1 <= args.blocks <= 488:
        parser.error("use unique profiles and 1 to 488 blocks")
    binary = str(args.binary.resolve(strict=True))
    with args.output.open("x", newline="", encoding="utf8") as out:
        writer = None
        for engine in args.engines:
            rows = series(binary, engine, args.blocks, 2048 if engine == "none" else 32,
                          settle=args.settle)
            if writer is None:
                writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator="\n")
                writer.writeheader()
            writer.writerows(rows)
            out.flush()


if __name__ == "__main__":
    main()
