"""Verify native content zoom and explicit loopback search in both locales."""

import argparse
import base64
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from threading import Thread
from urllib.parse import urlencode
from urllib.request import build_opener, ProxyHandler


spec = importlib.util.spec_from_file_location('isolation', Path(__file__).with_name('check-isolation.py'))
isolation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(isolation)
SCRIPT = (b"function report() { document.title = 'Daily content ' + "
          b"document.documentElement.clientWidth; } "
          b"addEventListener('resize', report); report();")
PAGE = (b'<!doctype html><meta charset="utf-8"><title>Daily content</title>'
        b'<link rel="icon" href="data:,"><p>Daily content fixture</p>'
        b'<script>' + SCRIPT + b'</script>')
SCRIPT_HASH = base64.b64encode(hashlib.sha256(SCRIPT).digest()).decode('ascii')
SEARCHES = tuple(
    f"/search/{provider}?{urlencode({'q': query})}"
    for provider, query in (
        ('duckduckgo', 'synthetic caf\u00e9 + group & slot=1'),
        ('bing', 'traccia sintetica + caff\u00e8 & lotto=2'),
    )
)
RECEIPT = re.compile(rb"PASS: daily content (en|it) width=(\d{3,4})/(\d{3,4})/(\d{3,4}) search=explicit")
STAGE = re.compile(rb"Rustriva: Daily content check failed\. stage=(ready|baseline|zoom|restore|"
                   rb"contrast|density|search-off|search-on|search-receipt)")


class Listener(ThreadingHTTPServer):
    daemon_threads = False

    def get_request(self):
        connection, address = super().get_request()
        connection.settimeout(5)
        return connection, address

    def handle_error(self, request, client_address):
        self.requests.append('unexpected')


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def parse_request(self):
        success = super().parse_request()
        if not success or self.command != 'GET':
            self.server.requests.append('unexpected')
        return success

    def do_GET(self):
        allowed = ('/control', '/daily-content', *SEARCHES)
        authenticated = 'Cookie' in self.headers or 'Authorization' in self.headers
        received = self.path if self.path in allowed and not authenticated else 'unexpected'
        self.server.requests.append(received)
        if received == 'unexpected':
            self.reply(404, b'')
        elif received == '/control':
            self.reply(200, b'ok')
        else:
            self.reply(200, PAGE)

    def reply(self, status, body):
        self.send_response(status)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.send_header('Content-Security-Policy', f"default-src 'none'; script-src 'sha256-{SCRIPT_HASH}'; img-src data:")
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Cache-Control', 'no-store')
        self.end_headers()
        self.wfile.write(body)


def receipts(result):
    lines = result.stdout.splitlines()
    if result.returncode or result.stderr or len(lines) != 2:
        for line in result.stderr.splitlines():
            if STAGE.fullmatch(line):
                raise SystemExit(line.decode('ascii'))
        raise SystemExit('FAIL: native daily content fixture exit or output')
    for language, line in zip((b'en', b'it'), lines):
        match = RECEIPT.fullmatch(line)
        if not match or match[1] != language:
            raise SystemExit('FAIL: native daily content receipt')
        base, zoom, restored = map(int, match.groups()[1:])
        if not (120 <= base <= 8192 and 77 * base <= 100 * zoom <= 83 * base and abs(restored - base) <= 2):
            raise SystemExit('FAIL: native viewport did not scale and return')
    return lines


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('executable', type=Path)
    executable = parser.parse_args().executable.resolve(strict=True)
    opener = build_opener(ProxyHandler({}))
    with tempfile.TemporaryDirectory(prefix='rustriva-content-home-') as home, \
            Listener(('127.0.0.1', 0), Handler) as server:
        sandbox = isolation.Sandbox(Path(home).resolve())
        server.requests = []
        port = str(server.server_port)
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            def control():
                with opener.open(f'http://127.0.0.1:{port}/control', timeout=5) as response:
                    if response.read() != b'ok':
                        raise SystemExit('FAIL: daily content listener control')

            control()
            result = subprocess.run([executable, '--check-daily-content', port], env=sandbox.env,
                                    capture_output=True, stdin=subprocess.DEVNULL, timeout=55)
            control()
        finally:
            server.shutdown()
            worker.join(timeout=5)
        if os.path.lexists(sandbox.regular) or any(sandbox.scratch.iterdir()):
            raise SystemExit('FAIL: unexpected profile or daily content scratch after exit')
    lines = receipts(result)
    if worker.is_alive() or server.requests != ['/control', '/daily-content', *SEARCHES, '/control']:
        raise SystemExit('FAIL: unexpected, missing or credential-bearing daily content request')
    for line in lines:
        print(line.decode('ascii'))
    print('PASS: one content load, two explicit synthetic searches, no other page requests')


if __name__ == '__main__':
    try:
        main()
    except subprocess.TimeoutExpired:
        sys.exit('FAIL: native daily content fixture timed out')
    except OSError as error:
        sys.exit(f'FAIL: daily content runner error ({type(error).__name__})')
