"""Offline tests for the profile fixture and additional MCP denials."""

import asyncio
from http.client import HTTPConnection
import importlib.util
from pathlib import Path
import socket
import subprocess
import tempfile
import unittest
from unittest.mock import AsyncMock, Mock, patch


spec = importlib.util.spec_from_file_location("profiles", Path(__file__).with_name("check-profiles.py"))
profiles = importlib.util.module_from_spec(spec)
spec.loader.exec_module(profiles)
isolation = profiles.isolation
Rejected = isolation.IsolationError


def process(status=0, stdout=profiles.NATIVE + b"\n", stderr=b""):
    return subprocess.CompletedProcess([], status, stdout, stderr)


def cookie(value):
    return [] if value is None else ["rustriva_probe=" + value]


def requests(sequence):
    a, b, p = sequence.markers
    for path, before, after in (
        ("/seed-1", None, a), ("/seed-2", None, b), ("/seed-private", None, p),
        ("/read-1", a, a), ("/read-2", b, b), ("/read-private", p, p),
        ("/retain-1", a, a), ("/retain-2", b, b), ("/fresh-private", None, None),
        ("/fresh-2", None, None), ("/survivor", a, a),
    ):
        yield path, cookie(before)
        yield "/verified" + path, cookie(after)


def make_tree(root):
    for name in ("first", "second", "private"):
        (root / name).mkdir()
        (root / name / "initial").touch()


class Profiles(unittest.TestCase):
    def test_listener_checks_order_headers_replacement_and_final_cleanup(self):
        with tempfile.TemporaryDirectory() as work:
            sandbox = isolation.Sandbox(Path(work).resolve())
            with tempfile.TemporaryDirectory(dir=sandbox.scratch, prefix="rustriva-profiles-") as tmp:
                with profiles.listener(sandbox) as site:
                    root = Path(tmp)
                    make_tree(root)
                    for path, cookies in requests(site.sequence):
                        if path == "/fresh-2":
                            (root / "second" / "initial").unlink()
                        connection = HTTPConnection("127.0.0.1", site.server_port, timeout=5)
                        try:
                            connection.request("GET", path, headers={"Cookie": cookies[0]} if cookies else {})
                            response = connection.getresponse()
                            receipt = path.startswith("/verified/")
                            self.assertEqual(response.status, 204 if receipt else 200)
                            self.assertEqual(response.getheader("Cache-Control"), "no-store")
                            if not receipt:
                                self.assertIn(b"localStorage.getItem", response.read())
                        finally:
                            connection.close()
                # The last 204 is visible to the client before the handler
                # records its completion. Join all responders, as in main().
                with self.assertRaisesRegex(Rejected, "survived shutdown"):
                    site.verify(process())
            site.verify(process())
            self.assertEqual(site.sequence.summary(),
                             "documents=11 verified=11 with_cookie=15 without_cookie=7 cookie_mismatches=0")
            site.failed.set()
            with self.assertRaises(Rejected):
                site.verify(process())

    def test_no_http_bytes_and_late_socket_failures_are_distinct(self):
        server = Mock()
        probe = object.__new__(profiles.Fixture)
        probe.server = server
        probe.rfile = Mock()
        probe.rfile.peek.side_effect = [ConnectionResetError(), b"", b"G"]
        probe.handle()
        server.record.assert_called_once_with("empty_reset")
        probe.handle()
        server.record.assert_called_with("empty_eof")
        with patch.object(profiles.BaseHTTPRequestHandler, "handle",
                          side_effect=ConnectionResetError()):
            with self.assertRaises(ConnectionResetError):
                probe.handle()
        server.record.assert_called_with("started")

    def test_isolation_distinguishes_empty_connections_and_cookie_failures(self):
        with isolation.site() as target:
            with socket.create_connection(("127.0.0.1", target.server_port), timeout=5) as conn:
                conn.shutdown(socket.SHUT_WR)
                self.assertEqual(conn.recv(4096), b"")
            self.assertFalse(target.violation.is_set())
            with socket.create_connection(("127.0.0.1", target.server_port), timeout=5) as conn:
                conn.sendall(b"HEAD /page HTTP/1.0\r\n\r\n")
                self.assertIn(b"501", conn.recv(4096))
            target.observe("/page", ["unexpected=synthetic"])
            self.assertTrue(target.violation.is_set())
            self.assertEqual(target.failures, {"foreign_cookie": 1, "method_or_parse": 1})

    def test_partial_and_extra_requests_fail_even_with_valid_receipt_counts(self):
        for extra in (b"G", b"GET /favicon.ico HTTP/1.0\r\n\r\n", b"HEAD / HTTP/1.0\r\n\r\n"):
            with self.subTest(extra=extra), tempfile.TemporaryDirectory() as work:
                sandbox = isolation.Sandbox(Path(work).resolve())
                with profiles.listener(sandbox) as site:
                    for path, cookies in requests(site.sequence):
                        site.sequence.observe(path, cookies)
                    site.counts.update(started=22, answered=22)
                    with socket.create_connection(("127.0.0.1", site.server_port), timeout=5) as conn:
                        conn.sendall(extra)
                        conn.shutdown(socket.SHUT_WR)
                        while conn.recv(4096):
                            pass
                self.assertEqual(site.counts["started"], 23)
                with self.assertRaisesRegex(Rejected, "Unexpected request|extra HTTP"):
                    site.verify(process())

    def test_foreign_missing_and_repeated_headers_fail_at_every_step(self):
        sequence = profiles.Sequence()
        for path, expected in requests(sequence):
            foreign = next(cookie(m) for m in sequence.markers if cookie(m) != expected)
            for bad in (foreign, expected + foreign, [] if expected else [""]):
                with self.assertRaisesRegex(Rejected, "^Unexpected cookie header$"):
                    sequence.observe(path, bad)
            sequence.observe(path, expected)
        self.assertEqual(sequence.cookie_mismatches, 66)
        with self.assertRaisesRegex(Rejected, "Unexpected cookie header"):
            sequence.verify(process())

    def test_cookie_diagnostic_distinguishes_storage_loss_from_a_foreign_marker(self):
        for observed in ("absent", "other-fixture-profile", "unexpected-header"):
            sequence = profiles.Sequence()
            exchanges = iter(requests(sequence))
            for path, cookies in exchanges:
                if path == "/retain-2":
                    break
                sequence.observe(path, cookies)
            received = {
                "absent": [],
                "other-fixture-profile": cookie(sequence.markers[0]),
                "unexpected-header": ["unrelated=synthetic"],
            }[observed]
            with self.subTest(observed=observed), self.assertRaises(Rejected):
                sequence.observe("/retain-2", received)
            self.assertEqual(sequence.first_cookie_mismatch, ("/retain-2", "document", observed))

    def test_replay_skipped_receipts_and_no_traffic_fail(self):
        sequence = profiles.Sequence()
        for path, expected in requests(sequence):
            with self.assertRaises(Rejected):
                sequence.verify(process())
            sequence.observe(path, expected)
            with self.assertRaises(Rejected):
                sequence.observe(path, expected)

    def test_reject_process_failure_and_do_not_echo_markers(self):
        sequence = profiles.Sequence()
        for path, expected in requests(sequence):
            sequence.observe(path, expected)
        for invalid in (process(1), process(stdout=b""), process(stdout=profiles.NATIVE + b"\nextra")):
            with self.assertRaises(Rejected):
                sequence.verify(invalid)
        for marker in sequence.markers:
            for stream in ("stdout", "stderr"):
                with self.assertRaisesRegex(Rejected, "^Storage marker in diagnostics$"):
                    sequence.verify(process(**{stream: marker.encode()}))

    def test_private_directory_cannot_be_cleared_to_fake_freshness(self):
        with tempfile.TemporaryDirectory() as work:
            sandbox = isolation.Sandbox(Path(work).resolve())
            root = sandbox.scratch / "rustriva-profiles-trial"
            root.mkdir()
            make_tree(root)
            with profiles.Site(sandbox) as site:
                site.check_tree("/read-private")
                with self.assertRaises(Rejected):
                    site.check_tree("/fresh-2")
                (root / "private" / "initial").unlink()
                with self.assertRaises(Rejected):
                    site.check_tree("/fresh-private")
                sandbox.regular.mkdir()
                with self.assertRaisesRegex(Rejected, "Regular profile"):
                    site.check_tree("/seed-1")

    def test_mcp_gate_exercises_every_desktop_control(self):
        client = AsyncMock()
        asyncio.run(isolation.deny_desktop(client))
        denied = {call.args[0]: call.kwargs for call in client.denied.await_args_list}
        for tool in ("preview_import", "cancel_import", "import_history", "window-new",
                     "window-private", "window-profile:2", "window-move:2", "window-focus:2",
                     "window-forget", "window-repair", "window-rollback"):
            self.assertIn(tool, denied)
        for tool in ("apply_import", "undo_import", "browse_import", "page_import", "open_import"):
            self.assertEqual(denied[tool]["token"], isolation.B)
        self.assertEqual(denied["window_move"], {"id": 2})

    def test_mcp_gate_rejects_an_extra_window_or_desktop_store(self):
        with tempfile.TemporaryDirectory() as work:
            sandbox = isolation.Sandbox(Path(work).resolve())
            with tempfile.TemporaryDirectory(dir=sandbox.scratch, prefix="rustriva-disposable-"):
                with self.assertRaisesRegex(Rejected, "Disposable desktop"):
                    sandbox.check(0)
            agent = sandbox.scratch / "rustriva-agent-trial"
            (agent / "Desktop-0.4").mkdir(parents=True)
            with self.assertRaisesRegex(Rejected, "Desktop profile"):
                sandbox.check(1)

    def test_mcp_gate_rejects_duplicate_and_unadvertised_tools(self):
        client = isolation.Client(None)
        tools = [{"name": "browser_" + name} for name in isolation.smoke.TOOLS]
        extra = {"name": "browser_open_import"}
        with patch.object(isolation.smoke.Client, "request", new_callable=AsyncMock) as call:
            for invalid in (tools + [tools[0]], tools + [extra], tools[1:] + [extra]):
                call.return_value = {"tools": invalid}
                with self.assertRaises(Rejected):
                    asyncio.run(client.request("tools/list"))
            call.return_value = {"tools": tools}
            asyncio.run(client.request("tools/list"))
