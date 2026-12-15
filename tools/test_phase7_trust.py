"""Offline controls for the trust receipt verifier and fixture, using only synthetic inputs."""

import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("trust", Path(__file__).with_name("check-phase7-trust.py"))
trust = importlib.util.module_from_spec(spec)
spec.loader.exec_module(trust)


def receipt(*, context="secure", bridge="absent", before=None, media=None, after=None,
            visibility=("visible", "visible")):
    states = ["denied", "prompt", "unsupported", "unsupported", "prompt", "denied"]
    return [",".join([context, bridge, *(before or states), *(media or ["denied", "no-match"]),
                      *(after or states), *visibility])]


class ReceiptTests(unittest.TestCase):
    def test_denial_and_inapplicable_requests_are_distinct(self):
        before, media, after = trust.parse_receipt(receipt())
        self.assertEqual(before, after)
        self.assertEqual(media, ["denied", "no-match"])
        self.assertEqual(trust.parse_receipt(receipt(media=["unsupported", "denied"]))[1][0],
                         "unsupported")

    def test_rejects_bridge_and_insecure_document(self):
        for headers in (receipt(bridge="present"), receipt(context="insecure")):
            with self.subTest(headers=headers), self.assertRaises(trust.isolation.IsolationError):
                trust.parse_receipt(headers)

    def test_rejects_grant_before_or_after_and_unexpected_request_outcomes(self):
        for headers in (receipt(before=["granted"] * 6), receipt(after=["granted"] * 6),
                        receipt(media=["stream", "denied"]), receipt(media=["denied", "error"]),
                        receipt(media=["timeout", "no-match"])):
            with self.subTest(headers=headers), self.assertRaises(trust.isolation.IsolationError):
                trust.parse_receipt(headers)

    def test_permission_timeout_cannot_count_as_an_unsupported_query(self):
        states = ["prompt"] * len(trust.PERMISSIONS)
        states[0] = "timeout"
        with self.assertRaisesRegex(trust.isolation.IsolationError, "Permission query timed out"):
            trust.parse_receipt(receipt(before=states))

    def test_native_gate_requires_visibility_at_both_ends(self):
        for system in ("darwin", "win32"):
            with self.subTest(system=system), patch.object(trust.sys, "platform", system):
                trust.parse_receipt(receipt())
                for states in (("visible", "hidden"), ("hidden", "visible")):
                    with self.assertRaisesRegex(trust.isolation.IsolationError, "visibility state"):
                        trust.parse_receipt(receipt(visibility=states))

    def test_failed_media_receipt_identifies_case_and_uses_fixed_outcomes(self):
        for failure in ("timeout", "stream", "not-readable", "aborted", "inactive", "error"):
            with self.subTest(failure=failure):
                records = trust.Receipts(trust.REGULAR_CASES)
                records.observe("/favorite-1", receipt(media=[failure, "content from untrusted header"]))
                with self.assertRaisesRegex(trust.isolation.IsolationError,
                                            f"^regular-desktop: Missing-device request failed:"
                                            f" video={failure} audio=invalid$"):
                    records.verify()

    def test_rejects_missing_duplicate_and_nonconforming_headers(self):
        for headers in ([], receipt() * 2, ["secure,absent"], receipt(media=["arbitrary", "denied"])):
            with self.subTest(headers=headers), self.assertRaises(trust.isolation.IsolationError):
                trust.parse_receipt(headers)

    def test_rejects_missing_duplicate_and_misplaced_document_receipts(self):
        cases = {"/one": "one", "/two": "two"}
        for second in (None, "/one", "/incorrect"):
            receipts = trust.Receipts(cases)
            receipts.observe("/one", receipt())
            if second:
                receipts.observe(second, receipt())
            with self.subTest(second=second), self.assertRaises(trust.isolation.IsolationError):
                receipts.verify()


class FixtureTests(unittest.TestCase):
    def test_native_stage_error_accepts_only_fixed_fields(self):
        classify = trust.desktop["fixture_stage_error"]
        self.assertEqual(
            classify(b"Raw stack omitted\nRustriva: Desktop toolbar check failed. stage=settings assertion=44\n"),
            "Desktop toolbar check failed. stage=settings assertion=44",
        )
        self.assertEqual(
            classify(b"Rustriva: Desktop verification timed out. stage=restore\r\n"),
            "Desktop verification timed out. stage=restore",
        )
        for line in (
            b"Desktop toolbar check failed. stage=custom assertion=1",
            b"Desktop toolbar check failed. stage=settings assertion=47",
            b"Desktop toolbar check failed. stage=settings assertion=44 extra",
            b"Desktop verification timed out. stage=custom",
        ):
            with self.subTest(line=line):
                self.assertIsNone(classify(line))

    def test_audited_page_requires_an_exact_synthetic_device(self):
        sequence = trust.Sequence(trust.DESKTOP_CASES, "profiles")
        page = sequence.observe("/seed-1", []).decode()
        self.assertIn("{deviceId: {exact: 'rustriva-no-device-", page)
        self.assertIn("headers: await trustHeaders()", page)
        self.assertNotIn("MISSING_DEVICE", page)
        self.assertNotIn("enumerateDevices", page)
        self.assertNotIn("requestDevice", page)
        self.assertNotIn("ipc.postMessage(", page)

    def test_audit_leaves_unaudited_profile_route_unchanged(self):
        sequence = trust.Sequence(trust.DESKTOP_CASES, "profiles")
        sequence.observe("/seed-1", [])
        sequence.observe("/verified/seed-1", [f"{trust.profiles.KEY}={sequence.markers[0]}"])
        page = sequence.observe("/seed-2", []).decode()
        self.assertNotIn("trustHeaders", page)

    def test_regular_visits_use_independent_receipts_at_the_same_url(self):
        sequence = trust.Sequence(trust.REGULAR_CASES, "regular")
        for index in (1, 2):
            self.assertEqual(sequence.receipt_path("/favorite"), f"/favorite-{index}")
            page = sequence.observe("/favorite", []).decode()
            self.assertIn("'Synthetic favorite'", page)
            self.assertIn("headers: await trustHeaders()", page)
            self.assertEqual(sequence.observe("/verified/favorite", []), b"")


if __name__ == "__main__":
    unittest.main()
