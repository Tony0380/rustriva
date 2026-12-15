"""Check regular profile routing, favorites and the 50-tab desktop on loopback."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
from urllib.request import build_opener, ProxyHandler


class Listener(ThreadingHTTPServer):
    daemon_threads = False
    allow_reuse_address = False

    def __init__(self):
        self.events = []
        super().__init__(("127.0.0.1", 0), Handler)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == "/control":
            name, body = "control", b"ok"
        elif self.path == "/favorite":
            name = "page"
            body = (b'<!doctype html><title>Synthetic favorite</title>'
                    b'<link rel="icon" href="data:,"><input aria-label="Test control">')
        else:
            name, body = "unexpected", b""
        self.server.events.append("cookie" if "Cookie" in self.headers else name)
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def send_error(self, *args, **kwargs):
        self.server.events.append("unexpected")
        super().send_error(*args, **kwargs)


def require(ok, message):
    if not ok:
        raise SystemExit("FAIL: " + message)


def fixture_stage_error(stderr):
    """Return one allowlisted native failure detail without exposing stderr."""
    for line in stderr.splitlines():
        line = line.removeprefix(b"Rustriva: ")
        if re.fullmatch(
            rb"Desktop verification timed out\. stage="
            rb"(toolbar-ready|first-title|start-controls|favorites|about|update-fixture|settings|restore)",
            line,
        ):
            return line.decode("ascii")
        match = re.fullmatch(
            rb"Desktop toolbar check failed\. stage="
            rb"(start-controls|favorites|about|update-fixture|settings) assertion=([0-9]{1,2})",
            line,
        )
        if match and int(match[2]) <= 46:
            return line.decode("ascii")
    return None


def check(executable, server, home):
    port = str(server.server_port)
    origin = "http://127.0.0.1:" + port
    opener = build_opener(ProxyHandler({}))

    def control():
        with opener.open(origin + "/control", timeout=5) as response:
            require(response.read() == b"ok", "listener unavailable")

    control()
    env = dict(os.environ, HOME=home, USERPROFILE=home, LOCALAPPDATA=home, APPDATA=home)
    require("RUSTRIVA_MANAGED_POLICY" not in env, "use a dedicated unmanaged test environment")
    for policy, message in [
        ("external=deny", "External activation is disabled by policy."),
        ("permissions=allow", "Invalid RUSTRIVA_MANAGED_POLICY."),
        ("compact=true,compact=false", "Invalid RUSTRIVA_MANAGED_POLICY."),
    ]:
        result = subprocess.run(
            [executable, "--profile", "2", "--open", origin + "/denied"],
            env=dict(env, RUSTRIVA_MANAGED_POLICY=policy), capture_output=True,
            stdin=subprocess.DEVNULL, timeout=12,
        )
        require(result.returncode == 1 and not result.stdout
                and result.stderr.decode("utf-8").strip() == "Rustriva: " + message,
                "unexpected policy result")
        require(not list(Path(home).rglob("Rustriva")) and server.events == ["control"],
                "denied activation created state or made a request")
    result = subprocess.run(
        [executable, "--check-desktop", port], env=env, capture_output=True,
        stdin=subprocess.DEVNULL, timeout=65,
    )
    expected = (b"PASS: profile 2, two explicit opens, favorites, two windows, "
                b"moved workspace, 50 tabs and restart")
    if result.returncode and (marker := fixture_stage_error(result.stderr)):
        require(False, f"{marker} page_requests={server.events.count('page')}")
    for cause in (b"AppKit did not move focus into the address bar.",
                  b"AppKit fixture window did not become key.",
                  b"AppKit content input did not receive focus.",
                  b"AppKit F6 did not reach the shortcut router.",
                  b"AppKit F6 lost its active projection.",
                  b"AppKit toolbar did not become first responder.",
                  b"Web content did not receive focus.", b"Desktop verification timed out.",
                  b"Desktop toolbar check failed.", b"Cannot attach browser keyboard controls.",
                  b"Reopened desktop toolbar mismatch.", b"The desktop writer failed to exit cleanly."):
        if result.returncode and cause in result.stderr:
            raise SystemExit("FAIL: " + cause.decode("ascii"))
    require(result.returncode == 0 and result.stdout.strip() == expected,
            f"desktop scenario exit {result.returncode} after {server.events.count('page')} page requests")
    control()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--runs", type=int, choices=range(1, 4), default=1)
    options = parser.parse_args()
    exe = options.executable.resolve(strict=True)
    for run in range(1, options.runs + 1):
        with Listener() as server, tempfile.TemporaryDirectory(prefix="rustriva-activation-") as home:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                check(exe, server, home)
            finally:
                server.shutdown()
                worker.join(timeout=5)
        require(server.events == ["control", "page", "page", "control"],
                "unexpected request, missing control or cookie")
        print(f"PASS: independent 50-tab desktop trial {run}/{options.runs}")
    if sys.platform == "darwin":
        print("PASS: synthetic AppKit F6 from the content first responder to the focused address bar")
    print("PASS: profile 2, two explicit opens, favorites, two windows, moved workspace, "
          "50 tabs and restart")
    print("PASS: three early policy denials, two controls, two page requests, zero cookies")


if __name__ == "__main__":
    main()
