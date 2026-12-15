import hashlib
import json
from pathlib import Path
import tempfile
import unittest
import zipfile

from preview_gate import (ARCHIVES, CHECK_JOBS, INSTALLERS, PACK_JOBS, GateError, REPOSITORY, approval,
                          check_runs, eligible_candidates, load_json, verify_archive, verify_candidate)


COMMIT = "a" * 40
PREVIOUS = "b" * 40
VERSION = "0.8.0"
RUN = 100
ATTEMPT = 2
SHA = "c" * 64


def evidence(platform="windows-x64"):
    return {"format": "rustriva-promotion-evidence-v2", "platform": platform,
            "version": VERSION, "revision": COMMIT, "previous_revision": PREVIOUS,
            "run_id": RUN, "attempt": ATTEMPT, "native": True, "upgrade": True,
            "downgrade": True, "rehearsal": True, "installer": True, "archive_sha256": SHA,
            "binary_sha256": SHA, "previous_binary_sha256": SHA,
            "rollback_sha256": SHA, "update_sha256": SHA, "installer_sha256": SHA,
            "installer_receipt_sha256": SHA}


class PreviewGateTests(unittest.TestCase):
    def test_malformed_evidence_does_not_report_contents(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "installer.json"
            path.write_bytes(b"Untrusted diagnostic\n{}")
            with self.assertRaisesRegex(GateError, r"^Malformed JSON evidence receipt: installer\.json$"):
                load_json(path)

    def test_denies_missing_native_upgrade_or_downgrade(self):
        for field in ("native", "upgrade", "downgrade", "rehearsal", "installer"):
            for value in (False, None, "true"):
                with self.subTest(field=field, value=value), self.assertRaises(GateError):
                    approval(evidence() | {field: value}, "windows-x64", COMMIT, VERSION, RUN, ATTEMPT, PREVIOUS)

    def test_denies_different_revision_previous_version_attempt_or_digest(self):
        for field, value in (("revision", PREVIOUS), ("previous_revision", COMMIT),
                             ("version", "0.9.0"), ("attempt", 1), ("run_id", 99),
                             ("archive_sha256", "invalid"), ("platform", "macos-arm64")):
            with self.subTest(field=field), self.assertRaises(GateError):
                approval(evidence() | {field: value}, "windows-x64", COMMIT, VERSION, RUN, ATTEMPT, PREVIOUS)

    def test_valid_evidence_then_missing_second_platform(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            win = root / "windows-x64"
            win.mkdir()
            zip_path = win / ARCHIVES["windows-x64"]
            binary_hash = self.make_archive(zip_path)
            archive_hash = hashlib.sha256(zip_path.read_bytes()).hexdigest()
            installer = win / INSTALLERS["windows-x64"]
            payload = b"synthetic installer fixture"
            receipt = b'{"fixture":true}'
            receipt_hash = hashlib.sha256(receipt).hexdigest()
            (win / "promotion.json").write_text(json.dumps(evidence() | {
                "binary_sha256": binary_hash, "archive_sha256": archive_hash,
                "installer_sha256": hashlib.sha256(payload).hexdigest(),
                "installer_receipt_sha256": receipt_hash, "rollback_sha256": receipt_hash,
                "update_sha256": receipt_hash,
            }), encoding="ascii")
            verify_archive(zip_path, "windows-x64", COMMIT, VERSION, archive_hash, binary_hash)
            for wrong_payload in (None, b"wrong"):
                if wrong_payload is not None:
                    installer.write_bytes(wrong_payload)
                with self.assertRaisesRegex(GateError, "native installer"):
                    verify_candidate(win, "windows-x64", COMMIT, VERSION, RUN, ATTEMPT, PREVIOUS)
            installer.write_bytes(payload)
            for name in ("installer.json", "rollback.json", "rehearsal.json"):
                with self.assertRaisesRegex(GateError, name):
                    verify_candidate(win, "windows-x64", COMMIT, VERSION, RUN, ATTEMPT, PREVIOUS)
                (win / name).write_bytes(receipt)
            verify_candidate(win, "windows-x64", COMMIT, VERSION, RUN, ATTEMPT, PREVIOUS)
            with self.assertRaisesRegex(GateError, "Missing or oversized evidence receipt"):
                eligible_candidates(root, COMMIT, VERSION, RUN, ATTEMPT, PREVIOUS)

    def test_wrong_hash_or_unsafe_archive_inventory(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "preview.zip"
            binary_hash = self.make_archive(path, extra=True)
            with self.assertRaisesRegex(GateError, "hash mismatch"):
                verify_archive(path, "windows-x64", COMMIT, VERSION, SHA, binary_hash)
            with self.assertRaisesRegex(GateError, "inventory"):
                verify_archive(path, "windows-x64", COMMIT, VERSION,
                               hashlib.sha256(path.read_bytes()).hexdigest(), binary_hash)

    @staticmethod
    def make_archive(path, extra=False):
        # A synthetic PE header exercises archive admission without executing a file.
        image = b"MZ" + bytes(58) + (64).to_bytes(4, "little") + b"PE\0\0\x64\x86"
        binary_hash = hashlib.sha256(image).hexdigest()
        build = {"format": "rustriva-preview-v1", "platform": "windows-x64", "version": VERSION,
                 "revision": COMMIT, "binaries": dict.fromkeys(("rustriva.exe", "rustriva-inspect.exe"), binary_hash)}
        with zipfile.ZipFile(path, "x") as archive:
            for name in build["binaries"]:
                archive.writestr(name, image)
            archive.writestr("BUILD.json", json.dumps(build))
            archive.writestr("REVISION", COMMIT + "\n")
            archive.writestr("LICENSE", "Synthetic")
            archive.writestr("GETTING-STARTED.md", "Synthetic")
            archive.writestr("THIRD-PARTY-NOTICES.txt", "Rustriva third-party notices\nSynthetic")
            if extra:
                archive.writestr("../outside", "Synthetic")
        return binary_hash

    def test_same_commit_native_job_set_and_both_maintainers(self):
        repo = {"full_name": REPOSITORY}
        base = {"head_sha": COMMIT, "head_branch": "main", "head_repository": repo, "repository": repo,
                "status": "completed", "conclusion": "success"}
        checks = base | {"path": ".github/workflows/checks.yml", "event": "push"}
        package = base | {"path": ".github/workflows/macos-preview.yml", "event": "workflow_dispatch",
                          "actor": {"login": "Tony0380"}, "triggering_actor": {"login": "Tony0380"}}
        jobs = {"head_sha": COMMIT, "status": "completed", "conclusion": "success", "steps": ["synthetic"]}
        portable = [jobs | {"name": name} for name in sorted(CHECK_JOBS)]
        native = [jobs | {"name": name} for name in sorted(PACK_JOBS)]
        check_runs(checks, package, portable, native, COMMIT)
        for args in ((checks | {"head_sha": PREVIOUS}, package, portable, native, COMMIT),
                     (checks, package | {"triggering_actor": {"login": "fork-owner"}}, portable, native, COMMIT),
                     (checks, package, portable, native[1:], COMMIT),
                     (checks, package, portable, [native[0], native[1] | {"steps": []}], COMMIT),
                     (checks, package, portable, [native[0], native[1] | {"conclusion": "skipped"}], COMMIT)):
            with self.subTest(args=args), self.assertRaises(GateError):
                check_runs(*args)
