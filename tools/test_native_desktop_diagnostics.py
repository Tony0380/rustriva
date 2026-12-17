"""Verify that the desktop runner preserves only closed diagnostic messages."""

import os
from pathlib import Path
import runpy
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


CHECK = runpy.run_path(str(Path(__file__).with_name("check-desktop.py")))
MISMATCHES = (b"Reopened desktop graph differs from its seed.",
              b"Reopened native windows differ from the saved graph.")
DENIALS = (b"Rustriva: External activation is disabled by policy.",
           b"Rustriva: Invalid RUSTRIVA_MANAGED_POLICY.",
           b"Rustriva: Invalid RUSTRIVA_MANAGED_POLICY.")


class DesktopDiagnostics(unittest.TestCase):
    def test_graph_mismatches_are_forwarded_as_complete_lines(self):
        diagnose = CHECK["desktop_scenario_error"]
        for reason in MISMATCHES:
            with self.subTest(reason=reason):
                self.assertEqual(diagnose(b"uncontrolled\r\nRustriva: " + reason + b"\r\nextra"),
                                 reason.decode("ascii"))
                for bad in (b"prefix " + reason, reason + b" extra", b"Rustriva: Rustriva: " + reason):
                    self.assertIsNone(diagnose(bad))

    def test_boundary_diagnostics_reject_unrecognized_stages_and_values(self):
        diagnose = CHECK["desktop_scenario_error"]
        for token in ("seed-launch", "seed-output", "witness-read", "restart-run", "restart-exit"):
            message = f"Desktop fixture failed. stage={token}"
            self.assertEqual(diagnose(message.encode()), message)
            self.assertIsNone(diagnose(message.encode() + b" /uncontrolled"))
        self.assertIsNone(diagnose(b"Desktop fixture failed. stage=unknown"))
        self.assertIsNone(diagnose(b"Desktop verification timed out. stage=private"))

    def test_unknown_exit_wait_failure_and_invalid_output_stay_failed(self):
        scenarios = (
            (SimpleNamespace(returncode=1, stdout=b"", stderr=b"uncontrolled"),
             "desktop scenario exit 1 after 2 page requests"),
            (subprocess.TimeoutExpired(["uncontrolled"], 65, stderr=b"uncontrolled"),
             "desktop runner timed out after 2 page requests"),
            (PermissionError("uncontrolled"),
             "desktop runner launch or collection failed after 2 page requests"),
            (SimpleNamespace(returncode=0, stdout=b"uncontrolled", stderr=MISMATCHES[0]),
             "desktop scenario output mismatch after 2 page requests"),
        )
        for outcome, expected in scenarios:
            with self.subTest(expected=expected), tempfile.TemporaryDirectory() as home:
                fixture = SimpleNamespace(server_port=43100, events=[])
                calls = []

                def child(args, **options):
                    calls.append((args, options["timeout"]))
                    if len(calls) <= len(DENIALS):
                        return SimpleNamespace(returncode=1, stdout=b"", stderr=DENIALS[len(calls) - 1])
                    fixture.events.extend(("page", "page"))
                    if isinstance(outcome, BaseException):
                        raise outcome
                    return outcome

                runner = SimpleNamespace(run=child, DEVNULL=subprocess.DEVNULL,
                                         TimeoutExpired=subprocess.TimeoutExpired)
                function = CHECK["check"]
                def control(_server):
                    fixture.events.append("control")
                with (patch.dict(function.__globals__, subprocess=runner, control=control),
                      patch.dict(os.environ, {}, clear=True)):
                    with self.assertRaisesRegex(SystemExit, f"^FAIL: {expected}$"):
                        function(Path("fixture-browser"), fixture, home)
                self.assertEqual([timeout for _, timeout in calls], [12, 12, 12, 65])
                self.assertEqual(calls[-1][0][1:], ["--check-desktop", "43100"])
                self.assertEqual(fixture.events, ["control", "page", "page"])


if __name__ == "__main__":
    unittest.main()
