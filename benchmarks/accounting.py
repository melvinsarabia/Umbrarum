"""OS counters for one benchmark instance. No machine-wide configuration."""

import ctypes as ct
from pathlib import Path
import sys
import psutil


class Scope:
    """A dedicated systemd --user scope on Linux. Includes exited children."""

    def __init__(self, pid):
        text = Path(f"/proc/{pid}/cgroup").read_text()
        name = next(row[3:] for row in text.splitlines() if row.startswith("0::"))
        if not name.endswith(".scope") or "/run-" not in name:
            raise RuntimeError("expected a dedicated systemd scope")
        self.dir = Path("/sys/fs/cgroup") / name.lstrip("/")
        self.usage()

    def usage(self):
        cpu = dict(row.split() for row in (self.dir / "cpu.stat").read_text().splitlines())
        return int(cpu["usage_usec"]) / 1e6, int((self.dir / "memory.peak").read_text())

    def pids(self):
        return {int(pid) for pid in (self.dir / "cgroup.procs").read_text().split()}

    def close(self):
        pass


class Limits(ct.Structure):
    _fields_ = [
        ("process_time", ct.c_int64), ("job_time", ct.c_int64),
        ("flags", ct.c_uint32), ("min_working_set", ct.c_size_t),
        ("max_working_set", ct.c_size_t), ("active", ct.c_uint32),
        ("affinity", ct.c_size_t), ("priority", ct.c_uint32), ("schedule", ct.c_uint32),
        ("io", ct.c_uint64 * 6), ("process_limit", ct.c_size_t),
        ("job_limit", ct.c_size_t), ("process_peak", ct.c_size_t), ("job_peak", ct.c_size_t),
    ]


class Times(ct.Structure):
    _fields_ = [
        ("user", ct.c_int64), ("kernel", ct.c_int64),
        ("period_user", ct.c_int64), ("period_kernel", ct.c_int64),
        ("faults", ct.c_uint32), ("total", ct.c_uint32), ("active", ct.c_uint32),
        ("terminated", ct.c_uint32),
    ]


class Job:
    """A Windows job assigned before browser launch, with cumulative CPU time."""

    def __init__(self, pid):
        kernel = ct.WinDLL("kernel32", use_last_error=True)
        handle, integer, pointer = ct.c_void_p, ct.c_uint32, ct.c_void_p

        def function(name, returns, *args):
            fn = getattr(kernel, name)
            fn.argtypes, fn.restype = args, returns
            return fn

        self.release = function("CloseHandle", integer, handle)
        create = function("CreateJobObjectW", handle, pointer, pointer)
        assign = function("AssignProcessToJobObject", integer, handle, handle)
        process = function("OpenProcess", handle, integer, integer, integer)
        self.query = function("QueryInformationJobObject", integer, handle, integer, pointer, integer, pointer)
        self.handle = create(None, None)
        if not self.handle:
            raise ct.WinError(ct.get_last_error())
        child = process(0x101, False, pid)  # SET_QUOTA | TERMINATE
        try:
            if not child or not assign(self.handle, child):
                raise ct.WinError(ct.get_last_error())
        except Exception:
            self.close()
            raise
        finally:
            if child:
                self.release(child)

    def get(self, code, record):
        if not self.query(self.handle, code, ct.byref(record), ct.sizeof(record), None):
            raise ct.WinError(ct.get_last_error())
        return record

    def usage(self):
        times = self.get(1, Times())
        return (times.user + times.kernel) / 1e7, self.get(9, Limits()).job_peak

    def pids(self):
        # JOBOBJECT_BASIC_PROCESS_ID_LIST contains two DWORDs and an ULONG_PTR array.
        size = 32
        while size <= 4096:
            buf = ct.create_string_buffer(8 + size * ct.sizeof(ct.c_size_t))
            if self.query(self.handle, 3, buf, ct.sizeof(buf), None):
                n = ct.c_uint32.from_buffer(buf, 4).value
                return set((ct.c_size_t * n).from_buffer(buf, 8))
            if ct.get_last_error() != 234:
                raise ct.WinError(ct.get_last_error())
            size *= 2
        raise RuntimeError("too many processes for accounting")

    def close(self):
        self.release(self.handle)


Group = Job if sys.platform == "win32" else Scope


class Cycles:
    """QueryProcessCycleTime deltas. Do not convert cycles to elapsed seconds."""

    def __init__(self, controller, fixture):
        self.controller, self.fixture = controller, fixture
        self.handles = {}
        self.missed = 0
        kernel = ct.WinDLL("kernel32", use_last_error=True)
        self.open = kernel.OpenProcess
        self.open.argtypes = ct.c_uint32, ct.c_uint32, ct.c_uint32
        self.open.restype = ct.c_void_p
        self.query = kernel.QueryProcessCycleTime
        self.query.argtypes = ct.c_void_p, ct.POINTER(ct.c_uint64)
        self.query.restype = ct.c_int
        self.release = kernel.CloseHandle
        self.release.argtypes = (ct.c_void_p,)
        self.release.restype = ct.c_int

    def value(self, handle):
        cycles = ct.c_uint64()
        if not self.query(handle, ct.byref(cycles)):
            raise ct.WinError(ct.get_last_error())
        return cycles.value

    def observe(self, pids, initial=False):
        # Keep a query handle so we can count work after the last sample of an
        # exited worker. Processes born and gone between samples can be missed.
        for pid in pids - self.handles.keys():
            handle = self.open(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
            if not handle:
                self.missed += 1
                continue
            self.handles[pid] = handle, 0
            if initial:
                self.handles[pid] = handle, self.value(handle)

    def row(self):
        counts = {pid: self.value(h) - base for pid, (h, base) in self.handles.items()}
        return {
            "controller_cycles": counts.pop(self.controller),
            "fixture_cycles": counts.pop(self.fixture),
            "observed_browser_cycles": sum(counts.values()),
            "cycle_access_failures": self.missed,
        }

    def close(self):
        for handle, _ in self.handles.values():
            self.release(handle)
        self.handles.clear()


def footprint(pid):
    p = psutil.Process(pid)
    with p.oneshot():
        rss = p.memory_info().rss
        count = p.num_handles() if sys.platform == "win32" else p.num_fds()
    return rss, count


def high_water(p):
    if sys.platform == "win32":
        return p.memory_info().peak_wset
    fields = Path(f"/proc/{p.pid}/status").read_text().splitlines()
    return next(int(line.split()[1]) * 1024 for line in fields if line.startswith("VmHWM:"))


def pss(pid):
    for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
        if line.startswith("Pss:"):
            return int(line.split()[1]) * 1024
    raise ValueError("PSS field unavailable")


class Samples:
    """Measure the whole membership of the group, including reparented workers."""

    def __init__(self, root, group):
        self.root = root
        self.group = group
        self.count = self.procs = self.rss = self.handles = 0
        self.pss = self.pss_samples = self.denied = self.races = 0
        self.controller_handles = 0
        self.tree_rss = 0
        self.cycles = None

    def sample(self):
        children = self.group.pids() - {self.root}
        if self.cycles:
            self.cycles.observe(children)
        self.procs = max(self.procs, len(children))
        rss = handles = shared = 0
        own_rss, own_handles = footprint(self.root)
        self.controller_handles = max(own_handles, self.controller_handles)
        proportional = sys.platform == "linux"
        for pid in children:
            try:
                child_rss, child_handles = footprint(pid)
                rss += child_rss
                handles += child_handles
                if proportional:
                    shared += pss(pid)
            except (PermissionError, psutil.AccessDenied):
                self.denied += 1
                proportional = False
            except (FileNotFoundError, ProcessLookupError, psutil.NoSuchProcess, ValueError):
                self.races += 1
                proportional = False
        self.rss = max(self.rss, rss)
        self.tree_rss = max(self.tree_rss, rss + own_rss)
        self.handles = max(self.handles, handles)
        if proportional and children:
            self.pss_samples += 1
            self.pss = max(self.pss, shared)
        self.count += 1

    def row(self):
        return {
            "samples": self.count, "browser_processes_peak": self.procs,
            "browser_rss_peak": self.rss, "browser_pss_peak": self.pss if self.pss_samples else "",
            "pss_samples": self.pss_samples, "tree_rss_peak": self.tree_rss,
            "controller_handles_peak": self.controller_handles, "browser_handles_peak": self.handles,
            "access_denials": self.denied, "sampling_races": self.races,
        }
