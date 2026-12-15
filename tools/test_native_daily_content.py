"""Check daily-content listener accounting without a browser process."""

from contextlib import contextmanager, redirect_stdout
from http.client import HTTPConnection
import importlib.util
from io import StringIO
from pathlib import Path
import socket
from threading import Thread
from types import SimpleNamespace
import unittest
from unittest.mock import Mock


spec = importlib.util.spec_from_file_location('daily_content', Path(__file__).with_name('check-daily-content.py'))
daily_content = importlib.util.module_from_spec(spec)
spec.loader.exec_module(daily_content)
CANARY = 'unrelated-fixture-data'


@contextmanager
def listener():
    with daily_content.Listener() as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join(timeout=5)


def exchange(server, path, headers=None):
    con = HTTPConnection('127.0.0.1', server.server_port, timeout=5)
    try:
        con.request('GET', path, headers=headers or {})
        response = con.getresponse()
        response.read()
        return response.status
    finally:
        con.close()


def expected_exchanges(server):
    for path in ('/control', '/daily-content', *daily_content.SEARCHES, '/control'):
        assert exchange(server, path) == 200


class ContentListenerTests(unittest.TestCase):
    def test_empty_connections_are_distinct_from_http_requests(self):
        with listener() as server:
            with socket.create_connection(('127.0.0.1', server.server_port), timeout=5) as conn:
                conn.shutdown(socket.SHUT_WR)
                self.assertEqual(conn.recv(4096), b'')
            for error in (ConnectionResetError(), TimeoutError()):
                handler = SimpleNamespace(rfile=Mock(peek=Mock(side_effect=error)), server=server)
                daily_content.Handler.handle(handler)
            expected_exchanges(server)
        with redirect_stdout(StringIO()) as output:
            server.verify()
        self.assertIn('started=5 answered=5 empty_eof=1 empty_reset=1 empty_timeout=1', output.getvalue())

    def test_empty_connections_cannot_make_up_for_a_missing_search(self):
        with listener() as server:
            for path in ('/control', '/daily-content', daily_content.SEARCHES[0], '/control'):
                self.assertEqual(exchange(server, path), 200)
        with self.assertRaisesRegex(SystemExit, r'order_ok=0.*search_it=0.*started=4 answered=4'):
            server.verify()

    def test_extra_requests_and_credentials_are_redacted_and_rejected(self):
        for path, headers, category in (
            (daily_content.SEARCHES[0], {}, 'search_en=2'),
            ('/unknown?' + CANARY, {}, 'unexpected_route=1'),
            ('/daily-content', {'Cookie': CANARY}, 'credentials=1'),
            ('/daily-content', {'Authorization': CANARY}, 'credentials=1'),
        ):
            with self.subTest(category=category), listener() as server:
                expected_exchanges(server)
                exchange(server, path, headers)
            with self.assertRaisesRegex(SystemExit, category) as failure:
                server.verify()
            self.assertNotIn(CANARY, str(failure.exception))

    def test_partial_http_and_wrong_methods_fail_even_with_valid_receipts(self):
        for payload, category in (
            (b'GET /control HTTP/1.0\r\nHost: 127.0.0.1\r\n', 'incomplete_request=1'),
            (b'HEAD /control HTTP/1.0\r\n\r\n', 'method_or_parse=1'),
        ):
            with self.subTest(category=category), listener() as server:
                expected_exchanges(server)
                with socket.create_connection(('127.0.0.1', server.server_port), timeout=5) as conn:
                    conn.sendall(payload)
                    conn.shutdown(socket.SHUT_WR)
                    while conn.recv(4096):
                        pass
            with self.assertRaisesRegex(SystemExit, category):
                server.verify()


if __name__ == '__main__':
    unittest.main()
