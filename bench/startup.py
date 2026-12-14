"""Time a fresh hidden Rustriva MCP session and a local DOM interaction."""

import asyncio
from contextlib import contextmanager, suppress
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import math
import os
from pathlib import Path
import platform
import runpy
import statistics
import sys
import tempfile
import threading
import time


# Share the smoke test's stdio framing, handshake and tool result handling.
SMOKE = runpy.run_path(str(Path(__file__).resolve().parents[1] / "tools/smoke-browser.py"))
Client, Rejected = SMOKE["Client"], SMOKE["Rejected"]
RUNS = 30
PROBE_MS = 20
DEADLINE = 15
PAGE = b"""<!doctype html><meta charset=utf-8><title>PERF 42</title>
<link rel=icon href="data:,">
<button onclick="this.textContent='Done 42'">Start 42</button>"""


class Fixture(BaseHTTPRequestHandler):
    timeout = 2

    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path != "/probe" or self.headers.get("Host") != self.server.authority:
            self.send_error(404)
            return
        self.serve(PAGE)

    def serve(self, body):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        self.server.served += 1


class Server(ThreadingHTTPServer):
    daemon_threads = False  # Join request handlers before checking the count.
    served = 0
    failed = False

    def handle_error(self, *_):
        self.failed = True  # Never log a traceback or request details.


@contextmanager
def fixture(handler=Fixture):
    with Server(("127.0.0.1", 0), handler) as server:
        server.authority = f"127.0.0.1:{server.server_port}"
        thread = threading.Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


@contextmanager
def temporary_profile():
    directory = tempfile.TemporaryDirectory(prefix="rustriva-perf-")
    try:
        yield directory.name
    finally:
        # A forced exit can leave WebView2 handles open briefly.
        for attempt in range(41):
            try:
                directory.cleanup()
                break
            except OSError:
                if attempt == 40:
                    raise
                time.sleep(0.1)


async def button(client, label, title="PERF 42"):
    """Probe immediately, then target one request per polling period."""
    while True:
        tick = time.perf_counter_ns()
        try:
            view = await client.call("snapshot")
        except Rejected:
            pass  # The WebView can still be on its initial blank document.
        else:
            if (view.get("ok") is True and view["title"] == title
                    and view["text"] == label and len(view["controls"]) == 1):
                return SMOKE["control"](view, label, "button")
        elapsed = (time.perf_counter_ns() - tick) / 1e9
        await asyncio.sleep(max(0, PROBE_MS / 1000 - elapsed))


async def exercise(client, url, mark):
    await client.initialize()
    mark("mcp_discovered")
    tab, tabs = await client.inventory("tabs")
    if len(tabs) != 1 or tabs[tab]["address"] is not None:
        raise RuntimeError("Expected one blank tab")
    mark("first_command")
    mark("navigate_request")
    if (await client.call("navigate", url=url))["active"] != tab:
        raise RuntimeError("Unexpected navigation target")
    mark("navigate_ack")
    index = await button(client, "Start 42")
    mark("document_seen")
    if (await client.call("click", index=index)).get("ok") is not True:
        raise RuntimeError("Click failed")
    mark("click_ack")
    await button(client, "Done 42")
    mark("dom_echo")
    active, final = await client.inventory("tabs")
    if active != tab or len(final) != 1 or final[tab]["address"] != url:
        raise RuntimeError("Unexpected final tab")


async def launch(executable, origin, scratch, markers, errors):
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR") if key in os.environ}
    env.update(TEMP=scratch, TMP=scratch, TMPDIR=scratch)

    def mark(name):
        markers[name] = time.perf_counter_ns() - start

    markers["launch_request"] = 0
    start = time.perf_counter_ns()
    child = await asyncio.create_subprocess_exec(
        str(executable), "--hidden", "--mcp", "--allow-origin", origin,
        cwd=scratch, env=env, stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL, limit=2**20,
    )
    mark("launched")
    try:
        async with asyncio.timeout(DEADLINE - markers["launched"] / 1e9):
            await exercise(Client(child), origin + "/probe", mark)
    except TimeoutError:
        errors.append("interaction_timeout")
    except (OSError, RuntimeError, ValueError, LookupError, TypeError, AttributeError, Rejected):
        errors.append("invalid_interaction")
    finally:
        try:
            child.stdin.close()
        except OSError:
            errors.append("stdin_close_failed")
        try:
            status = await asyncio.wait_for(child.wait(), 10)
        except TimeoutError:
            errors.append("exit_timeout")
            if child.returncode is None:
                with suppress(ProcessLookupError):
                    child.kill()
            status = await asyncio.wait_for(child.wait(), 5)
        mark("exited")
        if status != 0:
            errors.append("nonzero_exit")


async def replay(executable):
    markers, errors = {}, []
    row = {"markers_ns": markers, "errors": errors}
    try:
        with temporary_profile() as scratch:
            with fixture() as server:
                await launch(executable, "http://" + server.authority, scratch, markers, errors)
            row["documents"] = server.served
            if server.failed or server.served != 1:
                errors.append("fixture_failed")
    except (OSError, RuntimeError):
        errors.append("setup_launch_or_cleanup_failed")
    return row


def summary(rows):
    result = {}
    for name in ("launched", "mcp_discovered", "first_command", "document_seen", "dom_echo"):
        data = sorted(row["markers_ns"][name] / 1e6 for row in rows)
        q1, _, q3 = statistics.quantiles(data, n=4, method="inclusive")
        result[name] = {
            "median": round(statistics.median(data), 3),
            "p95": round(data[math.ceil(0.95 * len(data)) - 1], 3),
            "iqr": round(q3 - q1, 3),
        }
    return result


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


async def measure(executable):
    clock = time.get_clock_info("perf_counter")
    if not clock.monotonic:
        raise RuntimeError("Expected a monotonic clock")
    report = {
        "fixture": "hidden-mcp-click-v1", "fixture_bytes": len(PAGE),
        "fixture_sha256": hashlib.sha256(PAGE).hexdigest(),
        "binary_sha256": digest(executable), "platform": sys.platform,
        "machine": platform.machine(),
        "os_version": sys.getwindowsversion().build if sys.platform == "win32" else platform.release(),
        "python": list(sys.version_info[:3]), "clock": "perf_counter_ns",
        "clock_resolution_ns": round(clock.resolution * 1e9), "probe_period_ms": PROBE_MS,
        "os_trace": "not_collected", "browser_comparison": "blocked",
        "requested": RUNS, "warmup": await replay(executable), "samples": [],
    }
    if report["warmup"]["errors"]:
        return report
    for _ in range(RUNS):
        row = await replay(executable)
        report["samples"].append(row)
        if row["errors"]:
            return report
    if digest(executable) != report["binary_sha256"]:
        report["error"] = "binary_changed"
    else:
        report["summary_ms"] = summary(report["samples"])
    return report


def main(args):
    if len(args) != 1 or sys.version_info < (3, 11) or sys.platform not in ("win32", "darwin"):
        print("Usage: Python 3.11+ bench/startup.py RUSTRIVA_EXECUTABLE (Windows or macOS)",
              file=sys.stderr)
        return 2
    try:
        report = asyncio.run(measure(Path(args[0]).resolve(strict=True)))
    except (OSError, ValueError, RuntimeError):
        print("Cannot verify the browser executable or run the benchmark.", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2))
    return 0 if "summary_ms" in report else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
