"""Test the repeated-use CLI and its shutdown checks without starting a browser."""

import csv
import io
import json
import sys
import unittest
from contextlib import nullcontext, redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import Mock, patch

import soak


class IdleChecks(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.out = Path(scratch.name) / "checkpoints.csv"
        self.events = []

    def invoke(self, *args):
        argv = ["soak.py", sys.executable, str(self.out), *args]
        with patch.object(sys, "argv", argv), redirect_stdout(io.StringIO()) as log:
            soak.main()
        with self.out.open(encoding="utf8", newline="") as file:
            rows = list(csv.DictReader(file))
        return rows, [json.loads(line) for line in log.getvalue().splitlines()
                      if line.startswith("{")]

    def chrome(self, *args, extra=0, lost=False):
        server, worker, group = Mock(), Mock(), Mock()
        server.receive.side_effect = [{"origin": "http://127.0.0.1"}] + [
            {"tickets": n, "accepted": [n] * 4, "rejected": 0}
            for n in (5, 37, 37 + extra)
        ]
        worker.receive.side_effect = [
            {"pid": 7}, {"count": 5, "browser_pid": 12},
            {"results": 32, "errors": 0, "checked_bytes": 32 * 65536, "reported_drops": 32},
            {},
        ]
        worker.send.side_effect = self.events.append
        group.usage.return_value = (1, 256)
        group.close.side_effect = lambda: self.events.append("close")

        def members():
            if "stop" in self.events or (lost and 30 in self.events):
                return {7}
            return {7, 12}

        def sample(pid, owner):
            self.assertIs(owner, group)
            procs = len(members() - {pid})
            return SimpleNamespace(sample=lambda: None, procs=procs, handles=procs,
                                   rss=procs, pss_samples=0, races=0, denied=0)

        group.pids.side_effect = members
        endpoints = [nullcontext(server), nullcontext(worker)]
        with patch.object(soak, "Endpoint", side_effect=endpoints), \
                patch.object(soak, "Group", return_value=group), \
                patch.object(soak, "Samples", side_effect=sample), \
                patch.object(soak, "footprint", return_value=(3, 4)), \
                patch.object(soak.time, "sleep", side_effect=self.events.append):
            return self.invoke("--engines", "chrome", "--blocks", "1", *args)

    def test_settle_samples_live_browser_and_keeps_csv_unchanged(self):
        rows, log = self.chrome("--settle", "30")
        self.assertEqual(self.events, ["start", 0.25, "run", 0.25, 30, "stop", "close"])
        self.assertEqual([r["state"] for r in log], ["warm", "idle", "settled", "stopped"])
        self.assertEqual([r["browser_processes"] for r in log], [1, 1, 1, 0])
        self.assertEqual([r["flows"] for r in log], [0, 32, 32, 32])
        self.assertEqual([r["state"] for r in rows], ["warm", "idle", "stopped"])

    def test_normal_run_has_no_diagnostic_delay(self):
        rows, log = self.chrome()
        self.assertEqual(self.events, ["start", 0.25, "run", 0.25, "stop", "close"])
        self.assertEqual(log, [])
        self.assertEqual([r["state"] for r in rows], ["warm", "idle", "stopped"])

    def test_late_request_invalidates_the_run(self):
        with self.assertRaisesRegex(ValueError, "server"):
            self.chrome("--settle", "30", extra=1)
        self.assertEqual(self.events[-1], "close")
        self.assertEqual(self.out.read_bytes(), b"")

    def test_lost_browser_invalidates_the_run(self):
        with self.assertRaisesRegex(RuntimeError, "original browser"):
            self.chrome("--settle", "30", lost=True)
        self.assertEqual(self.events[-1], "close")
        self.assertEqual(self.out.read_bytes(), b"")

    def test_http_defaults_and_exclusive_output(self):
        with patch.object(soak, "series", return_value=[{"state": "stopped"}]) as run:
            self.invoke("--engines", "none")
            contents = self.out.read_bytes()
            with self.assertRaises(FileExistsError):
                self.invoke("--engines", "none")
            self.assertEqual(self.out.read_bytes(), contents)
            run.assert_called_once_with(str(Path(sys.executable).resolve()), "none", 16, 2048,
                                        settle=0)


if __name__ == "__main__":
    unittest.main()
