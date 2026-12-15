"""Offline checks for the native artifact verifier. No executable files are launched."""

from contextlib import redirect_stderr
import importlib.util
import io
import os
from pathlib import Path
import struct
from subprocess import CompletedProcess, SubprocessError, TimeoutExpired
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "native_artifact", Path(__file__).with_name("check-native-artifact.py")
)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


def pe(machine=0x8664, flags=0x22, magic=0x20B):
    data = bytearray(512)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 128)
    struct.pack_into("<4sHH12xHHH", data, 128, b"PE\0\0", machine, 3, 240, flags, magic)
    return data


def mach(cpu=0x0100000C, kind=2):
    return struct.pack("<8I", 0xFEEDFACF, cpu, 0, kind, 1, 128, 0, 0)


class NativeArtifactTest(unittest.TestCase):
    def test_windows_requires_x64_pe32_plus_executable(self):
        self.assertTrue(check.executable_header(pe(), check.WINDOWS))
        for value in (pe(machine=0xAA64), pe(flags=0x2022), pe(flags=0),
                      pe(magic=0x10B), mach()):
            self.assertFalse(check.executable_header(value, check.WINDOWS))

    def test_mac_requires_thin_arm64_executable(self):
        self.assertTrue(check.executable_header(mach(), check.MAC))
        for value in (mach(cpu=0x01000007), mach(kind=6), b"\xca\xfe\xba\xbe" + mach(), pe()):
            self.assertFalse(check.executable_header(value, check.MAC))

    def test_truncation_and_offsets_are_rejected(self):
        for size in (0, 2, 31, 63, 128, 153, 200):
            self.assertFalse(check.executable_header(pe()[:size], check.WINDOWS))
        forged = pe()
        struct.pack_into("<I", forged, 60, 0xFFFFFFFF)
        self.assertFalse(check.executable_header(forged, check.WINDOWS))
        self.assertFalse(check.executable_header(mach()[:-1], check.MAC))

    def test_child_diagnostics_stay_private_on_mismatch(self):
        canary = "private-canary"
        for code, out, err in [(1, b"", b"private-canary"), (1, b"private-canary", b"error\n"),
                               (0, b"", b"error\n"), (255, b"", b"error\n")]:
            result = CompletedProcess([], code, out, err)
            with patch.object(check, "run", return_value=result):
                with self.assertRaises(check.CheckFailed) as raised:
                    check.check_case(Path(canary), "session", canary, "error", failure=True)
            self.assertNotIn(canary, str(raised.exception))

    def test_success_requires_exact_counts_and_no_diagnostics(self):
        for code, out, err in [(0, b"tabs=3\n", b""), (0, b"tabs=4\n\n", b""),
                               (1, b"tabs=4\n", b""), (0, b"tabs=4\n", b"unexpected")]:
            with patch.object(check, "run", return_value=CompletedProcess([], code, out, err)):
                with self.assertRaises(check.CheckFailed):
                    check.check_case(Path("inspector"), "session", "input", "tabs=4")

    def test_external_inspector_records_only_the_four_verified_cases(self):
        outputs = {
            "favorites": (0, "folders=3 favorites=4 skipped_links=1\n", ""),
            "session": (0, "windows=2 labeled_windows=1 groups=1 tabs=4 pinned=1\n", ""),
            "malformed": (1, "", "Expected a valid Rustriva session file.\n"),
            "missing": (1, "", "Could not open the input file.\n"),
        }
        results = [CompletedProcess([], code, out.encode(), err.encode())
                   for code, out, err in outputs.values()]
        progress = io.StringIO()
        with (tempfile.TemporaryDirectory() as directory,
              patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}),
              redirect_stderr(progress),
              patch.object(check, "run", side_effect=results) as run):
            source = Path(directory) / "synthetic-inspector"
            source.write_bytes(b"synthetic")
            cases = check.check_inspector(source, check.digest(source))
        self.assertEqual(cases, {name: {"exit": code, "stdout": out, "stderr": err}
                                 for name, (code, out, err) in outputs.items()})
        self.assertEqual([call.args[0][1:] for call in run.call_args_list], [
            ["favorites", "favorites.html"], ["session", "session-v1.json"],
            ["session", "canary-name.json"], ["favorites", "canary-missing.html"],
        ])
        self.assertFalse(run.call_args.args[1].exists())
        self.assertEqual(progress.getvalue().splitlines(), [
            f"Native artifact check stage={name}" for name in (
                "scratch-create", "inspector-copy", "fixtures", "inspector-favorites",
                "inspector-session", "inspector-malformed", "inspector-missing",
                "inspector-recheck", "scratch-cleanup",
            )
        ])

    def test_stage_classifies_exceptions_without_logging_their_contents(self):
        private = "private-canary"
        failures = (
            (FileNotFoundError(private), "not-found"),
            (PermissionError(private), "permission"),
            (TimeoutError(private), "timeout"),
            (TimeoutExpired([private], 15, private, private), "timeout"),
            (SubprocessError(private), "process"),
            (ValueError(private), "format"),
            (OSError(private), "io"),
        )
        for error, category in failures:
            with self.subTest(category=category):
                stderr = io.StringIO()
                with (patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}),
                      redirect_stderr(stderr),
                      self.assertRaises(check.CheckFailed) as raised):
                    with check.stage("metadata"):
                        raise error
                self.assertEqual(str(raised.exception), f"stage=metadata category={category}")
                self.assertEqual(stderr.getvalue(), "Native artifact check stage=metadata\n")

    def test_copy_digest_mismatch_stops_before_any_child_is_launched(self):
        with (tempfile.TemporaryDirectory() as directory,
              patch.object(check, "run") as run,
              self.assertRaisesRegex(check.CheckFailed, r"stage=inspector-copy category=validation")):
            source = Path(directory) / "synthetic-inspector"
            source.write_bytes(b"synthetic")
            check.check_inspector(source, "0" * 64)
        run.assert_not_called()

    def test_inspector_timeout_reports_the_case_and_still_removes_scratch(self):
        results = (
            CompletedProcess([], 0, b"folders=3 favorites=4 skipped_links=1\n", b""),
            TimeoutExpired(["private-command"], 15, b"private-stdout", b"private-stderr"),
        )
        with (tempfile.TemporaryDirectory() as directory,
              patch.object(check, "run", side_effect=results) as run,
              self.assertRaises(check.CheckFailed) as raised):
            source = Path(directory) / "synthetic-inspector"
            source.write_bytes(b"synthetic")
            check.check_inspector(source, check.digest(source))
        self.assertEqual(str(raised.exception), "stage=inspector-session category=timeout")
        self.assertEqual(run.call_count, 2)
        self.assertFalse(run.call_args.args[1].exists())

    def test_cleanup_error_blocks_a_successful_report(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "synthetic-inspector"
            source.write_bytes(b"synthetic")
            with (tempfile.TemporaryDirectory() as work,
                  patch.object(check.tempfile, "TemporaryDirectory") as scratch,
                  patch.object(check, "check_case", return_value={}) as case,
                  self.assertRaises(check.CheckFailed) as raised):
                scratch.return_value.name = work
                scratch.return_value.cleanup.side_effect = PermissionError("private-path")
                check.check_inspector(source, check.digest(source))
            self.assertEqual(case.call_count, 4)
            self.assertEqual(str(raised.exception), "stage=scratch-cleanup category=permission")

    def test_ci_rejects_mismatched_host_toolchain_and_revision(self):
        env = {"GITHUB_ACTIONS": "true", "RUNNER_ARCH": "ARM64", "RUSTUP_TOOLCHAIN": "1.100.1",
               "GITHUB_SHA": "a" * 40}
        for key in ("GITHUB_SHA", "RUSTUP_TOOLCHAIN", "RUNNER_ARCH"):
            with (patch.dict(os.environ, {**env, key: "wrong"}),
                  patch.object(check.sys, "platform", "darwin"),
                  patch.object(check.platform, "machine", return_value="arm64"),
                  patch.object(check, "metadata", side_effect=[
                      f"host: {check.MAC}\nrelease: 1.100.1", env["GITHUB_SHA"]]),
                  self.assertRaises(check.CheckFailed)):
                check.identity(check.MAC)
