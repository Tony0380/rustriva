"""Offline tests. No SDK, browser, profile or shell invocation required."""

from collections import Counter
from dataclasses import replace
import hashlib
import io
from pathlib import Path
import tempfile
import unittest

import probe


class PackageTests(unittest.TestCase):
    def setUp(self):
        self.sdk = probe.MAC
        self.entry = dict(name=self.sdk.name, size=self.sdk.size,
                          sha1=self.sdk.sha1, type="standard")
        self.row = dict(channel="stable", cef_version=probe.VERSION,
                        chromium_version=probe.CHROMIUM,
                        sandbox_compat=probe.SANDBOX_ABI, files=[self.entry])

    def check(self, *rows):
        probe.check_index({"macosarm64": {"versions": rows}}, self.sdk)

    def test_exact_package_only(self):
        self.check(self.row)
        for field in ("channel", "cef_version", "chromium_version", "sandbox_compat"):
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.check({**self.row, field: "changed"})
        for field in self.entry:
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.check(dict(self.row, files=[{**self.entry, field: "changed"}]))

    def test_reject_ambiguous_metadata(self):
        with self.assertRaises(ValueError):
            self.check(self.row, self.row)
        with self.assertRaises(ValueError):
            self.check(dict(self.row, files=[self.entry, self.entry]))

    def test_archive_integrity(self):
        data = b"fixture"
        pin = replace(self.sdk, size=len(data),
                      sha1=hashlib.sha1(data, usedforsecurity=False).hexdigest(),
                      sha256=hashlib.sha256(data).hexdigest())
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            probe.stage(io.BytesIO(data), root / "ok", pin)
            for n, body in enumerate((b"fixtur", b"fixture!", b"fixturE")):
                with self.subTest(n=n), self.assertRaises(ValueError):
                    probe.stage(io.BytesIO(body), root / str(n), pin)
            with self.assertRaises(ValueError):
                probe.stage(io.BytesIO(data), root / "index", replace(pin, sha1="bad"))


class ObservationTests(unittest.TestCase):
    def setUp(self):
        self.helpers = Counter(["gpu-process", "utility", "renderer"])
        self.receipt = (
            probe.VERSION.encode("ascii") + b"\ncreated A\nready A\ncreated B\ndistinct roots"
            b"\nready B\nveto A\nretained A\naccept A\nclosed A\nretired A\nretained B\nclosed B"
        )

    def test_completion_requires_all_evidence(self):
        for status, value in ((0, None), (0, b"wrong"), (21, self.receipt),
                              (0, probe.VERSION.encode("ascii"))):
            with self.assertRaises(ValueError):
                probe.check_run(status, value, self.helpers)
        for role in self.helpers:
            with self.subTest(role=role), self.assertRaises(ValueError):
                probe.check_run(0, self.receipt, self.helpers - Counter([role]))

    def test_strict_window_gate(self):
        self.assertEqual(probe.check_run(0, self.receipt, self.helpers), "distinct roots")
        with self.assertRaisesRegex(ValueError, "distinct top-level"):
            probe.check_run(0, self.receipt, self.helpers, require_same_window=True)
        same = self.receipt.replace(b"distinct roots", b"same root")
        self.assertEqual(probe.check_run(0, same, self.helpers, require_same_window=True),
                         "same root")

    def test_reject_event_gaps_reordering_and_cross_target_callbacks(self):
        events = self.receipt.split(b"\n")
        for i in range(len(events)):
            with self.subTest(missing=i), self.assertRaises(ValueError):
                probe.check_run(0, b"\n".join(events[:i] + events[i+1:]), self.helpers)
        for invalid in (
            self.receipt.replace(b"veto A\nretained A", b"retained A\nveto A"),
            self.receipt.replace(b"closed A", b"closed B"),
            self.receipt.replace(b"distinct roots", b"unknown"),
            self.receipt.replace(b"created B", b"created A"),
            self.receipt + b"\nclosed B",
            b"changed" + self.receipt,
        ):
            with self.subTest(receipt=invalid), self.assertRaises(ValueError):
                probe.check_run(0, invalid, self.helpers)


if __name__ == "__main__":
    unittest.main()
