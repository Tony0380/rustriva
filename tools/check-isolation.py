"""Check simultaneous disposable Rustriva sessions on Windows or macOS. Python 3.10+."""

import argparse
import asyncio
from contextlib import asynccontextmanager, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import secrets
import sys
import tempfile
import threading


spec = importlib.util.spec_from_file_location("smoke", Path(__file__).with_name("smoke-browser.py"))
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class IsolationError(Exception):
    """Only fixed test diagnostics may reach the console."""


def require(condition, message):
    if not condition:
        raise IsolationError(message)


# No value appears in a URL, title, visible text, workspace name or diagnostic.
A, B = (prefix + secrets.token_hex(16) for prefix in ("a-", "b-"))
WORKSPACE = "Isolated workspace"
CASES = {
    "/seed-a": (None, A),
    "/seed-b": (None, B),
    "/read-a": (A, None),
    "/read-b": (B, None),
    "/resume": (B, None),
    "/survivor": (A, None),
    "/fresh": (None, None),
}
PAGE = """
<!doctype html><meta charset="utf-8"><title>CASE</title>
<p id="result"></p>
<button onclick="window.open('/popup', '_blank'); this.textContent='Attempted'">Popup</button>
<button onclick="location.assign('BLOCKED/page'); this.textContent='Requested'">Navigate</button>
<script>
const [expected, write, headerOK] = INPUT;
const key = 'rustriva_probe';
function matches(value) {
    return localStorage.getItem(key) === value &&
        document.cookie === (value === null ? '' : key + '=' + value);
}
let ok = false;
try {
    if (headerOK && matches(expected)) {
        if (write !== null) {
            localStorage.setItem(key, write);
            document.cookie = key + '=' + write + '; Path=/; SameSite=Lax';
        }
        ok = matches(write ?? expected);
    }
} finally {
    document.getElementById('result').textContent = ok ? 'Checked successfully' : 'Checked mismatch';
}
</script>
"""


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        cookie = self.headers.get("Cookie", "")
        if self.server.blocked is None and self.path == "/page":
            # A native navigation veto can happen after the request starts.
            # A successful document would execute this distinct callback.
            self.server.page_request.set()
            if cookie == "rustriva_probe=" + B:
                self.server.page_cookie.set()
            elif cookie:
                self.server.violation.set()
            body = b'<!doctype html><title>Excluded</title><script>fetch("/committed")</script>'
        elif self.server.blocked and self.path in CASES:
            expected, write = CASES[self.path]
            wanted = "" if expected is None else "rustriva_probe=" + expected
            inputs = json.dumps([expected, write, cookie == wanted])
            body = (PAGE.replace("CASE", self.path).replace("BLOCKED", self.server.blocked)
                    .replace("INPUT", inputs).encode())
        else:
            if self.server.blocked is None or self.path in ("/popup", "/direct", "/committed"):
                self.server.violation.set()
            self.send_response(204)
            self.end_headers()
            return
        try:
            self.send_page(body)
        except ConnectionError:
            if self.server.blocked is not None:
                raise

    def send_page(self, body):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Site(ThreadingHTTPServer):
    def handle_error(self, *_):
        # Never print a request or a traceback, even on a fixture failure.
        self.violation.set()


@contextmanager
def site(blocked=None):
    with Site(("127.0.0.1", 0), Fixture) as server:
        server.blocked = blocked
        server.origin = f"http://127.0.0.1:{server.server_port}"
        server.violation = threading.Event()
        server.page_request = threading.Event()
        server.page_cookie = threading.Event()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()
        require(not server.violation.is_set(), "Unexpected popup, denied request or fixture error")


class Client(smoke.Client):
    async def request(self, method, **params):
        reply = await super().request(method, **params)
        encoded = json.dumps(reply)
        require(A not in encoded and B not in encoded, "Storage marker in MCP result")
        return reply


class Sandbox:
    def __init__(self, root):
        # All three processes share the same roots. Giving each one its own
        # home could conceal an accidental fallback to the regular profile.
        home = root / "home"
        local = home / "AppData/Local"
        roaming = home / "AppData/Roaming"
        support = home / "Library/Application Support"
        self.scratch = root / "tmp"
        for path in (local, roaming, support, self.scratch):
            path.mkdir(parents=True)
        self.regular = (local if sys.platform == "win32" else support) / "Rustriva"
        # Do not forward CI credentials, browser overrides or a real home.
        system = {"SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "PROGRAMDATA", "PROGRAMFILES",
                  "PROGRAMFILES(X86)", "PROGRAMW6432", "COMSPEC"}
        self.env = {k: v for k, v in os.environ.items() if k.upper() in system}
        self.env.update(HOME=str(home), USERPROFILE=str(home), CFFIXED_USER_HOME=str(home),
                        LOCALAPPDATA=str(local), APPDATA=str(roaming), TEMP=str(self.scratch),
                        TMP=str(self.scratch), TMPDIR=str(self.scratch) + os.sep)

    def check(self, count):
        require(not os.path.lexists(self.regular), "Regular profile directory created")
        dirs = {p for p in self.scratch.iterdir() if p.name.startswith("rustriva-agent-")}
        require(len(dirs) == count and all(not p.is_symlink() and p.is_dir() for p in dirs),
                "Unexpected number of disposable profiles")
        return dirs

    @asynccontextmanager
    async def browser(self, executable, origin, *, active=0):
        before = self.check(active)
        process = await asyncio.create_subprocess_exec(
            str(executable), "--hidden", "--mcp", "--allow-origin", origin,
            cwd=self.scratch.parent, env=self.env, limit=2**20,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )
        errors = asyncio.create_task(process.stderr.read())
        try:
            client = Client(process)
            await client.initialize()
            require(before < self.check(active + 1), "Live profile replaced")
            yield client
        finally:
            process.stdin.close()
            try:
                status = await asyncio.wait_for(process.wait(), 10)
            except asyncio.TimeoutError:
                if process.returncode is None:
                    process.kill()
                await asyncio.wait_for(process.wait(), 5)
                raise IsolationError("Browser did not exit on stdin EOF") from None
            stderr = await asyncio.wait_for(errors, 5)
            require(A.encode() not in stderr and B.encode() not in stderr,
                    "Storage marker in browser diagnostics")
            require(status == 0, "Browser returned a nonzero exit status")
        require(self.check(active) == before, "Wrong profile removed on close")


async def visit(client, origin, path):
    await client.call("navigate", url=origin + path)
    page = await client.page(path, "Checked")
    require("Checked successfully" in page["text"], "Unexpected cookie or local storage state")


async def clean_start(client):
    _, spaces = await client.inventory("workspaces")
    selected, tabs = await client.inventory("tabs")
    require(len(spaces) == len(tabs) == 1 and tabs[selected]["address"] is None
            and all(item["name"] != WORKSPACE for item in spaces.values()),
            "Expected one empty workspace")
    await client.denied("snapshot")
    return spaces, tabs


async def exercise(executable, sandbox, site):
    origin = site.origin
    async with sandbox.browser(executable, origin) as first:
        await clean_start(first)
        await first.call("create_workspace", name=WORKSPACE)
        workspace, created = await first.inventory("workspaces")
        require(len(created) == 2 and created[workspace]["name"] == WORKSPACE,
                "Missing test workspace")
        tab, _ = await first.inventory("tabs")
        await visit(first, origin, "/seed-a")
        async with sandbox.browser(executable, origin, active=1) as second:
            spaces, tabs = await clean_start(second)
            require(workspace not in spaces and tab not in tabs, "Foreign ID is locally valid")
            await second.denied("select_workspace", id=workspace)
            await second.denied("select_tab", id=tab)
            await second.denied("close_tab", id=tab)
            require(await clean_start(second) == (spaces, tabs), "Denied action changed state")
            await visit(second, origin, "/seed-b")
            await visit(first, origin, "/read-a")
            await visit(second, origin, "/read-b")
            sandbox.check(2)
            await second.denied("navigate", url=site.blocked + "/direct")
            await second.denied("navigate", url="file:///rustriva-isolation-unavailable")
            page = await second.page("/read-b", "Checked successfully")
            await second.call("click", index=smoke.control(page, "Popup", "button"))
            page = await second.page("/read-b", "Attempted")
            await second.call("click", index=smoke.control(page, "Navigate", "button"))
            # An immediate snapshot can still see the previous document.
            await asyncio.sleep(0.5)
            await second.page("/read-b", "Requested")
            require((await second.inventory("tabs"))[1].keys() == tabs.keys(), "Extra tab opened")
            await visit(second, origin, "/resume")
        require((await first.inventory("workspaces"))[0] == workspace
                and (await first.inventory("tabs"))[0] == tab, "Surviving session changed")
        await visit(first, origin, "/survivor")

    async with sandbox.browser(executable, origin) as fresh:
        await clean_start(fresh)
        await visit(fresh, origin, "/fresh")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    executable = parser.parse_args().executable.resolve()
    require(sys.platform in ("win32", "darwin"), "Expected Windows or macOS")
    require(executable.is_file(), "Missing browser executable")
    with tempfile.TemporaryDirectory(prefix="rustriva-iso-") as directory:
        sandbox = Sandbox(Path(directory).resolve())
        with site() as blocked, site(blocked.origin) as allowed:
            asyncio.run(asyncio.wait_for(exercise(executable, sandbox, allowed), 120))
        sandbox.check(0)
    print("PASS: simultaneous MCP sessions, cookies, local storage, denied MCP targets, "
          "popup probe, profile cleanup and fresh start")
    print("Page-initiated navigation to excluded port, "
          f"requests observed={int(blocked.page_request.is_set())}, "
          f"same-session cookie observed={int(blocked.page_cookie.is_set())}")


if __name__ == "__main__":
    try:
        main()
    except asyncio.TimeoutError:
        sys.exit("FAIL: isolation check timed out")
    except IsolationError as error:
        sys.exit(f"FAIL: {error}")
    except Exception as error:
        sys.exit(f"FAIL: isolation check error ({type(error).__name__})")
