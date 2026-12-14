"""Offline ENG-03 contract checks. No SDK, browser or network required."""

from collections import Counter
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import probe


RECEIPT = b"\n".join([
    probe.VERSION.encode(), b"created", b"entry", b"restricted", b"created", b"entry",
    b"positioned", b"restricted", b"closed", b"page", b"installed", b"armed", b"veto A",
    b"retained A", b"created", b"page", b"same root", b"restricted", b"created",
    b"page", b"distinct roots", b"restricted", b"closed", b"closed", b"closed",
])
HELPERS = Counter(["gpu-process", "utility", "renderer"])


def observation(rows):
    return {"phase": "duplicate", "status": "inventory", "proof": {"rows": rows}}


class CombinedTests(unittest.TestCase):
    def test_native_trace_and_window_topology(self):
        probe.check_combined(0, RECEIPT, HELPERS)
        fields = RECEIPT.split(b"\n")
        for i in range(len(fields)):
            with self.subTest(i=i), self.assertRaises(ValueError):
                probe.check_combined(0, b"\n".join(fields[:i] + fields[i + 1:]), HELPERS)
        for receipt in [RECEIPT.replace(b"same root", b"distinct roots"),
                        RECEIPT.replace(b"distinct roots", b"same root"), RECEIPT + b"\nextra"]:
            with self.assertRaises(ValueError):
                probe.check_combined(0, receipt, HELPERS)
        with self.assertRaises(ValueError):
            probe.check_combined(1, RECEIPT, HELPERS)
        with self.assertRaises(ValueError):
            probe.check_combined(0, RECEIPT, Counter(["renderer"]))

    def test_no_untyped_messages_or_partial_proofs(self):
        bridge = probe.Bridge(None)
        with patch("probe.subprocess.run") as invocation:
            for bad in [None, [], {}, observation([]), observation([[False, 1, 1, 0, -1]]),
                        observation([[10, 4, 1, 0, 2**31]]), observation([["secret"] * 5]),
                        observation([[1] * 5] * 4), dict(observation([[1] * 5]), phase="restart"),
                        dict(observation([[1] * 5]), url="secret"),
                        dict(observation([]), status="pass"), dict(observation([]), status="waiting")]:
                with self.assertRaises(ValueError):
                    bridge.observe(bad)
            invocation.assert_not_called()
        self.assertEqual((bridge.count, bridge.history), (0, b""))

    def test_rejection_does_not_advance_the_binding(self):
        bridge = probe.Bridge(None)
        with patch("probe.subprocess.run") as invocation:
            invocation.return_value = subprocess.CompletedProcess([], 0, stdout=b"1\n")
            self.assertTrue(bridge.observe(observation([[3, 10, 1, 0, -1]])))
            with self.assertRaises(ValueError):
                bridge.observe(observation([[3, 10, 1, 0, -1], [3, 11, 0, 0, -1]]))
        self.assertEqual((bridge.count, bridge.history), (1, b"3 10 1 0 -1\n"))

    def test_rust_verifier(self):
        source = Path(__file__).with_name("bridge.rs")
        with tempfile.TemporaryDirectory(prefix="rustriva-bridge-test-") as work:
            exe = Path(work) / ("check.exe" if sys.platform == "win32" else "check")
            subprocess.run(["rustc", "--edition=2021", "-Dwarnings", "--test", source,
                            "-o", exe], check=True, timeout=90)
            subprocess.run([exe], check=True, timeout=15, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    unittest.main()
