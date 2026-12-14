"""Exercise the embedded MCP and a native webview on loopback. Python 3.10+."""

import argparse
import asyncio
from contextlib import asynccontextmanager
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import itertools
import json
import os
from pathlib import Path
import secrets
import socket
import sys
import subprocess
import threading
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


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


class Fixture(BaseHTTPRequestHandler):
    versions = itertools.count(1)
    duplicates = 0
    change_route = threading.Event()
    returned = threading.Event()

    def log_message(self, *_):
        pass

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
        result = await self.request(
            "initialize", protocolVersion=VERSION, capabilities={},
            clientInfo={"name": "rustriva-smoke", "version": "1"},
        )
        require(result["protocolVersion"] == VERSION, "Wrong MCP version")
        await self.send(method="notifications/initialized")
        listing = await self.request("tools/list")
        names = {tool["name"] for tool in listing["tools"]}
        require({f"browser_{name}" for name in TOOLS} <= names, "Missing browser tools")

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


@asynccontextmanager
async def browser(executable, origin, *, http=False):
    args = ["--mcp"]
    environment = os.environ.copy()
    environment.pop("RUSTRIVA_MCP_TOKEN", None)
    if http:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        token = secrets.token_urlsafe(48)
        environment["RUSTRIVA_MCP_TOKEN"] = token
        args = ["--mcp-http", str(port), "--exit-on-stdin-close"]
    process = await asyncio.create_subprocess_exec(
        str(executable), "--hidden", *args, "--allow-origin", origin, env=environment,
        stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.DEVNULL, limit=2**20,
    )
    try:
        client = HttpClient(process, port, token) if http else Client(process)
        await client.initialize()
        yield client
    finally:
        process.stdin.close()
        try:
            status = await asyncio.wait_for(process.wait(), 10)
        except asyncio.TimeoutError:
            if process.returncode is None:
                process.kill()
            await asyncio.wait_for(process.wait(), 5)
            raise RuntimeError("Browser did not exit on stdin EOF") from None
    require(status == 0, "Browser returned a nonzero exit status")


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
    await client.call("navigate", url=origin + "/route")
    first = await client.page("Route fixture", "Original route")
    Fixture.change_route.set()
    require(await asyncio.to_thread(Fixture.returned.wait, 10), "Page did not return to route")
    await client.denied("fill", index=control(first, "Sample", "textbox"), text="stale")
    current = await client.page("Route fixture", "Original route")
    await client.call("fill", index=control(current, "Sample", "textbox"), text="fresh")
    print("PASS: stale control rejected after a page-initiated same-document round trip")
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


async def smoke(executable, origin, *, http=False):
    Fixture.change_route.clear()
    Fixture.returned.clear()
    async with browser(executable, origin, http=http) as client:
        home, workspaces = await client.inventory("workspaces")
        original, tabs = await client.inventory("tabs")
        await client.call("new_tab")
        new, opened = await client.inventory("tabs")
        require(new not in tabs and opened.keys() == tabs.keys() | {new}, "New tab failed")
        await client.call("select_tab", id=original)
        require((await client.inventory("tabs"))[0] == original, "Tab selection failed")
        await client.call("select_tab", id=new)
        await exercise_page(client, origin)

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
    async with browser(executable, origin, http=http) as client:
        _, items = await client.inventory("workspaces")
        require(all(item["name"] != WORKSPACE for item in items.values()), "MCP state persisted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="Path to the native Rustriva executable")
    args = parser.parse_args()
    require(args.executable.is_file(), "Missing browser executable")
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            origin = f"http://127.0.0.1:{server.server_port}"
            executable = args.executable.resolve()
            check = subprocess.run(
                [str(executable), "--check-engine", str(server.server_port)], timeout=50,
                stdin=subprocess.DEVNULL, capture_output=True,
            )
            require(check.returncode == 0 and b"PASS: two live views" in check.stdout,
                    f"Native workspace check failed with exit {check.returncode}")
            require(Fixture.duplicates == 2, "Unexpected navigation during restore")
            print("PASS: duplicate documents, delayed callback, ordered IDs and lazy restore")
            asyncio.run(asyncio.wait_for(smoke(executable, origin), 120))
            asyncio.run(asyncio.wait_for(smoke(executable, origin, http=True), 120))
            print("PASS: authenticated HTTP MCP, missing token, browser Origin and supervised EOF")
        finally:
            server.shutdown()
            thread.join(timeout=3)
    print("PASS: stdio MCP, tabs, workspaces, DOM, history, rejected targets and fresh session")


if __name__ == "__main__":
    try:
        main()
    except (asyncio.TimeoutError, subprocess.TimeoutExpired):
        sys.exit("FAIL: browser smoke test timed out")
    except Rejected as error:
        sys.exit(f"FAIL: browser rejected {error}")
    except RuntimeError as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, ValueError, KeyError, TypeError, IndexError, AttributeError) as error:
        sys.exit(f"FAIL: browser transport or response error ({type(error).__name__})")
