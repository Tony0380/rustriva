"""Verify the cold/warm listener without launching the native app."""

from contextlib import contextmanager
from http.client import HTTPConnection
import importlib.util
from pathlib import Path
import socket
import struct
import sys
from threading import Thread
import time
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("link_activation", Path(__file__).with_name("check-link-activation.py"))
links = importlib.util.module_from_spec(spec)
spec.loader.exec_module(links)


def require(condition, reason):
    if not condition:
        raise AssertionError(reason)


@contextmanager
def listener():
    with links.Fixture() as fixture:
        worker = Thread(target=fixture.serve_forever)
        worker.start()
        try:
            with fixture.owner_cycle():
                yield fixture
        finally:
            fixture.shutdown()
            worker.join()


def request(fixture, path, method="GET", headers=None):
    connection = HTTPConnection("127.0.0.1", fixture.server_port, timeout=3)
    try:
        connection.request(method, path, headers=headers or {})
        reply = connection.getresponse()
        reply.read()
        return reply.status
    finally:
        connection.close()


def reset_on_close(client):
    linger = "HH" if sys.platform == "win32" else "ii"
    client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack(linger, 1, 0))


class LinkActivation(unittest.TestCase):
    def test_completed_cold_warm_allow_empty_eof_and_reset(self):
        with listener() as fixture:
            endpoint = ("127.0.0.1", fixture.server_port)
            with socket.create_connection(endpoint, timeout=3):
                pass
            with socket.create_connection(endpoint, timeout=3) as client:
                reset_on_close(client)
            for path in links.ALLOWED:
                self.assertEqual(request(fixture, path), 200)
        summary = fixture.verify(require)
        self.assertEqual((summary["cold_answered"], summary["warm_answered"]), (1, 1))
        self.assertEqual((summary["empty_eof"], summary["empty_reset"]), (1, 1))

    def test_partial_request_fails_and_is_counted_even_with_valid_requests(self):
        with listener() as fixture:
            for path in links.ALLOWED:
                self.assertEqual(request(fixture, path), 200)
            with socket.create_connection(("127.0.0.1", fixture.server_port), timeout=3) as client:
                partial = f"GET /warm HTTP/1.1\r\nHost: 127.0.0.1:{fixture.server_port}\r\n"
                client.sendall(partial.encode("ascii"))
                client.shutdown(socket.SHUT_WR)
                self.assertEqual(client.recv(1024), b"")
        with self.assertRaisesRegex(AssertionError, r'incomplete_request'):
            fixture.verify(require)
        self.assertEqual(fixture.counts["started"], 3)

    def test_empty_socket_can_drain_after_owner_exit(self):
        with patch.object(links.Handler, "timeout", .15), listener() as fixture:
            for path in links.ALLOWED:
                self.assertEqual(request(fixture, path), 200)
            endpoint = ("127.0.0.1", fixture.server_port)
            with socket.create_connection(endpoint, timeout=3):
                deadline = time.monotonic() + 2
                while fixture.counts["idle_before_owner_exit"] != 1 and time.monotonic() < deadline:
                    time.sleep(.01)
                self.assertEqual(fixture.counts["idle_before_owner_exit"], 1)
                self.assertEqual(fixture.counts["empty_timeout"], 0)
                fixture.end_cycle()
        observed = fixture.verify(require)
        self.assertEqual(observed["empty_eof_during_drain"], 1)
        self.assertEqual(observed["empty_timeout"], 0)

    def test_unclosed_socket_fails_at_end_of_owner_drain(self):
        with listener() as fixture:
            for path in links.ALLOWED:
                self.assertEqual(request(fixture, path), 200)
            endpoint = ("127.0.0.1", fixture.server_port)
            with socket.create_connection(endpoint, timeout=5) as client:
                fixture.end_cycle()
                self.assertEqual(client.recv(1024), b"")
        with self.assertRaisesRegex(AssertionError, r'"empty_timeout": 1'):
            fixture.verify(require)
        self.assertEqual(fixture.counts["empty_eof"], 0)

    def test_reset_after_first_byte_fails_inside_live_owner_cycle(self):
        with listener() as fixture:
            for path in links.ALLOWED:
                self.assertEqual(request(fixture, path), 200)
            endpoint = ("127.0.0.1", fixture.server_port)
            with socket.create_connection(endpoint, timeout=3) as client:
                client.sendall(b"G")
                deadline = time.monotonic() + 2
                while fixture.counts["started"] != 3 and time.monotonic() < deadline:
                    time.sleep(.01)
                self.assertEqual(fixture.counts["started"], 3)
                reset_on_close(client)
        with self.assertRaisesRegex(AssertionError, r'"request_reset": 1'):
            fixture.verify(require)

    def test_partial_request_keeps_its_own_timeout_before_owner_exit(self):
        with patch.object(links.Handler, "timeout", .15), listener() as fixture:
            for path in links.ALLOWED:
                self.assertEqual(request(fixture, path), 200)
            endpoint = ("127.0.0.1", fixture.server_port)
            with socket.create_connection(endpoint, timeout=3) as client:
                client.sendall(b"GET /warm")
                self.assertEqual(client.recv(1024), b"")
        with self.assertRaisesRegex(AssertionError, r'"request_io": 1'):
            fixture.verify(require)
        self.assertEqual(fixture.counts["empty_timeout"], 0)

    def test_denied_traffic_and_invalid_requests_never_pass(self):
        cases = [
            ("/receiver-blocked", "GET", {}, "denied_receiver"),
            ("/sender-blocked", "GET", {}, "denied_sender"),
            ("/secret-path", "GET", {}, "unexpected_route"),
            ("/warm", "POST", {}, "method_or_parse"),
            ("/cold", "GET", {"Cookie": "secret-cookie"}, "credentials"),
            ("/cold", "GET", {"Authorization": "secret-authorization"}, "credentials"),
            ("/cold", "GET", {"Host": "invalid.example"}, "origin"),
        ]
        with listener() as fixture:
            for path in links.ALLOWED:
                self.assertEqual(request(fixture, path), 200)
            for path, method, headers, _ in cases:
                self.assertGreaterEqual(request(fixture, path, method, headers), 400)
        with self.assertRaises(AssertionError) as rejected:
            fixture.verify(require)
        self.assertNotIn("secret", str(rejected.exception))
        self.assertEqual(set(fixture.failures), {case[3] for case in cases})

    def test_duplicate_and_wrong_order_fail(self):
        for paths in (("/cold", "/warm", "/warm"), ("/warm", "/cold")):
            with self.subTest(paths=paths):
                with listener() as fixture:
                    for path in paths:
                        self.assertEqual(request(fixture, path), 200)
                with self.assertRaisesRegex(AssertionError, r"order_ok=0"):
                    fixture.verify(require)
