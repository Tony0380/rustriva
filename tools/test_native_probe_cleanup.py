"""Reproduce the Windows probe cleanup race using only a synthetic directory."""

from contextlib import redirect_stderr
import io
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


PROBE = runpy.run_path(str(Path(__file__).resolve().parents[1] / "native/phase7/probe.py"))
ERROR = PROBE["ScratchCleanupError"]
REMOVE = PROBE["remove_scratch"]
IDENTITY = PROBE["scratch_identity"]


class CleanupTests(unittest.TestCase):
    def setUp(self):
        workspace = tempfile.TemporaryDirectory()
        self.addCleanup(workspace.cleanup)
        self.scratch = Path(workspace.name).resolve() / "scratch"
        self.child = self.scratch / "trial-3/profile/EBWebView/Default/synthetic.db"
        self.child.parent.mkdir(parents=True)
        self.child.write_bytes(b"synthetic")
        self.root_identity = IDENTITY(self.scratch)

    def test_descendant_disappears_between_enumeration_and_remove(self):
        rmtree = shutil.rmtree

        def race(path, *, onerror):
            self.assertIn(self.child, self.child.parent.iterdir())
            self.child.unlink()
            try:
                self.child.unlink()
            except FileNotFoundError:
                onerror(Path.unlink, self.child, sys.exc_info())
            rmtree(path)

        with patch.object(shutil, "rmtree", side_effect=race):
            REMOVE(self.scratch, self.root_identity)
        self.assertIsNone(IDENTITY(self.scratch))

    def test_missing_error_for_existing_child_or_outside_root_is_not_ignored(self):
        for path, scope in ((self.child, "trial-profile"), (self.scratch.parent / "outside", "unknown"),
                            (self.scratch, "root"), (self.scratch / "../outside", "unknown")):
            with self.subTest(scope=scope):
                def failed(_path, *, onerror):
                    error = FileNotFoundError(2, "uncontrolled message", path)
                    onerror(Path.unlink, path, (FileNotFoundError, error, None))

                with patch.object(shutil, "rmtree", side_effect=failed):
                    with self.assertRaisesRegex(ERROR, f"^scratch-cleanup scope={scope} error=missing errno=2$"):
                        REMOVE(self.scratch, self.root_identity)
                self.assertTrue(self.child.is_file())

    def test_incomplete_or_replaced_root_does_not_pass(self):
        with patch.object(shutil, "rmtree") as remove:
            with self.assertRaisesRegex(ERROR, "^scratch-cleanup scope=root error=ownership$"):
                REMOVE(self.scratch, (0, 0))
            remove.assert_not_called()
            with self.assertRaisesRegex(ERROR, "^scratch-cleanup scope=root error=incomplete$"):
                REMOVE(self.scratch, self.root_identity)
            remove.assert_called_once()

    def test_permanent_permission_error_retains_original_retry_budget(self):
        clock = PROBE["time"]
        ticks = 0

        def sleep(interval):
            nonlocal ticks
            self.assertEqual(interval, 0.1)
            ticks += 1

        denied = PermissionError(13, "uncontrolled message", self.child)
        with (patch.object(clock, "monotonic", side_effect=lambda: ticks / 10),
              patch.object(clock, "sleep", side_effect=sleep),
              patch.object(shutil, "rmtree", side_effect=denied) as remove):
            with self.assertRaisesRegex(ERROR, "^scratch-cleanup scope=trial-profile error=permission errno=13$"):
                REMOVE(self.scratch, self.root_identity)
            self.assertEqual((ticks, remove.call_count), (60, 61))
        self.assertTrue(self.child.is_file())

    def test_primary_error_survives_simultaneous_cleanup_error(self):
        primary = subprocess.TimeoutExpired(["uncontrolled input"], 90)
        missing = FileNotFoundError(2, "uncontrolled message", self.child)
        with (patch.object(tempfile, "mkdtemp", return_value=str(self.scratch)),
              patch.object(shutil, "rmtree", side_effect=missing)):
            with self.assertRaises(subprocess.TimeoutExpired) as observed:
                with PROBE["temporary_workspace"]():
                    raise primary
        self.assertIs(observed.exception, primary)
        stderr = io.StringIO()
        with redirect_stderr(stderr):
            PROBE["report_scratch_cleanup"](primary)
        self.assertEqual(stderr.getvalue(), "Secondary scratch-cleanup scope=trial-profile error=missing errno=2\n")


if __name__ == "__main__":
    unittest.main()
