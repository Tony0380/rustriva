import importlib.util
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
