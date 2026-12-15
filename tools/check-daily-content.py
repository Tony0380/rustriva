"""Verify native content zoom and explicit loopback search in both locales."""

import argparse
from collections import Counter
from http.server import ThreadingHTTPServer
import importlib.util
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from threading import Lock, Thread
from urllib.parse import urlencode
from urllib.request import build_opener, ProxyHandler


spec = importlib.util.spec_from_file_location('profiles', Path(__file__).with_name('check-profiles.py'))
profiles = importlib.util.module_from_spec(spec)
spec.loader.exec_module(profiles)
isolation = profiles.isolation
PAGE = (b'<!doctype html><meta charset="utf-8"><title>Daily content fixture</title>'
        b'<link rel="icon" href="data:,"><p>Daily content fixture</p>')
SEARCHES = tuple(
    f"/search/{provider}?{urlencode({'q': query})}"
    for provider, query in (
        ('duckduckgo', 'synthetic caf\u00e9 + group & slot=1'),
        ('bing', 'traccia sintetica + caff\u00e8 & lotto=2'),
    )
)
ROUTES = {'/control': 'control', '/daily-content': 'content', SEARCHES[0]: 'search_en', SEARCHES[1]: 'search_it'}
EXPECTED = ('control', 'content', 'search_en', 'search_it', 'control')
RECEIPT = re.compile(rb"PASS: daily content (en|it) width=(\d{3,4})/(\d{3,4})/(\d{3,4}) search=explicit")
STAGE = re.compile(rb"Rustriva: Daily content check failed\. stage=(ready|baseline|"
                   rb"(?:zoom|restore)-(?:apply|close|read|ratio)|contrast|density|search-off|search-on|search-receipt)"
                   rb" last_width=(0|[0-9]{3,4})")


class Listener(ThreadingHTTPServer):
    daemon_threads = False

    def __init__(self):
        super().__init__(('127.0.0.1', 0), Handler)
        self.lock = Lock()
        self.counts = Counter()
        self.failures = Counter()
        self.requests = []

    def record(self, name):
        with self.lock:
            self.counts[name] += 1

    def reject(self, name):
        with self.lock:
            self.failures[name] += 1

    def handle_error(self, request, client_address):
        self.reject('listener_error')

    def verify(self):
        order_ok = tuple(self.requests) == EXPECTED
        size = len(EXPECTED)
        fields = (*ROUTES.values(), 'started', 'answered', 'empty_eof', 'empty_reset', 'empty_timeout')
        detail = ' '.join(f'{name}={self.counts[name]}' for name in fields)
        if self.failures or not order_ok or self.counts['started'] != size or self.counts['answered'] != size:
            categories = ('credentials', 'origin', 'unexpected_route', 'listener_error', 'initial_io',
                          'method_or_parse', 'incomplete_request', 'request_io', 'response_io')
            failures = ' '.join(f'{name}={self.failures[name]}' for name in categories if self.failures[name])
            raise SystemExit(f'FAIL: daily content listener order_ok={int(order_ok)} {detail} {failures}'.rstrip())
        print(f'Observed daily content listener {detail}')


class Handler(profiles.Fixture):
    def do_GET(self):
        name = ROUTES.get(self.path)
        self.io_phase = 'response_io'
        if 'Cookie' in self.headers or 'Authorization' in self.headers:
            self.server.reject('credentials')
            return self.reply(400, b'')
        if self.headers.get_all('Host') != [f'127.0.0.1:{self.server.server_port}']:
            self.server.reject('origin')
            return self.reply(400, b'')
        if name is None:
            self.server.reject('unexpected_route')
            return self.reply(404, b'')
        with self.server.lock:
            self.server.requests.append(name)
            self.server.counts[name] += 1
        self.reply(200, b'ok' if name == 'control' else PAGE)
        self.server.record('answered')

    def reply(self, status, body):
        self.send_response(status)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.send_header('Content-Security-Policy', "default-src 'none'; img-src data:")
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
    widths = []
    for language, line in zip((b'en', b'it'), lines):
        match = RECEIPT.fullmatch(line)
        if not match or match[1] != language:
            raise SystemExit('FAIL: native daily content receipt')
        base, zoom, restored = map(int, match.groups()[1:])
        if not (120 <= base <= 8192 and 77 * base <= 100 * zoom <= 83 * base and abs(restored - base) <= 2):
            raise SystemExit('FAIL: native viewport did not scale and return')
        widths.append((language.decode('ascii'), base, zoom, restored))
    return widths


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('executable', type=Path)
    executable = parser.parse_args().executable.resolve(strict=True)
    opener = build_opener(ProxyHandler({}))
    with tempfile.TemporaryDirectory(prefix='rustriva-content-home-') as home, \
            Listener() as server:
        sandbox = isolation.Sandbox(Path(home).resolve())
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
    for locale, base, zoom, restored in receipts(result):
        print(f'Observed daily content {locale} width={base}/{zoom}/{restored}')
    if worker.is_alive():
        raise SystemExit('FAIL: daily content listener did not stop')
    server.verify()
    print('PASS: one content load, two explicit synthetic searches, no other page requests')


if __name__ == '__main__':
    try:
        main()
    except subprocess.TimeoutExpired:
        sys.exit('FAIL: native daily content fixture timed out')
    except OSError as error:
        sys.exit(f'FAIL: daily content runner error ({type(error).__name__})')
