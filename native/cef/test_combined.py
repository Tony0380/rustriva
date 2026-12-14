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
    probe.VERSION.encode(), b"created 4", b"entry", b"restricted", b"created 7", b"entry",
    b"positioned", b"restricted", b"closed 4", b"page", b"installed", b"armed", b"veto A",
    b"retained A", b"created 12", b"page", b"same root", b"restricted", b"created 5",
    b"page", b"distinct roots", b"restricted", b"transfer 12", b"restart 12", b"closed 12",
    b"closed 5", b"closed 7",
])
TABS = [7, 12, 5]
HELPERS = Counter(["gpu-process", "utility", "renderer"])


def observation(rows):
    return {"phase": "duplicate", "status": "inventory", "proof": {"rows": rows}}


class CombinedTests(unittest.TestCase):
    def test_native_trace_and_window_topology(self):
        self.assertEqual(probe.check_combined(0, RECEIPT, HELPERS, TABS), 3)
        fields = RECEIPT.split(b"\n")
        for i in range(len(fields)):
            with self.subTest(i=i), self.assertRaises(ValueError):
                probe.check_combined(0, b"\n".join(fields[:i] + fields[i + 1:]), HELPERS, TABS)
        for receipt in [RECEIPT.replace(b"same root", b"distinct roots"),
                        RECEIPT.replace(b"distinct roots", b"same root"), RECEIPT + b"\nextra"]:
            with self.assertRaises(ValueError):
                probe.check_combined(0, receipt, HELPERS, TABS)
        with self.assertRaises(ValueError):
            probe.check_combined(1, RECEIPT, HELPERS, TABS)
        with self.assertRaises(ValueError):
            probe.check_combined(0, RECEIPT, Counter(["renderer"]), TABS)

    def test_compare_independent_bindings_and_reject_wrong_native_targets(self):
        for tabs, count in [([17, 18, 19], 0), ([7, 5, 12], 1), ([7, 12, 6], 2)]:
            self.assertEqual(probe.check_combined(0, RECEIPT, HELPERS, tabs), count)
        for bad in ([7, 7, 5], [7, 12], []):
            with self.assertRaises(ValueError):
                probe.check_combined(0, RECEIPT, HELPERS, bad)
        for label in (b"transfer 12", b"restart 12", b"created 12", b"closed 12"):
            with self.assertRaises(ValueError):
                probe.check_combined(0, RECEIPT.replace(label, label[:-2] + b"5"), HELPERS, TABS)

    def test_profile_uses_exactly_one_restricted_browser(self):
        receipt = probe.VERSION.encode() + b"\ncreated 42\nentry\nrestricted\nclosed 42"
        self.assertTrue(probe.check_profile(receipt, 42))
        self.assertFalse(probe.check_profile(receipt, 43))
        for bad in (b"0", b"042", b"-1", b"2147483648", b"text", b"42\nrestricted"):
            with self.assertRaises(ValueError):
                probe.check_profile(receipt.replace(b"42", bad), 42)
        with self.assertRaises(ValueError):
            probe.check_profile(receipt.replace(b"closed 42", b"closed 43"), 42)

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
        self.assertEqual(bridge.bindings, [10])

    def test_rust_verifier(self):
        source = Path(__file__).with_name("bridge.rs")
        with tempfile.TemporaryDirectory(prefix="rustriva-bridge-test-") as work:
            exe = Path(work) / ("check.exe" if sys.platform == "win32" else "check")
            subprocess.run(["rustc", "--edition=2021", "-Dwarnings", "--test", source,
                            "-o", exe], check=True, timeout=90)
            subprocess.run([exe], check=True, timeout=15, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    unittest.main()
