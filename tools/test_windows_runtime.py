"""Exercise the Windows runtime gate without running an executable."""

import json
import unittest

from windows_runtime import PREDECESSOR, previous_runtime_fixture, verify_import_listing


class RuntimeImportTests(unittest.TestCase):
    def test_accepts_windows_and_managed_loader_imports(self):
        verify_import_listing(b"\r\n    KERNEL32.dll\r\n    mscoree.dll\r\n", "setup")

    def test_il_only_x64_worker_can_have_no_native_imports(self):
        worker = b"  clr Header:\r\n               1 flags\r\n                   IL Only\r\n"
        verify_import_listing(worker, "InstallWorker.exe", managed_worker=True)
        with self.assertRaisesRegex(ValueError, "No Windows import list"):
            verify_import_listing(worker, "rustriva.exe")
        with self.assertRaisesRegex(ValueError, "No managed IL-only header"):
            verify_import_listing(worker.replace(b"IL Only", b"Native entry point"),
                                  "InstallWorker.exe", managed_worker=True)
        with self.assertRaisesRegex(ValueError, "dynamic Visual C"):
            verify_import_listing(worker + b"    VCRUNTIME140.dll\n", "InstallWorker.exe",
                                  managed_worker=True)

    def test_rejects_empty_or_nonmatching_output(self):
        with self.assertRaisesRegex(ValueError, "No Windows import list"):
            verify_import_listing(b"Could not inspect installer.dll\n", "setup")

    def test_rejects_redistributable_from_normal_or_delayed_dependencies(self):
        for dll in (b"VCRUNTIME140.dll", b"vcruntime140_1.dll", b"MSVCP140_2.DLL",
                    b"api-ms-win-crt-runtime-l1-1-0.dll", b"ucrtbase.dll"):
            with self.subTest(dll=dll), self.assertRaisesRegex(ValueError, "dynamic Visual C"):
                verify_import_listing(
                    b"    ntdll.dll\r\n\r\n  delay load dependencies:\r\n    " + dll + b"\r\n",
                    "rustriva.exe",
                )

    def test_only_exact_predecessor_bytes_can_use_the_isolated_fixture(self):
        previous = json.loads(PREDECESSOR.read_bytes())
        major, minor, patch = (int(part) for part in previous["version"].split("."))
        synthetic = f"{major}.{minor}.{patch + 1}"
        revision = previous["revision"]
        windows = previous["windows-x64"]
        hashes = {"rustriva.exe": windows["binary_sha256"],
                  "rustriva-inspect.exe": windows["inspector_sha256"]}
        self.assertTrue(previous_runtime_fixture("test", previous["version"], revision, hashes))
        self.assertTrue(previous_runtime_fixture("test", synthetic, revision, hashes))
        self.assertFalse(previous_runtime_fixture("", synthetic, revision, hashes))
        self.assertFalse(previous_runtime_fixture("test", synthetic, "new-revision", hashes))
        for binary in hashes:
            with self.subTest(binary=binary):
                self.assertFalse(previous_runtime_fixture("test", synthetic, revision,
                                                          hashes | {binary: "different"}))


if __name__ == "__main__":
    unittest.main()
