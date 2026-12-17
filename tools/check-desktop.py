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

    def __init__(self, *, socket_timeout=None):
        self.events = []
        self.connections = 0
        self.socket_timeout = socket_timeout
        super().__init__(("127.0.0.1", 0), Handler)

    def get_request(self):
        connection, address = super().get_request()
        self.connections += 1
        connection.settimeout(self.socket_timeout)
        return connection, address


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
            rb"(toolbar-ready|first-title|start-controls|favorites|about|update-fixture|settings|tabs|restore)",
            line,
        ):
            return line.decode("ascii")
        match = re.fullmatch(
            rb"Desktop toolbar check failed\. stage="
            rb"(start-controls|favorites|about|update-fixture|settings|tabs) assertion=([0-9]{1,2})",
            line,
        )
        if match and int(match[2]) <= 91:
            return line.decode("ascii")
    return None


def desktop_scenario_error(stderr):
    """Classify only complete lines emitted by the desktop fixture."""
    if marker := fixture_stage_error(stderr):
        return marker
    causes = {
        b"AppKit did not move focus into the address bar.",
        b"AppKit fixture window did not become key.",
        b"AppKit content input did not receive focus.",
        b"AppKit F6 did not reach the shortcut router.",
        b"AppKit F6 lost its active projection.",
        b"AppKit toolbar did not become first responder.",
        b"Web content did not receive focus.",
        b"Desktop verification timed out.",
        b"Desktop toolbar check failed.",
        b"Cannot attach browser keyboard controls.",
        b"The desktop writer failed to exit cleanly.",
        b"Desktop seed windows changed.",
        b"Desktop seed workspace order or metadata changed.",
        b"Reopened desktop toolbar mismatch.",
        b"Reopened desktop graph differs from its seed.",
        b"Reopened native windows differ from the saved graph.",
        b"Desktop fixture failed. stage=setup",
        b"Desktop fixture failed. stage=seed-executable",
        b"Desktop fixture failed. stage=seed-launch",
        b"Desktop fixture failed. stage=seed-collect",
        b"Desktop fixture failed. stage=seed-output",
        b"Desktop fixture failed. stage=witness-write",
        b"Desktop fixture failed. stage=witness-read",
        b"Desktop fixture failed. stage=restart-run",
        b"Desktop fixture failed. stage=restart-exit",
        b"Desktop fixture failed. stage=cleanup",
    }
    for line in stderr.splitlines():
        line = line.removeprefix(b"Rustriva: ")
        if line in causes:
            return line.decode("ascii")
    return None


def control(server):
    opener = build_opener(ProxyHandler({}))
    with opener.open(f"http://127.0.0.1:{server.server_port}/control", timeout=5) as response:
        require(response.read() == b"ok", "listener unavailable")


def check(executable, server, home):
    port = str(server.server_port)
    origin = "http://127.0.0.1:" + port
    control(server)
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
    try:
        result = subprocess.run(
            [executable, "--check-desktop", port], env=env, capture_output=True,
            stdin=subprocess.DEVNULL, timeout=65,
        )
    except subprocess.TimeoutExpired:
        raise SystemExit(f"FAIL: desktop runner timed out after {server.events.count('page')} page requests") from None
    except OSError:
        raise SystemExit(
            f"FAIL: desktop runner launch or collection failed after {server.events.count('page')} page requests"
        ) from None
    expected = (b"PASS: profile 2, two explicit opens, favorites, two windows, "
                b"moved workspace, 50 tabs and restart")
    if result.returncode and (marker := desktop_scenario_error(result.stderr)):
        require(False, f"{marker} page_requests={server.events.count('page')}")
    require(result.returncode == 0,
            f"desktop scenario exit {result.returncode} after {server.events.count('page')} page requests")
    require(result.stdout.strip() == expected,
            f"desktop scenario output mismatch after {server.events.count('page')} page requests")
    control(server)


def check_modes(executable, server, home):
    control(server)
    env = dict(os.environ, HOME=home, USERPROFILE=home, LOCALAPPDATA=home, APPDATA=home)
    require("RUSTRIVA_MANAGED_POLICY" not in env, "use a dedicated unmanaged test environment")
    result = subprocess.run(
        [executable, "--check-daily-modes", str(server.server_port)], env=env,
        capture_output=True, stdin=subprocess.DEVNULL, timeout=55,
    )
    expected = b"PASS: managed and private daily modes in EN and IT"
    if result.returncode:
        for line in result.stderr.splitlines():
            marker = line.removeprefix(b"Rustriva: ")
            if re.fullmatch(rb"Daily modes check failed\. stage=(managed|private)-(en|it)", marker):
                require(False, marker.decode("ascii"))
    require(result.returncode == 0 and result.stdout.strip() == expected,
            f"daily modes scenario exit {result.returncode}")
    control(server)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--runs", type=int, choices=range(1, 4), default=1)
    parser.add_argument("--daily-modes", action="store_true")
    options = parser.parse_args()
    exe = options.executable.resolve(strict=True)
    for run in range(1, options.runs + 1):
        with Listener(socket_timeout=5 if options.daily_modes else None) as server, \
                tempfile.TemporaryDirectory(prefix="rustriva-activation-") as home:
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                if options.daily_modes:
                    check_modes(exe, server, home)
                else:
                    check(exe, server, home)
            finally:
                server.shutdown()
                worker.join(timeout=5)
        require(not worker.is_alive(), "fixture listener did not stop")
        if options.daily_modes:
            require(server.events == ["control", "control"] and server.connections == 2,
                    "unexpected connection to the daily modes listener")
            print("PASS: managed and private daily modes in EN and IT")
            print("PASS: two controls, zero browser TCP connections to the fixture listener")
            continue
        require(server.events == ["control", "page", "page", "control"],
                "unexpected request, missing control or cookie")
        print(f"PASS: independent 50-tab desktop trial {run}/{options.runs}")
    if options.daily_modes:
        return
    if sys.platform == "darwin":
        print("PASS: synthetic AppKit F6 from the content first responder to the focused address bar")
    print("PASS: profile 2, two explicit opens, favorites, two windows, moved workspace, "
          "50 tabs and restart")
    print("PASS: three early policy denials, two controls, two page requests, zero cookies")


if __name__ == "__main__":
    main()
