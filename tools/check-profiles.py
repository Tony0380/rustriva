"""Verify same-origin WebView storage against a Windows or macOS preview. Python 3.10+."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import threading


# Use the same synthetic home and restricted child environment as the MCP gate.
spec = importlib.util.spec_from_file_location("isolation", Path(__file__).with_name("check-isolation.py"))
isolation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(isolation)
require = isolation.require

NATIVE = b"PASS: native profile probe"
PASS = "PASS: profile isolation, private teardown, deletion and fresh storage"
KEY = "rustriva_probe"
COUNTERS = ("started", "answered", "empty_eof", "empty_reset", "empty_timeout",
            "initial_io", "method_or_parse", "incomplete_request", "request_io", "response_io",
            "origin", "profile_tree", "request_sequence", "unexpected_icon", "listener_error")
PAGE = """
<!doctype html><meta charset="utf-8"><link rel="icon" href="data:,">
<script>
const [key, before, write] = INPUT;
function matches(value) {
    return localStorage.length === (value === null ? 0 : 1) &&
        localStorage.getItem(key) === value &&
        document.cookie === (value === null ? '' : key + '=' + value);
}
async function check() {
    if (!matches(before)) return false;
    if (write !== null) {
        localStorage.setItem(key, write);
        document.cookie = key + '=' + write + '; Path=/; SameSite=Lax; Max-Age=600';
    }
    if (!matches(write ?? before)) return false;
    const reply = await fetch('/verified' + location.pathname, {credentials: 'same-origin'});
    return reply.status === 204;
}
check().catch(() => false).then(ok => {
    document.title = ok ? 'checked' + location.pathname : 'mismatch';
});
</script>
"""


class Sequence:
    def __init__(self):
        self.markers = tuple(prefix + secrets.token_hex(16) for prefix in ("a-", "b-", "p-"))
        first, second, private = self.markers
        # Document GETs must carry "before". Only a successful JS comparison
        # should cause the following fetch, with the cookie after any write.
        self.cases = (
            ("/seed-1", None, first),
            ("/seed-2", None, second),
            ("/seed-private", None, private),
            ("/read-1", first, None),
            ("/read-2", second, None),
            ("/read-private", private, None),
            ("/retain-1", first, None),
            ("/retain-2", second, None),
            ("/fresh-private", None, None),
            ("/fresh-2", None, None),
            ("/survivor", first, None),
        )
        self.documents = self.verified = self.with_cookie = self.without_cookie = 0
        self.cookie_mismatches = 0
        self.first_cookie_mismatch = None

    def observe(self, path, cookies):
        require(self.verified < len(self.cases), "Extra request")
        route, before, write = self.cases[self.verified]
        receipt = self.documents != self.verified
        expected = (write or before) if receipt else before
        require(path == ("/verified" if receipt else "") + route, "Unexpected request sequence")
        if cookies != ([] if expected is None else [KEY + "=" + expected]):
            self.cookie_mismatches += 1
            if self.first_cookie_mismatch is None:
                # Most importantly distinguish absent data from data crossing
                # a profile boundary. Never log the cookie or its value.
                allowed = {KEY + "=" + value for value in self.markers}
                if not cookies:
                    observed = "absent"
                elif len(cookies) == 1 and cookies[0] in allowed:
                    observed = "other-fixture-profile"
                else:
                    observed = "unexpected-header"
                self.first_cookie_mismatch = (route, "receipt" if receipt else "document", observed)
            raise isolation.IsolationError("Unexpected cookie header")
        if cookies:
            self.with_cookie += 1
        else:
            self.without_cookie += 1
        if receipt:
            self.verified += 1
            return b""
        self.documents += 1
        return PAGE.replace("INPUT", json.dumps([KEY, before, write])).encode()

    def summary(self):
        return (f"documents={self.documents} verified={self.verified} "
                f"with_cookie={self.with_cookie} without_cookie={self.without_cookie} "
                f"cookie_mismatches={self.cookie_mismatches}")

    def verify(self, process):
        require(all(marker.encode() not in stream for marker in self.markers
                    for stream in (process.stdout, process.stderr)), "Storage marker in diagnostics")
        require(process.returncode == 0 and process.stdout.splitlines() == [NATIVE],
                "Native probe did not complete cleanly")
        require(self.cookie_mismatches == 0, "Unexpected cookie header")
        require((self.documents, self.verified, self.with_cookie, self.without_cookie)
                == (11, 11, 15, 7), "Missing storage evidence")


class HeaderReader:
    def __init__(self, stream):
        self.stream = stream
        self.last_line = b""

    def readline(self, limit):
        self.last_line = self.stream.readline(limit)
        return self.last_line


class Fixture(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *_):
        pass

    def log_error(self, _format, *args):
        # BaseHTTPRequestHandler catches request and response timeouts here.
        if len(args) == 1 and isinstance(args[0], TimeoutError):
            self.server.reject(self.io_phase)

    def handle(self):
        # A speculative socket can disappear before sending an HTTP request.
        # Peek without consuming data. Once a single byte is buffered, all
        # parsing, read and response errors are fatal, including a reset.
        try:
            first = self.rfile.peek(1)
        except TimeoutError:
            self.server.record("empty_timeout")
            return
        except (ConnectionAbortedError, ConnectionResetError):
            self.server.record("empty_reset")
            return
        except OSError:
            self.server.reject("initial_io")
            return
        if not first:
            self.server.record("empty_eof")
            return
        self.server.record("started")
        self.io_phase = "request_io"
        try:
            super().handle()
        except OSError:
            self.server.reject(self.io_phase)

    def parse_request(self):
        stream = self.rfile
        headers = HeaderReader(stream)
        self.rfile = headers
        try:
            parsed = super().parse_request()
        finally:
            self.rfile = stream
        if parsed and (not self.raw_requestline.endswith(b"\r\n") or headers.last_line != b"\r\n"):
            self.server.reject("incomplete_request")
            self.close_connection = True
            return False
        if not parsed or self.command != "GET":
            self.server.reject("method_or_parse")
        return parsed

    def do_GET(self):
        stage = "origin"
        try:
            with self.server.lock:
                require(self.headers.get_all("Host") == [f"127.0.0.1:{self.server.server_port}"],
                        "Unexpected fixture origin")
                stage = "profile_tree"
                self.server.check_tree(self.path)
                stage = "request_sequence"
                body = self.server.sequence.observe(self.path, self.headers.get_all("Cookie", []))
            status = 200 if body else 204
        except isolation.IsolationError:
            self.server.reject("unexpected_icon" if self.path == "/favicon.ico" else stage)
            body = b"<!doctype html><title>mismatch</title>"
            status = 409
        except OSError:
            self.server.reject(stage)
            return
        self.io_phase = "response_io"
        self.send_response(status)
        self.send_header("Cache-Control", "no-store")
        if body:
            self.send_header("Content-Security-Policy",
                             "default-src 'none'; script-src 'unsafe-inline'; connect-src 'self'; img-src data:")
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if body:
            self.wfile.write(body)
        self.server.record("answered")


class Site(ThreadingHTTPServer):
    # Drain late requests before deciding whether the run passed.
    daemon_threads = False

    def __init__(self, sandbox):
        super().__init__(("127.0.0.1", 0), Fixture)
        self.sandbox = sandbox
        self.root = None
        self.sequence = Sequence()
        self.lock = threading.Lock()
        self.failed = threading.Event()
        self.stage = "native"
        self.counts = dict(started=0, answered=0, empty_eof=0, empty_reset=0)

    def record(self, key):
        with self.lock:
            self.counts[key] = self.counts.get(key, 0) + 1

    def reject(self, reason):
        self.record(reason)
        self.failed.set()

    def handle_error(self, *_):
        self.reject("listener_error")

    def check_tree(self, path):
        self.sandbox.check(0)
        roots = list(self.sandbox.scratch.glob("rustriva-profiles-*"))
        require(len(roots) == 1 and roots[0].resolve() == roots[0], "Expected one test root")
        self.root = self.root or roots[0]
        require(self.root == roots[0], "Unexpected test root replacement")
        deleted = path.removeprefix("/verified") in ("/fresh-2", "/survivor")
        for name in ("first", "second", "private"):
            directory = self.root / name
            require(directory.resolve() == directory and directory.is_dir(), "Missing profile root")
            require((directory / "initial").is_file() == (name != "second" or not deleted),
                    "Wrong profile removed or private directory cleared")

    def verify(self, process):
        self.sequence.verify(process)
        self.stage = "listener"
        require(not self.failed.is_set(), "Unexpected request, profile state or fixture error")
        self.stage = "exchanges"
        require(self.counts["started"] == self.counts["answered"] == 22,
                "Missing, partial or extra HTTP exchange")
        self.stage = "profile_cleanup"
        self.sandbox.check(0)
        require(self.root and not os.path.lexists(self.root)
                and not any(self.sandbox.scratch.glob("rustriva-profiles-*")),
                "Test root survived shutdown")

    def failure_summary(self, process, outcome):
        return {"phase": self.stage, "outcome": outcome,
                "exit_code": process.returncode if process is not None else None,
                "documents": self.sequence.documents, "verified": self.sequence.verified,
                "cookie_mismatches": self.sequence.cookie_mismatches,
                "listener": {key: self.counts.get(key, 0) for key in COUNTERS}}


@contextmanager
def listener(sandbox):
    with Site(sandbox) as site:
        thread = threading.Thread(target=site.serve_forever, daemon=True)
        thread.start()
        try:
            yield site
        finally:
            site.shutdown()
            thread.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    executable = parser.parse_args().executable.resolve()
    require(sys.platform in ("win32", "darwin"), "Expected Windows or macOS")
    require(executable.is_file(), "Missing browser executable")
    with tempfile.TemporaryDirectory(prefix="rustriva-check-") as directory:
        root = Path(directory).resolve()
        sandbox = isolation.Sandbox(root)
        site = process = None
        try:
            with listener(sandbox) as site:
                process = subprocess.run(
                    [executable, "--check-profiles", str(site.server_port)],
                    env=sandbox.env, cwd=root, stdin=subprocess.DEVNULL, capture_output=True,
                    timeout=90, check=False,
                )
            site.verify(process)
        except Exception as error:
            if site is not None:
                outcome = "timeout" if isinstance(error, subprocess.TimeoutExpired) else "failed"
                print("Profile failure " + json.dumps(site.failure_summary(process, outcome), sort_keys=True),
                      file=sys.stderr)
            raise
        scope = "WebView2 temporary roots" if sys.platform == "win32" else "WebKit nonpersistent views only"
        print(f"{scope} {site.sequence.summary()}")
        print("Profile listener " + json.dumps(site.counts, sort_keys=True))
    print(PASS)


if __name__ == "__main__":
    try:
        main()
    except subprocess.TimeoutExpired:
        sys.exit("FAIL: profile check timed out")
    except isolation.IsolationError as error:
        sys.exit(f"FAIL: {error}")
    except Exception as error:
        sys.exit(f"FAIL: profile check error ({type(error).__name__})")
