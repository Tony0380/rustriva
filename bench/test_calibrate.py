"""Exercise the synthetic calibration, including its negative controls."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
import subprocess
import sys
import unittest
from unittest.mock import patch

import calibrate


class CalibrationTests(unittest.TestCase):
    def test_identical_controls_and_separate_markers(self):
        run = subprocess.run(
            [sys.executable, "-I", "-B", "-S", calibrate.__file__],
            capture_output=True, timeout=35,
        )
        self.assertEqual(run.stderr, b"")
        report = json.loads(run.stdout)
        self.assertEqual(run.returncode, 0, report)
        self.assertTrue(report["calibration_passed"])
        self.assertEqual(report["browser_comparison"], "blocked")
        self.assertEqual(report["os_trace"], "not_collected")
        self.assertEqual(report["helpers"], {
            "expected": 8, "launched": 8, "exited": 8, "captured": 8, "missed": 0,
        })
        order = [(1, "A"), (1, "B"), (2, "B"), (2, "A")]
        self.assertEqual(
            [(s["block"], s["control"], s["replay"]) for s in report["samples"]],
            [
                (block, arm, endpoint)
                for block, arm in order
                for endpoint in ("input_echo", "page_ready")
            ],
        )
        for sample in report["samples"]:
            self.assertEqual(sample["errors"], [])
            markers = sample["markers_ns"]
            self.assertEqual(set(markers), {
                "launch_request", "launched", "probe_request",
                "first_live_sample", sample["replay"], "exited",
            })
            self.assertEqual(markers["launch_request"], 0)
            self.assertLessEqual(markers["launched"], markers["probe_request"])
            self.assertGreaterEqual(markers["first_live_sample"], 10_000_000)
            for name in ("first_live_sample", sample["replay"]):
                self.assertLessEqual(markers["probe_request"], markers[name])
                self.assertLessEqual(markers[name], markers["exited"])

    def test_missed_samples_are_independent_of_replies_and_exits(self):
        # A first tick beyond the deadline forces a miss even on slow CI hosts.
        report = calibrate.calibrate(period_ms=4000)
        self.assertFalse(report["calibration_passed"])
        self.assertEqual(report["helpers"], {
            "expected": 8, "launched": 8, "exited": 8, "captured": 0, "missed": 8,
        })
        for sample in report["samples"]:
            self.assertEqual(sample["errors"], ["missed_helper"])
            self.assertIn(sample["replay"], sample["markers_ns"])

    def test_launch_failure_is_not_a_sampling_miss(self):
        out, err = StringIO(), StringIO()
        with patch.object(subprocess, "Popen", side_effect=OSError("private-canary")):
            with redirect_stdout(out), redirect_stderr(err):
                self.assertEqual(calibrate.main([]), 1)
        self.assertNotIn("private-canary", out.getvalue() + err.getvalue())
        report = json.loads(out.getvalue())
        self.assertEqual(report["helpers"], {
            "expected": 8, "launched": 0, "exited": 0, "captured": 0, "missed": 0,
        })
        for sample in report["samples"]:
            self.assertEqual(sample["errors"], ["launch_failed"])

    def test_timeout_still_reaps_the_child(self):
        with patch.object(calibrate, "TIMEOUT_NS", 0), ThreadPoolExecutor(1) as reader:
            row = calibrate.replay("input_echo", 10_000_000, reader)
        self.assertIn("timeout", row["errors"])
        self.assertIn("exited", row["markers_ns"])

    def test_wrong_response_does_not_count_as_readiness(self):
        swapped = {"input_echo": (b"activate 42\n", b"R42\n")}
        with patch.dict(calibrate.REPLAYS, swapped), ThreadPoolExecutor(1) as reader:
            row = calibrate.replay("input_echo", 10_000_000, reader)
        self.assertIn("missing_or_invalid_reply", row["errors"])
        self.assertNotIn("input_echo", row["markers_ns"])

    def test_failed_helper_does_not_count_as_ready(self):
        invalid = {"page_ready": (b"private-canary\n", b"fixture ready\n")}
        with patch.dict(calibrate.REPLAYS, invalid), ThreadPoolExecutor(1) as reader:
            row = calibrate.replay("page_ready", 10_000_000, reader)
        self.assertIn("nonzero_exit", row["errors"])
        self.assertNotIn("page_ready", row["markers_ns"])
        self.assertNotIn("private-canary", json.dumps(row))

    def test_unknown_arguments_are_rejected_without_echo(self):
        out, err = StringIO(), StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            self.assertEqual(calibrate.main(["private-canary"]), 2)
        self.assertEqual(out.getvalue(), "")
        self.assertNotIn("private-canary", err.getvalue())
