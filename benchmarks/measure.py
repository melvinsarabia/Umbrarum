"""Release workload observer. Use python -B. See README.md for the protocol."""
import argparse
import csv
import json
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

import psutil
from accounting import Cycles, Group, Samples, footprint, high_water

STAGES = ["open", "seed", "export", "view", "capture", "import", "done", "close"]


def cpu(process):
    t = process.cpu_times()
    return t.user + t.system


class Endpoint:
    def __init__(self, args):
        self.q = queue.Queue()
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  text=True, encoding="utf-8", bufsize=1)
        self.worker = threading.Thread(target=self.read, daemon=True)
        self.worker.start()

    def read(self):
        for line in self.p.stdout:
            self.q.put(line)
        self.q.put(None)

    def send(self, msg):
        self.p.stdin.write(msg + "\n")
        self.p.stdin.flush()

    def receive(self, phase, samples=None, period=0.05):
        deadline = time.monotonic() + 240
        while time.monotonic() < deadline:
            try:
                line = self.q.get(timeout=period)
            except queue.Empty:
                if samples:
                    samples.sample()
                continue
            if line is None:
                raise RuntimeError(f"process ended before {phase}, status {self.p.poll()}")
            message = json.loads(line)
            if message.get("phase") != phase:
                raise RuntimeError(f"expected {phase}, received {message}")
            return message
        raise TimeoutError(phase)

    def __enter__(self):
        return self

    def __exit__(self, kind, value, trace):
        if self.p.poll() is None:
            try:
                self.send("exit")
                self.p.wait(timeout=12)
            except (BrokenPipeError, OSError, subprocess.TimeoutExpired):
                if self.p.poll() is None:
                    self.p.kill()
                self.p.wait(timeout=10)
        self.worker.join(timeout=2)
        self.p.stdin.close()
        self.p.stdout.close()
        if kind is None and self.p.returncode != 0:
            raise RuntimeError(f"process exited with {self.p.returncode}")


def check(server, count):
    server.send("stats")
    response = server.receive("stats")
    if response["rejected"] != 0 or response["tickets"] != count or response["accepted"] != [count] * 4:
        raise ValueError(f"server did not confirm {count} complete flows: {response}")


def command_for(binary):
    if sys.platform == "linux":
        # A desktop session bus can give Chrome a separate transient app scope.
        # Keep both headless engines in this job without changing the host bus.
        return ["systemd-run", "--user", "--scope", "--quiet", "env",
                "DBUS_SESSION_BUS_ADDRESS=unix:path=/dev/null", binary]
    return [binary]


def check_batch(measured, mode, number):
    if measured["results"] != number or measured["errors"]:
        raise ValueError("invalid controller result count")
    if measured["checked_bytes"] != 65536 * number:
        raise ValueError("invalid payload byte count")
    if measured["reported_drops"] != (number if mode == "pressure" else 0):
        raise ValueError("unexpected observer losses")


def stop(worker, group, pid, samples=None):
    worker.send("stop")
    worker.receive("stopped", samples)
    deadline = time.monotonic() + 5
    while group.pids() != {pid} and time.monotonic() < deadline:
        time.sleep(0.05)
    if group.pids() != {pid}:
        raise RuntimeError("browser processes survived shutdown")


def measure(args, mode, engine, concurrency, number, replicate, *, sample_during_work=True):
    command = command_for(args.binary)
    with Endpoint([args.binary, "site"]) as server:
        origin = server.receive("site")["origin"]
        fixture = psutil.Process(server.p.pid)
        with Endpoint([*command, origin, mode, engine, str(concurrency), str(number)]) as worker:
            pid = worker.receive("ready")["pid"]
            root = psutil.Process(pid)
            group = Group(pid)
            cycles = None
            try:
                samples = Samples(pid, group)
                start_rss, start_handles = footprint(pid)
                worker.send("start")
                warm = worker.receive("warm", samples)
                if warm["count"] != 1 + 2 * concurrency:
                    raise ValueError("unexpected warmup count")
                check(server, warm["count"])
                browser_pid = warm["browser_pid"]
                if bool(browser_pid) != (mode != "http"):
                    raise ValueError("unexpected browser ownership")
                if browser_pid and browser_pid not in group.pids():
                    raise ValueError("launched browser outside measured process group")
                warm_rss, warm_handles = footprint(pid)
                samples.sample()
                warm_tree = Samples(pid, group)
                warm_tree.sample()
                if sys.platform == "win32":
                    cycles = Cycles(pid, fixture.pid)
                    cycles.observe(group.pids() | {fixture.pid}, initial=True)
                    samples.cycles = cycles
                fixture_before = cpu(fixture)
                monitor_before = time.process_time()
                own_before = cpu(root)
                group_before, _ = group.usage()
                # Python 3.12 on Windows can expose 15.625 ms ticks through
                # monotonic(). Compare the inner timer to a high-resolution
                # counter spanning both sides of the control pipe instead.
                start = time.perf_counter_ns()
                worker.send("run")
                measured = worker.receive("measured", samples if sample_during_work else None)
                external_ns = time.perf_counter_ns() - start
                group_after, _ = group.usage()
                own_after = cpu(root)
                fixture_after = cpu(fixture)
                monitor = time.process_time() - monitor_before
                cycle_stats = {"controller_cycles": "", "fixture_cycles": "",
                               "observed_browser_cycles": "", "cycle_access_failures": ""}
                if cycles:
                    cycles.observe(group.pids())
                    cycle_stats = cycles.row()
                    cycles.close()
                    samples.cycles = None
                check(server, warm["count"] + number)
                if browser_pid and browser_pid not in group.pids():
                    raise ValueError("browser changed scope during measurement")
                check_batch(measured, mode, number)
                samples.sample()
                end_rss, end_handles = footprint(pid)
                if browser_pid:
                    time.sleep(0.25)
                idle_tree = Samples(pid, group)
                idle_tree.sample()
                stop(worker, group, pid, samples)
                stopped_rss, stopped_handles = footprint(pid)
                _, peak = group.usage()
                elapsed = measured["elapsed_ns"] / 1e9
                if not elapsed > 0 or external_ns < measured["elapsed_ns"]:
                    raise ValueError(f"invalid timing: controller {measured['elapsed_ns']} ns, "
                                     f"external {external_ns} ns")
                stages = measured.pop("stages_ns")
                measured.pop("phase")
                return {
                    "platform": sys.platform, "mode": mode, "engine": engine, "concurrency": concurrency,
                    "replicate": replicate, **measured, "first_us": warm["first_us"],
                    "rate": round(number / elapsed, 5), "external_s": round(external_ns / 1e9, 6),
                    "group_cpu_s": round(group_after - group_before, 6),
                    "controller_cpu_s": round(own_after - own_before, 6),
                    "fixture_cpu_s": round(fixture_after - fixture_before, 6),
                    "monitor_cpu_s": round(monitor, 6), **cycle_stats,
                    "group_memory_peak": peak, "controller_rss_peak": high_water(root),
                    "handles_ready": start_handles, "handles_warm": warm_handles, "handles_end": end_handles,
                    "handles_stopped": stopped_handles, "rss_ready": start_rss, "rss_warm": warm_rss,
                    "rss_end": end_rss, "rss_stopped": stopped_rss, **samples.row(),
                    "browser_rss_warm": warm_tree.rss, "browser_rss_idle": idle_tree.rss,
                    "browser_pss_warm": warm_tree.pss or "", "browser_pss_idle": idle_tree.pss or "",
                    "browser_handles_warm": warm_tree.handles, "browser_handles_idle": idle_tree.handles,
                    "browser_processes_idle": idle_tree.procs, "idle_denied": idle_tree.denied,
                    "verified_exchanges": number * 4, "children_after_close": 0,
                    **{f"{stage}_mean_us": round(ns / (1000 * number), 2)
                       for stage, ns in zip(STAGES, stages, strict=True)}
                }
            finally:
                if cycles:
                    cycles.close()
                group.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--flows", type=int, default=64)
    parser.add_argument("--http-flows", type=int, default=4096)
    parser.add_argument("--modes", nargs="+", default=["http", "browser", "hybrid", "pressure"],
                        choices=["http", "browser", "hybrid", "pressure"])
    parser.add_argument("--engines", nargs="+", default=["obscura", "chrome"], choices=["obscura", "chrome", "patched"])
    parser.add_argument("--diagnostic", action="store_true")
    args = parser.parse_args()
    if args.runs < 1 or not all(2 <= n <= 1_000_000 for n in [args.flows, args.http_flows]):
        parser.error("use positive runs and between 2 and 1,000,000 flows per batch")
    if len(set(args.modes)) != len(args.modes) or len(set(args.engines)) != len(args.engines):
        parser.error("select each mode and engine at most once")
    args.binary = str(args.binary.resolve(strict=True))
    with args.output.open("x", encoding="utf-8", newline="") as stream:
        writer = None
        for replicate in range(1, args.runs + 1):
            offset = (replicate - 1) % len(args.engines)
            order = args.engines[offset:] + args.engines[:offset]
            for mode in args.modes:
                number = args.http_flows if mode == "http" else args.flows
                engines = ["none"] if mode == "http" else order
                for c in ([1, 2] if mode in ("http", "hybrid") else [2]):
                    for engine in engines:
                        print(f"{replicate} {mode} {engine} x{c}", flush=True)
                        row = measure(args, mode, engine, c, number, replicate)
                        if writer is None:
                            writer = csv.DictWriter(stream, fieldnames=row)
                            writer.writeheader()
                        writer.writerow(row)
                        stream.flush()
                        if args.diagnostic:
                            print(json.dumps(row), flush=True)


if __name__ == "__main__":
    main()
