"""Offline checks for the ENG-02 companion evidence boundary."""

from http.client import HTTPConnection
import importlib.util
import json
from pathlib import Path
import queue
import tempfile
import threading
import unittest
from unittest.mock import Mock


SPEC = importlib.util.spec_from_file_location("companion_probe", Path(__file__).with_name("probe.py"))
probe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(probe)
ORIGIN = "chrome-extension://mmhaaaogaiffhodpfoifkgcohohjdhff"
WAITING = {"status": "waiting", "phase": "sleep", "proof": {}}
COMPLETE = {"status": "pass", "phase": "verified",
            "proof": {**dict.fromkeys(probe.CHECKS, True), "before": 11, "after": 2}}


class CompanionTests(unittest.TestCase):
    def test_only_mac_chrome_can_request_shutdown_after_receipt(self):
        timeout = probe.subprocess.TimeoutExpired("synthetic", 2)
        child = Mock()
        child.wait.side_effect = [timeout, 0]
        probe.close_profile(child, mac_chrome=True)
        child.terminate.assert_called_once_with()
        child.kill.assert_not_called()
        child.wait.side_effect = [timeout, -15]
        with self.assertRaises(probe.Failed):
            probe.close_profile(child, mac_chrome=True)
        child.reset_mock()
        child.wait.side_effect = [timeout]
        with self.assertRaises(probe.subprocess.TimeoutExpired):
            probe.close_profile(child, mac_chrome=False)
        child.terminate.assert_not_called()

    def test_unpacked_versions_change_only_the_version(self):
        manifest = json.loads((probe.HERE / "manifest.json").read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory(prefix="rustriva-version-test-") as work:
            root = Path(work)
            (root / "companion").mkdir()
            for version in ("0.1.0", "0.1.1", "0.1.2"):
                probe.publish_version(root, version)
                staged = json.loads((root / "companion/manifest.json").read_text(encoding="utf-8"))
                self.assertEqual(staged, {**manifest, "version": version})
                self.assertEqual(probe.extension_origin(staged), ORIGIN)
                self.assertNotIn("update_url", staged)

    def test_alarm_withdrawal_preserves_identity_and_other_permissions(self):
        manifest = json.loads((probe.HERE / "manifest.json").read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory(prefix="rustriva-alarms-test-") as work:
            root = Path(work)
            (root / "companion").mkdir()
            path = root / "companion/manifest.json"
            probe.publish_version(root, "0.1.1", withdraw_alarms=True)
            restricted = json.loads(path.read_text(encoding="utf-8"))
            self.assertEqual(restricted, {**manifest, "version": "0.1.1",
                                         "permissions": ["tabs", "scripting", "storage"]})
            self.assertEqual(probe.extension_origin(restricted), ORIGIN)
            probe.publish_version(root, "0.1.2")
            self.assertEqual(json.loads(path.read_text(encoding="utf-8")), {**manifest, "version": "0.1.2"})

    def test_lifecycle_requires_declaration_grant_and_real_operation_per_launch(self):
        for launch, version in probe.VERSIONS.items():
            enabled = launch not in ("update", "restricted")
            alarm = {"declared": enabled, "granted": enabled,
                     "operation": "created-cleared" if enabled else "unavailable"}
            report = {"launch": launch, "version": version, "tab": 1, "document": "A1" * 16}
            probe.validate_profile({**report, "alarm": alarm}, launch, version, lifecycle=True)
            with self.assertRaises(probe.Failed):
                probe.validate_profile({**report, "alarm": alarm}, launch, version)
            with self.assertRaises(probe.Failed):
                probe.validate_profile(report, launch, version, lifecycle=True)
            for bad in (None, {}, {**alarm, "granted": not enabled}, {**alarm, "declared": not enabled},
                        {**alarm, "declared": int(enabled)}, {**alarm, "granted": int(enabled)},
                        {**alarm, "operation": "unavailable" if enabled else "created-cleared"},
                        {**alarm, "operation": "private-canary"}, {**alarm, "extra": True}):
                with self.subTest(launch=launch, evidence=bad), self.assertRaises(probe.Failed) as failure:
                    probe.validate_profile({**report, "alarm": bad}, launch, version, lifecycle=True)
                self.assertNotIn("private-canary", str(failure.exception))

    def test_profile_report_requires_matching_launch_and_runtime_version(self):
        report = {"launch": "recover", "version": "0.1.2", "tab": 1, "document": "A1" * 16}
        self.assertEqual(probe.validate_profile(report, "recover", "0.1.2"), (1, report["document"]))
        for change in ({"launch": "interrupt"}, {"version": "0.1.1"}, {"tab": True}, {"tab": -1},
                       {"tab": 2**31}, {"document": "A" * 31}, {"document": "Z" * 32},
                       {"document": 42}, {"extra": True}, {"failed": "private-canary"}):
            with self.assertRaises(probe.Failed) as failure:
                probe.validate_profile({**report, **change}, "recover", "0.1.2")
            self.assertNotIn("private-canary", str(failure.exception))

    def test_cef_profile_receipt_requires_verified_document_challenge(self):
        handler = object.__new__(probe.ProfileFixture)
        server = handler.server = Mock(loaded=True, launch="seed", lifecycle=False, reports=queue.Queue())
        handler.record({"challenge": "seed"})
        server.binding.request.assert_called_once_with()
        self.assertTrue(server.reports.empty())
        record = {"launch": "seed", "version": "0.1.0", "tab": 9,
                  "document": "A"*32, "nonce": "2"*32}
        handler.record(record.copy())
        server.binding.verify.assert_called_once_with([[9, "A"*32, "2"*32]], {9: 0})
        self.assertEqual(server.reports.get_nowait(), (9, "A"*32))
        server.binding.verify.side_effect = ValueError("private-canary")
        with self.assertRaises(ValueError):
            handler.record(record.copy())
        failure = server.reports.get_nowait()
        self.assertIsInstance(failure, probe.Failed)
        self.assertNotIn("private-canary", str(failure))
        server.binding = None
        with self.assertRaises(ValueError):
            handler.record(record.copy())
        self.assertIsInstance(server.reports.get_nowait(), probe.Failed)

    def test_profile_cookie_and_one_load_per_launch(self):
        with tempfile.TemporaryDirectory(prefix="rustriva-cookie-test-") as work:
            with probe.fixture(Path(work), probe.ProfileFixture) as (server, _, _):
                server.cookies, server.loaded = ["owner=expected"], False

                def visit(cookie):
                    conn = HTTPConnection("127.0.0.1", server.server_port, timeout=3)
                    try:
                        conn.request("GET", "/start/" + server.run, headers={"Cookie": cookie})
                        response = conn.getresponse()
                        response.read()
                        return response.status
                    finally:
                        conn.close()

                self.assertEqual(visit("owner=foreign"), 403)
                self.assertFalse(server.loaded)
                self.assertIsInstance(server.reports.get_nowait(), probe.Failed)
                self.assertEqual(visit("owner=expected"), 200)
                self.assertTrue(server.loaded)
                self.assertEqual(visit("owner=expected"), 403)
                self.assertIsInstance(server.reports.get_nowait(), probe.Failed)

    def test_identity_and_scope(self):
        manifest = json.loads((probe.HERE / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(probe.extension_origin(manifest), ORIGIN)
        self.assertEqual(manifest["manifest_version"], 3)
        self.assertEqual(manifest["incognito"], "not_allowed")
        self.assertEqual(manifest["host_permissions"], ["http://127.0.0.1/*"])
        self.assertEqual(set(manifest["permissions"]), {"tabs", "scripting", "storage", "alarms"})
        self.assertNotIn("externally_connectable", manifest)
        self.assertNotIn("content_scripts", manifest)

    def test_each_observation_is_required(self):
        probe.validate(WAITING, False)
        probe.validate(COMPLETE, True)
        for key in COMPLETE["proof"]:
            with self.subTest(key=key):
                missing = COMPLETE["proof"].copy()
                del missing[key]
                for bad in [missing, {**missing, key: False}, {**missing, key: "true"}]:
                    with self.assertRaises(probe.Failed):
                        probe.validate({**COMPLETE, "proof": bad}, True)

    def test_wrong_phase_extra_fields_and_counts_fail(self):
        for bad, waiting in [(WAITING, True), (COMPLETE, False),
                             ({**COMPLETE, "status": "fail"}, True),
                             ({**COMPLETE, "phase": "sleep"}, True),
                             ({**COMPLETE, "extra": 1}, True),
                             ({**WAITING, "proof": {"extra": True}}, False)]:
            with self.assertRaises(probe.Failed):
                probe.validate(bad, waiting)
        for n in (False, True, 0, 256, -1):
            with self.assertRaises(probe.Failed):
                probe.validate({**COMPLETE, "proof": {**COMPLETE["proof"], "after": n}}, True)

    def test_unknown_diagnostic_never_echoes_text(self):
        with self.assertRaisesRegex(probe.Failed, "^Unknown phase$"):
            probe.validate({"phase": "secret-canary", "status": "fail", "proof": {}}, False)

    def test_reject_archive_before_extracting(self):
        for snapshot, binary in ((False, "chrome-win64"), (True, "chrome-win")):
            with self.subTest(snapshot=snapshot), tempfile.TemporaryDirectory(
                prefix="rustriva-companion-test-"
            ) as work:
                folder = Path(work)
                bad = folder / "test.zip"
                bad.write_bytes(b"not a browser")
                with self.assertRaisesRegex(probe.Failed, "Archive mismatch"):
                    probe.acquire(folder, "win64", bad, chromium_snapshot=snapshot)
                self.assertFalse((folder / binary).exists())

    def test_chromium_snapshot_refuses_non_windows_target_before_download(self):
        with self.assertRaisesRegex(probe.Failed, "Chromium snapshot requires Windows x64"):
            probe.acquire(None, "mac-arm64", None, chromium_snapshot=True)

    def test_origin_host_path_and_request_bounds(self):
        with probe.ThreadingHTTPServer(("127.0.0.1", 0), probe.Fixture) as server:
            server.extension, server.run = ORIGIN, "trial"
            server.reports = queue.Queue(maxsize=3)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                def post(path="/result/trial", origin=ORIGIN, host=None, data=None):
                    conn = HTTPConnection("127.0.0.1", server.server_port, timeout=3)
                    headers = {"Content-Type": "application/json", "Origin": origin}
                    if host:
                        headers["Host"] = host
                    try:
                        conn.request("POST", path, data or json.dumps(WAITING), headers)
                        return conn.getresponse().status
                    finally:
                        conn.close()

                self.assertEqual(post(origin="http://127.0.0.1"), 403)
                self.assertEqual(post(path="/result/other"), 403)
                self.assertEqual(post(host="other.test"), 403)
                self.assertEqual(post(data="x" * 2049), 400)
                self.assertTrue(server.reports.empty())
                self.assertEqual(post(), 200)
                self.assertEqual(server.reports.get_nowait(), WAITING)
            finally:
                server.shutdown()
                thread.join(timeout=3)
