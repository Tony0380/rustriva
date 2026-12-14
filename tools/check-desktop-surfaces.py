"""Exercise the trusted desktop surfaces with a counted loopback fixture."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import subprocess
import tempfile
from threading import Thread
from urllib.request import build_opener, ProxyHandler


PAGE = (b'<!doctype html><meta charset="utf-8"><title>Synthetic article</title>'
        b'<link rel="icon" href="data:,"><main><article><h1 id="heading">Synthetic article</h1>'
        b'<p>Readable fixture paragraph</p><form><p>Ignore this form</p></form></article></main>')
EXPECTED = b"PASS: two native panes, vertical tabs, reader, history open and confirmed clear"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == "/control":
            self.reply(b"ok")
        elif self.path in ("/article?sample=1", "/article"):
            self.reply(PAGE)
        else:
            self.reply(b"", 404)

    def reply(self, body, code=200):
        item = "cookie" if "Cookie" in self.headers else self.path
        self.server.requests.append(item)
        self.send_response(code)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    binary = parser.parse_args().executable.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="rustriva-surfaces-home-") as home, \
            ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.requests = []
        port = str(server.server_port)
        opener = build_opener(ProxyHandler({}))
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            def control():
                with opener.open(f"http://127.0.0.1:{port}/control", timeout=5) as response:
                    if response.read() != b"ok":
                        raise SystemExit("FAIL: listener control")

            environment = dict(os.environ, HOME=home, USERPROFILE=home, LOCALAPPDATA=home, APPDATA=home)
            control()
            result = subprocess.run([binary, "--check-desktop-surfaces", port], env=environment,
                                    capture_output=True, stdin=subprocess.DEVNULL, timeout=55)
            control()
        finally:
            server.shutdown()
            worker.join(timeout=5)
        if result.returncode or result.stdout.strip() != EXPECTED:
            reason = result.stderr.decode("utf-8", errors="replace").strip()
            raise SystemExit(f"FAIL: desktop surfaces exit {result.returncode} ({reason})")
        if server.requests != ["/control", "/article?sample=1", "/article?sample=1", "/article", "/control"]:
            raise SystemExit("FAIL: unexpected, missing or cookie-bearing request")
    print(EXPECTED.decode("ascii"))
    print("PASS: three deliberate page requests and two controls")


if __name__ == "__main__":
    main()
