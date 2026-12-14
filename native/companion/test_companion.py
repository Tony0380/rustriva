"""Offline checks for the ENG-02 companion evidence boundary."""

from http.client import HTTPConnection
import importlib.util
import json
from pathlib import Path
import queue
import tempfile
import threading
import unittest


SPEC = importlib.util.spec_from_file_location("companion_probe", Path(__file__).with_name("probe.py"))
probe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(probe)
ORIGIN = "chrome-extension://mmhaaaogaiffhodpfoifkgcohohjdhff"
WAITING = {"status": "waiting", "phase": "sleep", "proof": {}}
COMPLETE = {"status": "pass", "phase": "verified",
            "proof": {**dict.fromkeys(probe.CHECKS, True), "before": 11, "after": 2}}


class CompanionTests(unittest.TestCase):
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
        with tempfile.TemporaryDirectory(prefix="rustriva-companion-test-") as work:
            folder = Path(work)
            bad = folder / "test.zip"
            bad.write_bytes(b"not a browser")
            with self.assertRaisesRegex(probe.Failed, "Archive mismatch"):
                probe.acquire(folder, "win64", bad)
            self.assertFalse((folder / "chrome-win64").exists())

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
