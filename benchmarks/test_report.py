"""Check the shipped results and their validators with only the standard library."""

import csv
import io
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory

import summarize


DOCS = Path(__file__).resolve().parents[1] / "docs"
DATASETS = {
    "performance": (summarize.groups, summarize.report),
    "soak": (summarize.checkpoints, summarize.checkpoint_report),
    "observer": (summarize.pairs, summarize.pair_report),
}


class MeasurementReport(unittest.TestCase):
    def test_published_tables_equal_the_validated_results(self):
        document = (DOCS / "PERFORMANCE.md").read_text(encoding="utf-8")
        for name, (validate, display) in DATASETS.items():
            with self.subTest(dataset=name):
                batch, _ = validate([DOCS / (name + ".csv")])
                text = io.StringIO()
                with redirect_stdout(text):
                    display(batch)
                self.assertEqual(document.count(text.getvalue().strip()), 1)

    def test_equal_work_and_rotating_order(self):
        _, rows = summarize.groups([DOCS / "performance.csv"])
        for system, names in [("win32", ["obscura", "chrome"]),
                              ("linux", ["obscura", "chrome", "patched"])]:
            expected = []
            for replicate in range(1, 6):
                offset = (replicate - 1) % len(names)
                order = names[offset:] + names[:offset]
                for mode, level in [("http", 1), ("http", 2), ("browser", 2),
                                    ("hybrid", 1), ("hybrid", 2), ("pressure", 2)]:
                    for engine in (["none"] if mode == "http" else order):
                        expected.append((replicate, mode, level, engine, 4096 if mode == "http" else 64))
            observed = [(int(r["replicate"]), r["mode"], int(r["concurrency"]), r["engine"],
                         int(r["results"])) for r in rows if r["platform"] == system]
            self.assertEqual(observed, expected)

    def test_all_repeated_use_profiles_finish(self):
        data, _ = summarize.checkpoints([DOCS / "soak.csv"])
        observers, _ = summarize.pairs([DOCS / "observer.csv"])
        browsers = {(s, e) for s in ("win32", "linux") for e in ("obscura", "chrome")}
        browsers.add(("linux", "patched"))
        self.assertEqual(set(observers), browsers)
        self.assertEqual(set(data), browsers | {("win32", "none"), ("linux", "none")})
        for profile, series in data.items():
            with self.subTest(profile=profile):
                self.assertEqual(series[-1]["block"], 16)
                self.assertEqual(series[-1]["browser_processes"], 0)
                peaks = [row["group_peak_to_date"] for row in series]
                self.assertEqual(peaks, sorted(peaks))

    def check_rejections(self, name, changes):
        validate, _ = DATASETS[name]
        with (DOCS / (name + ".csv")).open(encoding="utf-8", newline="") as src:
            rows = list(csv.reader(src))
        with TemporaryDirectory() as temp:
            path = Path(temp) / "edited.csv"

            def reject(case, data):
                with self.subTest(dataset=name, corruption=case):
                    with path.open("w", encoding="utf-8", newline="") as out:
                        csv.writer(out).writerows(data)
                    with self.assertRaises(ValueError):
                        validate([path])

            reject("missing final record", rows[:-1])
            reject("duplicate record", rows + [rows[1]])
            reject("truncated record", rows[:-1] + [rows[-1][:-1]])
            reject("unknown field", [rows[0] + ["other"], *(row + ["1"] for row in rows[1:])])
            reject("duplicate field", [row + [row[0]] for row in rows])
            reject("missing field", [row[:-1] for row in rows])
            edited = rows[1].copy()
            edited[rows[0].index(next(iter(changes)))] = ""
            reject("empty required value", [rows[0], edited, *rows[2:]])
            for column, value in changes.items():
                edited = rows[1].copy()
                edited[rows[0].index(column)] = value
                reject(column, [rows[0], edited, *rows[2:]])

    def test_reject_inconsistent_benchmarks(self):
        self.check_rejections("performance", {
            "errors": "1", "checked_bytes": "0", "verified_exchanges": "0",
            "children_after_close": "1", "reported_drops": "1", "rate": "12.75",
            "controller_rss_peak": "0", "max_us": "0", "replicate": "91",
            "elapsed_ns": "nan", "open_mean_us": "60000000", "external_s": "0.01",
        })

    def test_reject_inconsistent_checkpoints(self):
        self.check_rejections("soak", {
            "verified_exchanges": "3", "checked_bytes": "1", "browser_processes": "3",
            "reported_drops": "2", "state": "stopped", "block": "7", "controller_rss": "0",
            "group_peak_to_date": "999999999999",
        })

    def test_reject_inconsistent_pairs(self):
        self.check_rejections("observer", {
            "sampled_results": "63", "control_verified_exchanges": "255",
            "sampled_children_after_close": "2", "control_errors": "1", "first": "control",
            "sampled_rate": "-1", "control_elapsed_ns": "nan", "rate_change_pct": "nan",
            "sampled_p95_us": "0", "control_checked_bytes": "4194305", "replicate": "2",
        })


if __name__ == "__main__":
    unittest.main()
