"""Exercise the embedded MCP and a native webview on loopback. Python 3.10+."""

import argparse
import asyncio
from contextlib import asynccontextmanager, suppress
from http.client import HTTPConnection, HTTPException
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import itertools
import json
import os
from pathlib import Path
import secrets
import socket
import sys
import subprocess
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlsplit


VERSION = "2025-11-25"
TOOLS = {
    "list_tabs", "new_tab", "select_tab", "close_tab", "navigate", "back",
    "forward", "reload", "snapshot", "click", "fill", "list_workspaces",
    "create_workspace", "select_workspace",
}
VALUE = 'Synthetic "sample" + café & 42'
WORKSPACE = "Smoke workspace"
FORM = """
<form action="/result" method="get">
  <input type="text" name="sample" aria-label="Sample" placeholder="Sample">
  <button type="submit" aria-label="Submit">Submit</button>
</form>"""


class VerificationFailure(RuntimeError):
    """Only harness-controlled values can cross the diagnostics boundary."""


def require(condition, message):
    if not condition:
        raise VerificationFailure(message)


# Match the entire diagnostic. A prefix, a second line or foreign bytes never
# become evidence of a particular cause. Do not retain native output in reports.
STDERR_KINDS = {
    b"Rustriva: The agent data directory is still in use.": "agent_directory_busy",
    b"Rustriva: Cannot create isolated agent directory.": "agent_directory_create",
    b"Rustriva: The supervisor pipe failed.": "supervisor_pipe",
    b"Rustriva: Could not start the MCP runtime.": "mcp_runtime",
    b"Rustriva: MCP service stopped unexpectedly.": "mcp_service",
    b"Rustriva: MCP initialization failed.": "mcp_initialization",
    b"Rustriva: Could not bind the loopback MCP endpoint.": "mcp_bind",
    b"Rustriva: MCP server closed.": "mcp_closed",
    b"Rustriva: MCP accept failed.": "mcp_accept",
    b"Rustriva: Cannot start the platform WebView.": "webview_start",
    b"Rustriva: The native browser operation failed.": "native_operation",
}
STDERR_LIMIT = max(map(len, STDERR_KINDS)) + 2


def stderr_kind(data: bytes) -> str:
    if not data:
        return "empty"
    line = data.removesuffix(b"\r\n") if data.endswith(b"\r\n") else data.removesuffix(b"\n")
    return STDERR_KINDS.get(line, "unrecognized")


async def drain_stderr(reader) -> str:
    """Prevent pipe backpressure even for long, unterminated diagnostics."""
    data = b""
    while chunk := await reader.read(8192):
        if len(data) <= STDERR_LIMIT:
            data += chunk[:STDERR_LIMIT + 1 - len(data)]
    return stderr_kind(data)


class Server(ThreadingHTTPServer):
    daemon_threads = False
    failed = False

    def handle_error(self, *_):
        self.failed = True  # Never print the request or peer address.


class Fixture(BaseHTTPRequestHandler):
    timeout = 5
    versions = itertools.count(1)
    duplicates = 0
    change_route = threading.Event()
    returned = threading.Event()

    def log_message(self, *_):
        pass

    def handle(self):
        # A speculative WebView socket may close without an HTTP exchange.
        # From the first buffered byte onward, report handler errors.
        try:
            first = self.rfile.peek(1)
        except (ConnectionAbortedError, ConnectionResetError, TimeoutError):
            return
        if first:
            super().handle()

    def do_GET(self):
        url = urlsplit(self.path)
        if url.path == "/redirect-commit":
            self.send_response(302)
            self.send_header("Location", "/landing")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if url.path == "/landing":
            title = "Committed fixture"
            body = """<p>Active document</p>
            <button onclick="history.replaceState(null, '', '#retained')">Update</button>"""
        elif url.path == "/gone":
            title = "Gone fixture"
            body = "<p>Controlled response</p>" + " " * 1024
        elif url.path == "/route":
            title = "Route fixture"
            body = FORM + """
            <p>Original route</p><script>
            fetch("/await-change").then(() => {
                addEventListener("hashchange", () => {
                    history.replaceState(null, "", "/route");
                    fetch("/returned");
                }, {once: true});
                location.hash = "other";
            });
            </script>"""
        elif url.path == "/await-change":
            if not self.change_route.wait(timeout=20):
                self.send_error(408)
                return
            title, body = "Change", ""
        elif url.path == "/returned":
            self.returned.set()
            title, body = "Returned", ""
        elif url.path == "/duplicate":
            type(self).duplicates += 1
            title, body = f"Instance {type(self).duplicates}", "<p>Disposable instance</p>"
        elif url.path in ("/form", "/other"):
            title = "Sample form" if url.path == "/form" else "Other form"
            body = f"<p>Request {next(self.versions)}</p>{FORM}"
        elif url.path == "/result" and parse_qs(url.query) == {"sample": [VALUE]}:
            title, body = "Result", "<p>Exact value received</p>"
        else:
            self.send_error(404)
            return
        data = f'<!doctype html><meta charset="utf-8"><title>{title}</title>{body}'.encode()
        self.send_response(410 if url.path == "/gone" else 200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class Rejected(Exception):
    """Keep arbitrary tool output out of diagnostics."""


class Client:
    def __init__(self, process):
        self.process = process
        self.ids = itertools.count(1)
        self.stage = "startup"

    async def send(self, **fields):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **fields}).encode() + b"\n")
        await self.process.stdin.drain()

    async def request(self, method, **params):
        request_id = next(self.ids)
        await self.send(id=request_id, method=method, params=params)
        while True:
            try:
                raw = await asyncio.wait_for(self.process.stdout.readline(), 20)
            except asyncio.TimeoutError:
                step = params.get("name", method)
                raise RuntimeError(f"Timed out waiting for {step}") from None
            require(raw, f"Browser exited during {method}")
            reply = json.loads(raw)
            require(reply.get("jsonrpc") == "2.0", "Malformed JSON-RPC response")
            if "method" in reply and "id" not in reply:
                continue
            require(reply.get("id") == request_id, "Unexpected JSON-RPC response ID")
            require("error" not in reply, f"JSON-RPC error during {method}")
            return reply["result"]

    async def initialize(self):
        self.stage = "initialize"
        result = await self.request(
            "initialize", protocolVersion=VERSION, capabilities={},
            clientInfo={"name": "rustriva-smoke", "version": "1"},
        )
        require(result["protocolVersion"] == VERSION, "Wrong MCP version")
        self.stage = "discovery"
        await self.send(method="notifications/initialized")
        listing = await self.request("tools/list")
        names = [tool["name"] for tool in listing["tools"]]
        expected = {f"browser_{name}" for name in TOOLS}
        require(len(names) == len(expected) and set(names) == expected, "Unexpected browser tool list")

    async def call(self, tool, **args):
        result = await self.request("tools/call", name=f"browser_{tool}", arguments=args)
        if result.get("isError"):
            raise Rejected(tool)
        value = result.get("structuredContent")
        if value is None:
            value = json.loads(result["content"][0]["text"])
        if isinstance(value, dict) and value.get("ok") is False:
            raise Rejected(tool)
        return value

    async def denied(self, tool, **args):
        try:
            await self.call(tool, **args)
        except Rejected:
            return
        raise RuntimeError(f"Unexpectedly permitted {tool}")

    async def page(self, title, marker, *, previous=None):
        # A navigation acknowledgement can precede DOM readiness on either OS.
        deadline = asyncio.get_running_loop().time() + 15
        while asyncio.get_running_loop().time() < deadline:
            try:
                view = await self.call("snapshot")
            except Rejected:
                pass
            else:
                if (view.get("ok") and view["title"] == title
                        and marker in view["text"] and view["text"] != previous):
                    return view
            await asyncio.sleep(0.1)
        raise RuntimeError(f"Expected page did not become ready: {title}")

    async def inventory(self, kind):
        result = await self.call(f"list_{kind}")
        items = {item["id"]: item for item in result[kind]}
        require(len(items) == len(result[kind]), f"Duplicate IDs in {kind}")
        require(result["active"] in items, f"Missing active item in {kind}")
        return result["active"], items


class HttpClient(Client):
    """Use a fresh, stateless loopback request for each MCP message."""

    def __init__(self, process, port, token):
        super().__init__(process)
        self.port = port
        self.token = token

    def post(self, message, *, authenticated=True, origin=False):
        conn = HTTPConnection("127.0.0.1", self.port, timeout=15)
        headers = {"Accept": "application/json, text/event-stream",
                   "Content-Type": "application/json", "MCP-Protocol-Version": VERSION}
        if authenticated:
            headers["Authorization"] = "Bearer " + self.token
        if origin:
            headers["Origin"] = "http://127.0.0.1"
        try:
            conn.request("POST", "/mcp", json.dumps({"jsonrpc": "2.0", **message}), headers)
            response = conn.getresponse()
            body = response.read()
            require(self.token.encode() not in body, "HTTP response disclosed a token")
            return response.status, body
        finally:
            conn.close()

    async def initialize(self):
        self.stage = "missing_token"
        message = {"id": 0, "method": "tools/list", "params": {}}
        for _ in range(80):
            require(self.process.returncode is None, "HTTP browser exited before initialization")
            try:
                status, _ = await asyncio.to_thread(self.post, message, authenticated=False)
            except ConnectionRefusedError:
                await asyncio.sleep(0.1)
                continue
            require(status == 401, "HTTP accepted missing credentials")
            break
        else:
            raise RuntimeError("HTTP listener did not start")
        self.stage = "origin_denial"
        status, _ = await asyncio.to_thread(self.post, message, origin=True)
        require(status == 403, "HTTP accepted a browser Origin")
        await super().initialize()

    async def send(self, **fields):
        status, _ = await asyncio.to_thread(self.post, fields)
        require(status == 202, "HTTP notification failed")

    async def request(self, method, **params):
        sequence = next(self.ids)
        status, body = await asyncio.to_thread(
            self.post, {"id": sequence, "method": method, "params": params})
        require(status == 200, "HTTP request failed")
        response = json.loads(body)
        require(response.get("jsonrpc") == "2.0" and response.get("id") == sequence
                and "result" in response and "error" not in response, "Invalid HTTP response")
        return response["result"]


def environment(scratch):
    # Never forward a real home, credentials or WebView overrides to a probe.
    system = ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "PROGRAMDATA", "PROGRAMFILES",
              "PROGRAMFILES(X86)", "PROGRAMW6432", "COMSPEC")
    env = {k: os.environ[k] for k in system if k in os.environ}
    env.update(HOME=scratch, USERPROFILE=scratch, CFFIXED_USER_HOME=scratch,
               LOCALAPPDATA=scratch, APPDATA=scratch, TEMP=scratch, TMP=scratch,
               TMPDIR=scratch + os.sep)
    return env


class BrowserFailure(VerificationFailure):
    """MCP diagnostic from a single process."""


def failure_kind(error):
    if isinstance(error, (asyncio.TimeoutError, TimeoutError)):
        return "timeout"
    if isinstance(error, Rejected):
        return "tool_rejected"
    if isinstance(error, (OSError, HTTPException)):
        return "transport"
    return "validation"


def kill(process):
    if process.returncode is None:
        with suppress(ProcessLookupError):
            process.kill()


async def finish(process, drain):
    start = time.perf_counter_ns()
    reason = None
    try:
        process.stdin.close()
    except OSError:
        reason = "stdin_close"
    try:
        status = await asyncio.wait_for(process.wait(), 10)
    except (OSError, asyncio.TimeoutError):
        kill(process)
        with suppress(OSError, asyncio.TimeoutError):
            await asyncio.wait_for(process.wait(), 5)
        status = process.returncode
        reason = "shutdown_failure"
    elapsed = (time.perf_counter_ns() - start) // 1_000_000
    try:
        kind = await asyncio.wait_for(drain, 3)
    except (OSError, RuntimeError, ValueError, asyncio.TimeoutError):
        kind = "unavailable"
        reason = reason or "stderr_failure"
    return status, elapsed, kind, reason


@asynccontextmanager
async def browser(executable, origin, *, scratch, http=False, fresh=False):
    args = ["--mcp"]
    env = environment(scratch)
    label = f"MCP transport={'http' if http else 'stdio'} session={'fresh' if fresh else 'main'}"
    try:
        if http:
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]
            token = secrets.token_urlsafe(48)
            env["RUSTRIVA_MCP_TOKEN"] = token
            args = ["--mcp-http", str(port), "--exit-on-stdin-close"]
        process = await asyncio.create_subprocess_exec(
            str(executable), "--hidden", *args, "--allow-origin", origin, env=env,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE, limit=2**20,
        )
    except OSError:
        raise BrowserFailure(f"{label} stage=launch exit_code=unknown stderr=unavailable") from None
    drain = asyncio.create_task(drain_stderr(process.stderr))
    client = HttpClient(process, port, token) if http else Client(process)
    reason = None
    cancellation = None
    try:
        await client.initialize()
        client.stage = "exercise"
        yield client
        client.stage = "shutdown"
    except asyncio.CancelledError as error:
        cancellation = error
    except Exception as error:
        reason = failure_kind(error)
    finally:
        # A session deadline can fire while waiting on EOF. Keep the bounded
        # reaper and stderr reader alive through cancellation.
        cleanup = asyncio.create_task(finish(process, drain))
        try:
            status, elapsed, kind, failure = await asyncio.shield(cleanup)
        except asyncio.CancelledError as error:
            cancellation = error
            kill(process)
            status, elapsed, kind, failure = await cleanup
        reason = "cancelled" if cancellation else reason or failure
        if status != 0 or reason:
            code = status if type(status) is int else "unknown"
            detail = (f"{label} stage={client.stage} exit_code={code} stderr={kind} "
                      f"shutdown_ms={elapsed} reason={reason or 'nonzero_exit'}")
            if cancellation:
                print(detail, file=sys.stderr)
                raise cancellation
            raise BrowserFailure(detail) from None


def control(page, name, role):
    matches = [item["index"] for item in page["controls"]
               if item["name"] == name and item["role"] == role]
    require(len(matches) == 1, f"Expected exactly one {name} control")
    return matches[0]


async def require_address(client, expected):
    deadline = asyncio.get_running_loop().time() + 6
    while asyncio.get_running_loop().time() < deadline:
        active, tabs = await client.inventory("tabs")
        if tabs[active]["address"] == expected:
            return
        await asyncio.sleep(0.1)
    raise RuntimeError("The active tab never reported the committed URL")


async def exercise_page(client, origin):
    client.stage = "redirect"
    await client.call("navigate", url=origin + "/redirect-commit")
    landing = await client.page("Committed fixture", "Active document")
    await require_address(client, origin + "/landing")
    await client.call("click", index=control(landing, "Update", "button"))
    await require_address(client, origin + "/landing#retained")
    await client.call("navigate", url=origin + "/gone")
    await client.page("Gone fixture", "Controlled response")
    await require_address(client, origin + "/gone")
    print("PASS: committed redirect, same-document URL readback and HTTP 410 document")

    # The original document, address, node, label and position all survive this
    # route change. A control observed before it must still be retired.
    client.stage = "route"
    await client.call("navigate", url=origin + "/route")
    first = await client.page("Route fixture", "Original route")
    Fixture.change_route.set()
    require(await asyncio.to_thread(Fixture.returned.wait, 10), "Page did not return to route")
    await client.denied("fill", index=control(first, "Sample", "textbox"), text="stale")
    current = await client.page("Route fixture", "Original route")
    await client.call("fill", index=control(current, "Sample", "textbox"), text="fresh")
    print("PASS: stale control rejected after a page-initiated same-document round trip")
    client.stage = "form"
    await client.call("navigate", url=origin + "/form")
    form = await client.page("Sample form", "Request ")
    await client.call("reload")
    fresh = await client.page("Sample form", "Request ", previous=form["text"])
    stale = control(fresh, "Submit", "button")

    # The next document has identical controls. The previous index grants no access.
    await client.call("navigate", url=origin + "/other")
    await client.denied("click", index=stale)
    other = await client.page("Other form", "Request ")
    # A new snapshot at identical control positions must not reauthorize a stale index.
    await client.denied("click", index=stale)
    other = await client.page("Other form", "Request ")
    old_input = control(other, "Sample", "textbox")
    current = await client.page("Other form", "Request ")
    require(old_input != control(current, "Sample", "textbox"), "Control index was reused")
    await client.denied("fill", index=old_input, text="stale")
    other = await client.page("Other form", "Request ")
    await client.call("fill", index=control(other, "Sample", "textbox"), text=VALUE)
    other = await client.page("Other form", "Request ")
    require(VALUE not in other["text"], "Snapshot exposed the input value")
    await client.call("click", index=control(other, "Submit", "button"))
    await client.page("Result", "Exact value received")
    await client.call("back")
    await client.page("Other form", "Request ")
    await client.call("forward")
    await client.page("Result", "Exact value received")
    await client.denied("navigate", url="file:///rustriva-smoke-unavailable")
    await client.denied("navigate", url=origin.replace("127.0.0.1", "localhost") + "/form")
    await client.page("Result", "Exact value received")


async def smoke(executable, origin, *, scratch, http=False):
    Fixture.change_route.clear()
    Fixture.returned.clear()
    async with browser(executable, origin, scratch=scratch, http=http) as client:
        client.stage = "tabs"
        home, workspaces = await client.inventory("workspaces")
        original, tabs = await client.inventory("tabs")
        await client.call("new_tab")
        new, opened = await client.inventory("tabs")
        require(new not in tabs and opened.keys() == tabs.keys() | {new}, "New tab failed")
        await client.call("select_tab", id=original)
        require((await client.inventory("tabs"))[0] == original, "Tab selection failed")
        await client.call("select_tab", id=new)
        await exercise_page(client, origin)

        client.stage = "workspace"
        await client.call("navigate", url=origin + "/form")
        before_switch = await client.page("Sample form", "Request ")
        stale_input = control(before_switch, "Sample", "textbox")
        await client.call("create_workspace", name=WORKSPACE)
        _, created = await client.inventory("workspaces")
        added = created.keys() - workspaces.keys()
        require(len(added) == 1 and workspaces.keys() <= created.keys(), "Workspace creation failed")
        target = added.pop()
        require(created[target]["name"] == WORKSPACE, "Workspace name mismatch")
        await client.call("select_workspace", id=target)
        require((await client.inventory("workspaces"))[0] == target, "Workspace switch failed")
        selected, isolated = await client.inventory("tabs")
        require(opened.keys().isdisjoint(isolated), "Foreign tabs visible")
        await client.denied("select_tab", id=new)
        await client.denied("close_tab", id=new)
        require((await client.inventory("tabs"))[0] == selected, "Foreign operation changed selection")
        await client.call("navigate", url=origin + "/form")
        duplicate = await client.page("Sample form", "Request ")
        require(duplicate["text"] != before_switch["text"], "Duplicate tab shared a document")
        await client.call("select_workspace", id=home)
        current = await client.page("Sample form", "Request ")
        require(current["text"] == before_switch["text"], "Switch reloaded the original page")
        await client.denied("fill", index=stale_input, text="stale")
        active, restored = await client.inventory("tabs")
        require(active == new and restored.keys() == opened.keys(), "Tab restoration failed")
        await client.call("close_tab", id=new)
        active, remaining = await client.inventory("tabs")
        require(active == original and remaining.keys() == tabs.keys(), "Tab closure failed")

    # A new MCP process must not restore the synthetic workspace.
    async with browser(executable, origin, scratch=scratch, http=http, fresh=True) as client:
        client.stage = "fresh_state"
        _, items = await client.inventory("workspaces")
        require(all(item["name"] != WORKSPACE for item in items.values()), "MCP state persisted")


class Parser(argparse.ArgumentParser):
    def error(self, message):
        super().error("Invalid arguments. See --help.")


def main():
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("executable", type=Path, help="Path to the native Rustriva executable")
    args = parser.parse_args()
    require(args.executable.is_file(), "Missing browser executable")
    with (tempfile.TemporaryDirectory(prefix="rustriva-smoke-") as scratch,
          Server(("127.0.0.1", 0), Fixture) as server):
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            origin = f"http://127.0.0.1:{server.server_port}"
            executable = args.executable.resolve()
            check = subprocess.run(
                [str(executable), "--check-engine", str(server.server_port)], timeout=50,
                stdin=subprocess.DEVNULL, capture_output=True, env=environment(scratch),
            )
            require(check.returncode == 0 and b"PASS: two live views" in check.stdout,
                    f"Native workspace check exit_code={check.returncode} stderr={stderr_kind(check.stderr)}")
            require(Fixture.duplicates == 2, "Unexpected navigation during restore")
            print("PASS: duplicate documents, delayed callback, ordered IDs and lazy restore")
            asyncio.run(asyncio.wait_for(smoke(executable, origin, scratch=scratch), 120))
            asyncio.run(asyncio.wait_for(smoke(executable, origin, scratch=scratch, http=True), 120))
            print("PASS: authenticated HTTP MCP, missing token, browser Origin and supervised EOF")
        except VerificationFailure as error:
            # A locked disposable file can also break outer directory cleanup.
            # Preserve the original diagnostic before leaving that scope.
            print(f"FAIL: {error}", file=sys.stderr)
            raise SystemExit(1) from None
        finally:
            server.shutdown()
            thread.join(timeout=3)
    require(not server.failed, "Fixture request failed")
    print("PASS: stdio MCP, tabs, workspaces, DOM, history, rejected targets and fresh session")


if __name__ == "__main__":
    try:
        main()
    except (asyncio.TimeoutError, subprocess.TimeoutExpired):
        sys.exit("FAIL: browser smoke test timed out")
    except VerificationFailure as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, RuntimeError, ValueError, LookupError, TypeError, AttributeError) as error:
        sys.exit(f"FAIL: browser transport or response error ({type(error).__name__})")
