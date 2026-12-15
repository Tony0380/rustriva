"""Exercise native workspace and window selection with counted local pages. Python 3.10+."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from threading import Thread
import time
from urllib.request import build_opener, ProxyHandler


spec = importlib.util.spec_from_file_location("isolation", Path(__file__).with_name("check-isolation.py"))
isolation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(isolation)
require = isolation.require

PAGES = {f"/workspace-{letter.lower()}": f"Synthetic workspace {letter}" for letter in "ABC"}
EXPECTED = b"PASS: live workspace and window selection and move denials in EN and IT"
DIAGNOSTIC = re.compile(
    rb"Rustriva: Live workspaces failed\. stage=(?:load-first|load-second|en-first|en-second|it-first|it-second|complete) "
    rb"cause=(?:timeout|isolation|toolbar|sequence|denial-input|denial-write|projection|document|assertion-(?:[1-9]|1[0-6]))"
)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send_error(self, code, message=None, explain=None):
        self.server.requests.append("invalid")
        self.send_response(code)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        if "Cookie" in self.headers or "Authorization" in self.headers:
            self.send_error(400)
            return
        if self.path == "/control":
            body = b"ok"
        elif self.path in PAGES:
            title = PAGES[self.path]
            body = (f'<!doctype html><meta charset="utf-8"><title>{title}</title>'
                    f'<link rel="icon" href="data:,"><h1>{title}</h1>').encode("ascii")
        else:
            self.send_error(404)
            return
        self.server.requests.append(self.path)
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Security-Policy", "default-src 'none'; img-src data:")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Listener(ThreadingHTTPServer):
    daemon_threads = False

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.requests = []

    def get_request(self):
        connection, address = super().get_request()
        connection.settimeout(5)
        return connection, address

    def handle_error(self, request, client_address):
        self.requests.append("invalid")


def run(executable, root):
    sandbox = isolation.Sandbox(root)
    with Listener() as listener:
        port = listener.server_port
        opener = build_opener(ProxyHandler({}))

        def control():
            with opener.open(f"http://127.0.0.1:{port}/control", timeout=5) as response:
                require(response.read() == b"ok", "Loopback control failed")

        worker = Thread(target=listener.serve_forever)
        worker.start()
        try:
            control()
            child = subprocess.run([executable, "--check-live-workspaces", str(port)],
                                   env=sandbox.env, cwd=root, stdin=subprocess.DEVNULL,
                                   capture_output=True, timeout=55)
            # Keep the listener open briefly for any late engine requests.
            time.sleep(0.25)
            control()
        finally:
            listener.shutdown()
            worker.join(timeout=5)
    require(not worker.is_alive(), "Workspace fixture listener did not stop")
    if child.returncode:
        for line in child.stderr.splitlines():
            if DIAGNOSTIC.fullmatch(line):
                raise isolation.IsolationError(line.decode("ascii"))
    require(child.returncode == 0 and child.stdout.splitlines() == [EXPECTED] and not child.stderr,
            f"Native live workspaces did not complete cleanly (exit {child.returncode})")
    require(listener.requests == ["/control", *PAGES, "/control"],
            "Unexpected, missing or credential-bearing request at the workspace listener")
    require(not os.path.lexists(sandbox.regular) and not any(sandbox.scratch.iterdir()),
            "Unexpected profile directory or isolated state survived shutdown")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    executable = parser.parse_args().executable.resolve()
    require(sys.platform in ("win32", "darwin") and executable.is_file(),
            "Expected a Windows or macOS browser executable")
    with tempfile.TemporaryDirectory(prefix="rustriva-check-live-workspaces-") as directory:
        run(executable, Path(directory).resolve())
    print(EXPECTED.decode("ascii"))
    print("PASS: three deliberate page requests, two controls, isolated profile cleaned")


if __name__ == "__main__":
    try:
        main()
    except subprocess.TimeoutExpired:
        sys.exit("FAIL: native live workspaces timed out")
    except isolation.IsolationError as error:
        sys.exit(f"FAIL: {error}")
    except OSError as error:
        sys.exit(f"FAIL: workspace runner error ({type(error).__name__})")
