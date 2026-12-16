"""Offline controls for the trust receipt verifier and fixture, using only synthetic inputs."""

from contextlib import ExitStack, contextmanager, redirect_stderr, redirect_stdout
import errno
import importlib.util
import io
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("trust", Path(__file__).with_name("check-phase7-trust.py"))
trust = importlib.util.module_from_spec(spec)
spec.loader.exec_module(trust)


def receipt(*, context="secure", bridge="absent", before=None, media=None, after=None,
            visibility=("visible", "visible")):
    states = ["denied", "prompt", "unsupported", "unsupported", "prompt", "denied"]
    outcomes = media or ["denied", "no-match"]
    fields = [outcome if ":" in outcome else (
        "unsupported:not-run:not-run:none" if outcome == "unsupported"
        else f"{outcome}:visible:no-event:{'pending' if outcome == 'timeout' else 'in-time'}"
    ) for outcome in outcomes]
    return [",".join([context, bridge, *(before or states), *fields,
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
                                            f" video={failure} audio=invalid"
                                            r" video_visibility=visible video_lifecycle=no-event"
                                            r" video_completion=(pending|in-time) "
                                            r"audio_visibility=visible audio_lifecycle=no-event audio_completion=in-time$"):
                    records.verify()

    def test_intermediate_visibility_lifecycle_and_late_results_do_not_pass(self):
        for outcome, diagnostic in (
            ("no-match:hidden:no-event:in-time", "video_visibility=hidden"),
            ("no-match:unknown:no-event:in-time", "video_visibility=unknown"),
            ("denied:visible:freeze:in-time", "video_lifecycle=freeze"),
            ("denied:visible:pagehide:in-time", "video_lifecycle=pagehide"),
            ("timeout:visible:no-event:pending", "video_completion=pending"),
            ("timeout:visible:no-event:late-no-match", "video_completion=late-no-match"),
            ("timeout:visible:no-event:late-stream", "video_completion=late-stream"),
            ("no-match:visible:no-event:late-no-match", "video_completion=late-no-match"),
            ("unsupported:visible:no-event:in-time", "video=unsupported"),
            ("denied:custom:unknown:custom text", "video_visibility=invalid"),
        ):
            with self.subTest(outcome=outcome), self.assertRaisesRegex(trust.isolation.IsolationError, diagnostic):
                trust.parse_receipt(receipt(media=[outcome, "denied"]))

    def test_visibility_error_keeps_fixed_request_diagnostics(self):
        with self.assertRaisesRegex(trust.isolation.IsolationError,
                                    "visibility state: .*video_completion=late-no-match"):
            trust.parse_receipt(receipt(media=["timeout:hidden:freeze:late-no-match", "denied"],
                                        visibility=("visible", "private token")))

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
    def test_media_probe_observes_late_completion_and_transient_state_without_retry(self):
        script = Path(__file__).with_name("test_phase7_trust_media.cjs")
        result = subprocess.run(["node", str(script)], input=trust.AUDIT,
                                text=True, capture_output=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_native_stage_error_accepts_only_fixed_fields(self):
        classify = trust.desktop["fixture_stage_error"]
        self.assertEqual(
            classify(b"Raw stack omitted\nRustriva: Desktop toolbar check failed. stage=tabs assertion=91\n"),
            "Desktop toolbar check failed. stage=tabs assertion=91",
        )
        self.assertEqual(
            classify(b"Rustriva: Desktop verification timed out. stage=restore\r\n"),
            "Desktop verification timed out. stage=restore",
        )
        for line in (
            b"Desktop toolbar check failed. stage=custom assertion=1",
            b"Desktop toolbar check failed. stage=tabs assertion=92",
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


class StageDiagnosticsTests(unittest.TestCase):
    stages = (("cli", "verify_cli_modes"), ("desktop", "check_desktop"),
              ("agent", "verify_agent"), ("filter", "verify_filter"))

    @staticmethod
    def permission_error(windows):
        error = PermissionError(errno.EACCES, "private-message", "private-path")
        error.winerror = windows
        return error

    def invoke(self, *, failing_stage=None, primary=None, cleanup=None):
        called = []

        @contextmanager
        def directory(**_):
            try:
                yield "synthetic-root"
            finally:
                called.append("profile-cleanup")
                if cleanup is not None:
                    raise cleanup

        def perform(stage):
            called.append(stage)
            if stage == failing_stage:
                raise primary

        def sandbox(_):
            perform("profile-setup")

        stderr, stdout = io.StringIO(), io.StringIO()
        with ExitStack() as stack:
            stack.enter_context(patch.object(trust.tempfile, "TemporaryDirectory", directory))
            stack.enter_context(patch.object(trust.isolation, "Sandbox", sandbox))
            stack.enter_context(patch.object(trust.sys, "platform", "win32"))
            stack.enter_context(patch.object(trust.Path, "is_file", return_value=True))
            stack.enter_context(patch.object(trust, "binary_sha256", return_value="a" * 64))
            stack.enter_context(patch.object(sys, "argv", ["check-phase7-trust.py", "synthetic-browser"]))
            for stage, name in self.stages:
                stack.enter_context(patch.object(trust, name, side_effect=lambda *_, label=stage: perform(label)))
            stack.enter_context(redirect_stdout(stdout))
            stack.enter_context(redirect_stderr(stderr))
            status = trust.main()
        return status, called, stderr.getvalue().splitlines(), stdout.getvalue()

    def test_permission_error_identifies_each_stage_and_stops(self):
        ordered = ["profile-setup", *(stage for stage, _ in self.stages)]
        for index, stage in enumerate(ordered):
            with self.subTest(stage=stage):
                status, called, diagnostics, output = self.invoke(
                    failing_stage=stage, primary=self.permission_error(5))
                self.assertEqual(status, 1)
                self.assertEqual(called, ordered[:index + 1] + ["profile-cleanup"])
                self.assertEqual(diagnostics, [f"FAIL: phase seven trust check stage={stage} role=primary "
                                               f"outcome=error class=PermissionError errno={errno.EACCES} winerror=5"])
                self.assertNotIn("PASS:", output)

    def test_cleanup_error_cannot_hide_primary_timeout(self):
        status, _, diagnostics, output = self.invoke(
            failing_stage="agent", primary=subprocess.TimeoutExpired(["private-command"], 17),
            cleanup=self.permission_error(32))
        self.assertEqual(status, 1)
        self.assertEqual(diagnostics, [
            "FAIL: phase seven trust check stage=agent role=primary outcome=timeout "
            "class=TimeoutExpired errno=none winerror=none",
            "FAIL: phase seven trust check stage=profile-cleanup role=secondary outcome=error "
            f"class=PermissionError errno={errno.EACCES} winerror=32",
        ])
        self.assertNotIn("PASS:", output)

    def test_cleanup_fails_after_all_checks_without_forwarding_unknown_number(self):
        status, called, diagnostics, output = self.invoke(cleanup=self.permission_error(8675309))
        self.assertEqual(status, 1)
        self.assertEqual(called, ["profile-setup", "cli", "desktop", "agent", "filter", "profile-cleanup"])
        self.assertEqual(diagnostics, [
            "FAIL: phase seven trust check stage=profile-cleanup role=primary outcome=error "
            f"class=PermissionError errno={errno.EACCES} winerror=other",
        ])
        self.assertNotIn("PASS:", output)

    def test_only_allowlisted_receipt_details_survive_stage_reporting(self):
        cases = trust.Receipts(trust.REGULAR_CASES)
        cases.observe("/favorite-1", receipt(media=["timeout", "private-header-value"]))
        with self.assertRaises(trust.ReceiptError) as rejected:
            cases.verify()
        status, _, diagnostics, _ = self.invoke(failing_stage="desktop", primary=rejected.exception)
        self.assertEqual(status, 1)
        self.assertEqual(diagnostics[0], "FAIL: phase seven trust check stage=desktop role=primary "
                                         "outcome=error class=IsolationError errno=none winerror=none")
        self.assertIn("regular-desktop: Missing-device request failed: video=timeout audio=invalid",
                      diagnostics[1])
        self.assertNotIn("private-header-value", diagnostics[1])
        status, _, unchecked, _ = self.invoke(
            failing_stage="desktop", primary=trust.isolation.IsolationError("private-path"))
        self.assertEqual(status, 1)
        self.assertEqual(unchecked, diagnostics[:1])

    def test_success_requires_all_stages_and_cleanup(self):
        status, called, diagnostics, output = self.invoke()
        self.assertEqual(status, 0)
        self.assertEqual(called, ["profile-setup", "cli", "desktop", "agent", "filter", "profile-cleanup"])
        self.assertEqual(diagnostics, [])
        self.assertIn("PASS: scoped phase seven trust negative controls", output)


if __name__ == "__main__":
    unittest.main()
