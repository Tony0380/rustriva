from contextlib import redirect_stderr, redirect_stdout
import importlib.util
import io
import json
from pathlib import Path
import plistlib
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from preview_gate import GateError


SPEC = importlib.util.spec_from_file_location("macos_installer", Path(__file__).with_name("install-macos-preview.py"))
INSTALLER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(INSTALLER)


class MacInstallerTests(unittest.TestCase):
    def test_native_rollback_pass_stays_out_of_the_installer_json(self):
        stdout, diagnostics = io.StringIO(), io.StringIO()
        line = b"PASS: candidate, previous and candidate reopened the same profile with zero fixture requests\n"
        receipt = {"format": "rustriva-macos-installer-v1", "rollback": True}
        with (patch.object(INSTALLER.subprocess, "run",
                           return_value=subprocess.CompletedProcess([], 0, stdout=line, stderr=b"")) as child,
              redirect_stdout(stdout), redirect_stderr(diagnostics)):
            INSTALLER.verify_rollback_receipt(Path("previous.app"), Path("installed.app"), Path("rollback.json"))
            print(json.dumps(receipt))
        self.assertEqual(json.loads(stdout.getvalue()), receipt)
        self.assertEqual(diagnostics.getvalue(), line.decode("ascii"))
        self.assertTrue(child.call_args.kwargs["capture_output"])
        self.assertTrue(child.call_args.kwargs["check"])

    def test_failed_native_rollback_cannot_be_an_installer_success(self):
        stdout, diagnostics = io.StringIO(), io.StringIO()
        failure = subprocess.CalledProcessError(13, ["rollback"])
        with (patch.object(INSTALLER.subprocess, "run", side_effect=failure),
              redirect_stdout(stdout), redirect_stderr(diagnostics)):
            with self.assertRaisesRegex(ValueError, "Native rollback verifier exited 13"):
                INSTALLER.verify_rollback_receipt(Path("previous.app"), Path("installed.app"), Path("rollback.json"))
        self.assertEqual(stdout.getvalue(), "")
        self.assertEqual(diagnostics.getvalue(), "")

    def test_bad_zip_hash_prevents_unpacking_and_publication(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            archive = root / "candidate.zip"
            archive.write_bytes(b"Incorrect payload")
            args = SimpleNamespace(archive=archive, archive_sha256="0" * 64, output=root / INSTALLER.DMG)

            def ditto(tool, flags, source, copy):
                self.assertEqual((tool, flags, source), ("ditto", "--qtn", archive))
                copy.write_bytes(source.read_bytes())

            with patch.object(INSTALLER, "run", side_effect=ditto) as native:
                with self.assertRaisesRegex(GateError, "SHA-256 mismatch"):
                    INSTALLER.build_installer(args)
                native.assert_called_once()
            self.assertEqual(list(root.iterdir()), [archive])

    def test_failed_attach_still_detaches_its_own_device(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            image, mountpoint = root / INSTALLER.DMG, root / "mount"
            active = {"image-path": str(image), "system-entities": [{"dev-entry": "/dev/disk5"}]}
            unrelated = {"image-path": str(root / "other.dmg"), "system-entities": [{"dev-entry": "/dev/disk6"}]}
            failure = subprocess.CalledProcessError(1, "hdiutil attach")
            busy = subprocess.CalledProcessError(1, "hdiutil detach")
            with (patch.object(INSTALLER, "run", side_effect=[
                    failure, plistlib.dumps({"images": [unrelated, active]}), busy, b"",
                    plistlib.dumps({"images": [unrelated]}),
                  ]) as native, patch.object(type(root), "is_mount", return_value=False)):
                with self.assertRaises(subprocess.CalledProcessError) as caught:
                    with INSTALLER.mounted(image, mountpoint):
                        self.fail("The failed attachment cannot be used")
                self.assertIs(caught.exception, failure)
                self.assertEqual([call.args for call in native.call_args_list[2:4]], [
                    ("hdiutil", "detach", "/dev/disk5"),
                    ("hdiutil", "detach", "-force", "/dev/disk5"),
                ])

    def test_existing_dmg_is_preserved(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / INSTALLER.DMG
            output.write_bytes(b"Existing output")
            with self.assertRaisesRegex(GateError, "Output must be a new"):
                INSTALLER.build_installer(SimpleNamespace(output=output))
            self.assertEqual(output.read_bytes(), b"Existing output")


if __name__ == "__main__":
    unittest.main()
