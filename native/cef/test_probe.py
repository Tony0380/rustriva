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
    def test_completion_requires_all_evidence(self):
        helpers = Counter(["gpu-process", "utility", "renderer"])
        receipt = probe.VERSION.encode("ascii")
        probe.check_run(0, receipt, helpers)
        for status, value in ((0, None), (0, b"wrong"), (21, receipt)):
            with self.assertRaises(ValueError):
                probe.check_run(status, value, helpers)
        for role in helpers:
            with self.subTest(role=role), self.assertRaises(ValueError):
                probe.check_run(0, receipt, helpers - Counter([role]))


if __name__ == "__main__":
    unittest.main()
