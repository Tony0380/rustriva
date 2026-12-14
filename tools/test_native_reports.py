"""Offline tests for the two native job reports. All reports are synthetic."""

from copy import deepcopy
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import unittest
from unittest.mock import call, patch


spec = importlib.util.spec_from_file_location(
    "native_reports", Path(__file__).with_name("verify-native-reports.py")
)
reports = importlib.util.module_from_spec(spec)
spec.loader.exec_module(reports)

HEAD = "a" * 40
LOCK = "b" * 64


def pair():
    return [
        {"head": HEAD, "target": target, "rustc": "1.100.1", "lock_sha256": LOCK,
         "browser_debug_sha256": browser * 64, "inspector_release_sha256": inspector * 64,
         "inspector": deepcopy(reports.CASES)}
        for target, browser, inspector in [
            ("x86_64-pc-windows-msvc", "1", "2"), ("aarch64-apple-darwin", "3", "4")
        ]
    ]


def encode(items):
    return b"".join(json.dumps(item).encode("ascii") + b"\r\n" for item in items)


class NativeReportsTest(unittest.TestCase):
    def reject(self, data):
        with self.assertRaises(reports.InvalidReport) as raised:
            reports.verify(data, HEAD, LOCK)
        self.assertNotIn("private-canary", str(raised.exception))

    def test_hashes_committed_lock_bytes_at_the_resolved_head(self):
        lockfile = b"synthetic lock\n"
        with patch.object(reports, "git", side_effect=[HEAD.encode() + b"\n", lockfile]) as git:
            self.assertEqual(reports.checkout(), (HEAD, hashlib.sha256(lockfile).hexdigest()))
        self.assertEqual(git.call_args_list, [
            call("rev-parse", "--verify", "HEAD^{commit}"), call("cat-file", "blob", HEAD + ":Cargo.lock")
        ])

    def test_accepts_matching_windows_and_mac_reports(self):
        reports.verify(encode(pair()), HEAD, LOCK)

    def test_requires_exactly_one_report_from_each_job_in_order(self):
        windows, mac = pair()
        for items in ([], [windows], [mac, windows], [windows, windows], [mac, mac],
                      [windows, mac, mac]):
            self.reject(encode(items))
        mac["target"] = "x86_64-apple-darwin"
        self.reject(encode([windows, mac]))

    def test_revision_lock_and_compiler_must_match_even_if_both_reports_agree(self):
        for key, wrong in (("head", "c" * 40), ("lock_sha256", "d" * 64), ("rustc", "1.96.1")):
            items = pair()
            for item in items:
                item[key] = wrong
                self.reject(encode(items))

    def test_requires_four_distinct_executable_digests(self):
        for value in (None, 42, "a" * 63, "g" * 64, "0" * 64, LOCK, "1" * 64, "3" * 64):
            items = pair()
            items[1]["inspector_release_sha256"] = value
            self.reject(encode(items))

    def test_all_counts_streams_and_integer_exit_codes_are_required(self):
        for name, field, wrong in (
            ("favorites", "stdout", "folders=3 favorites=3 skipped_links=1\n"),
            ("session", "stderr", "private-canary"),
            ("session", "exit", False),
            ("malformed", "exit", 0),
            ("malformed", "stdout", "private-canary"),
            ("missing", "stderr", ""),
            ("missing", "exit", 1.0),
        ):
            items = pair()
            for item in items:
                item["inspector"][name][field] = wrong
                self.reject(encode(items))

    def test_rejects_missing_cases_unstructured_results_and_extra_fields(self):
        items = pair()
        del items[0]["inspector"]["missing"]
        self.reject(encode(items))
        items[0]["inspector"] = "passed favorites, session, malformed and missing input"
        self.reject(encode(items))
        items = pair()
        items[0]["path"] = "private-canary"
        self.reject(encode(items))
        items = pair()
        del items[0]["head"]
        self.reject(encode(items))

    def test_rejects_malformed_oversized_and_duplicate_fields_at_any_depth(self):
        valid = encode(pair())
        for data in (b"private-canary\n{}\n", b"\xff\n{}\n", b" " * reports.MAX_BYTES + valid,
                     valid.replace(b'"head":', b'"head": "private-canary", "head":', 1),
                     valid.replace(b'"exit":', b'"exit": 1, "exit":', 1)):
            self.reject(data)

    def test_failed_cli_does_not_log_input(self):
        with (patch.object(reports, "checkout", return_value=(HEAD, LOCK)),
              patch.object(reports.sys, "argv", ["verify-native-reports.py"]),
              patch.object(reports.sys, "stdin", io.TextIOWrapper(io.BytesIO(b"private-canary\n{}\n"))),
              patch.object(reports.sys, "stdout", io.StringIO()) as out,
              patch.object(reports.sys, "stderr", io.StringIO()) as err,
              self.assertRaises(SystemExit) as raised):
            reports.main()
        self.assertEqual((out.getvalue(), err.getvalue()), ("", ""))
        self.assertEqual(str(raised.exception), "FAIL: Malformed native report")
