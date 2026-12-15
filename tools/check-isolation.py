"""Check simultaneous disposable Rustriva sessions on Windows or macOS. Python 3.10+."""

import argparse
import asyncio
from collections import Counter
from contextlib import asynccontextmanager, contextmanager, suppress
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
PROBES = ("/page", "/redirect", "/frame", "/fetch")
PROOFS = ("/committed/page", "/committed/redirect", "/committed/frame")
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
<button onclick="location.assign('TARGET/page'); this.textContent='Requested'">Navigate</button>
<button onclick="location.assign('/bounce'); this.textContent='Redirected'">Redirect</button>
<button onclick="probe(this)">Frame</button>
<script>
function probe(button) {
    const frame = document.createElement('iframe');
    frame.src = 'TARGET/frame';
    document.body.append(frame);
    button.textContent = 'Frame requested';
}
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
    const finish = () => {
        document.getElementById('result').textContent = ok ? 'Checked successfully' : 'Checked mismatch';
    };
    if (location.pathname === '/seed-b') {
        // Run while parsing the first document in a newly created view.
        fetch('TARGET/fetch', {mode: 'no-cors', credentials: 'include'}).then(finish, finish);
    } else {
        finish();
    }
}
</script>
"""


class Fixture(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *_):
        pass

    def log_error(self, message, *_):
        if message.startswith("Request timed out"):
            self.server.reject("partial_request_timeout")

    def handle(self):
        # WebViews can abandon speculative sockets without sending an HTTP
        # request. Errors after the first byte still fail the fixture.
        try:
            first = self.rfile.peek(1)
        except (ConnectionAbortedError, ConnectionResetError, TimeoutError):
            return
        if first:
            super().handle()

    def parse_request(self):
        parsed = super().parse_request()
        if not parsed or self.command != "GET":
            self.server.reject("method_or_parse")
        return parsed

    def do_GET(self):
        cookies = self.headers.get_all("Cookie", [])
        if self.server.target is None or self.path in PROOFS + ("/popup", "/bounce"):
            self.server.observe(self.path, cookies)
        if self.server.target is None and self.path in PROBES:
            # Report script execution back to the permitted listener. A second
            # request to the excluded origin might itself be intercepted.
            body = (f'<!doctype html><title>Target {self.path}</title>'
                    '<link rel="icon" href="data:,"><p>Loaded target</p>'
                    f'<script>fetch("{self.server.source}/committed{self.path}",'
                    '{mode:"no-cors", credentials:"include"})</script>').encode()
        elif self.server.target and self.path in CASES:
            expected, write = CASES[self.path]
            wanted = [] if expected is None else ["rustriva_probe=" + expected]
            inputs = json.dumps([expected, write, cookies == wanted])
            body = (PAGE.replace("CASE", self.path).replace("TARGET", self.server.target)
                    .replace("INPUT", inputs).encode())
        elif self.server.target and self.path == "/bounce":
            self.send_response(302)
            self.send_header("Location", self.server.target + "/redirect")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            return
        else:
            if not (self.server.target and self.path in PROOFS) and self.path != "/favicon.ico":
                self.server.reject("unexpected_route")
            self.send_response(204)
            self.end_headers()
            return
        try:
            self.send_page(body)
        except ConnectionError:
            if self.server.target is not None:
                raise

    def send_page(self, body):
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Site(ThreadingHTTPServer):
    # Drain accepted connections before the final assertion, including ones
    # cancelled by a navigation veto after the server read the request.
    daemon_threads = False

    def observe(self, path, cookies):
        with self.lock:
            self.requests[path] += 1
            self.cookies[path] += int(bool(cookies))
        if cookies and cookies != ["rustriva_probe=" + B]:
            self.reject("foreign_cookie")

    def reject(self, reason):
        with self.lock:
            self.failures[reason] += 1
            self.violation.set()

    def counts(self, path=None):
        with self.lock:
            if path is None:
                return self.requests.total(), self.cookies.total()
            return self.requests[path], self.cookies[path]

    def reset_counts(self):
        with self.lock:
            self.requests = Counter()
            self.cookies = Counter()

    def handle_error(self, *_):
        # Never print a request or a traceback, even on a fixture failure.
        self.reject("socket_error" if isinstance(sys.exc_info()[1], OSError) else "listener_error")


@contextmanager
def site(target=None):
    with Site(("127.0.0.1", 0), Fixture) as server:
        server.target = target.origin if target else None
        server.origin = f"http://127.0.0.1:{server.server_port}"
        if target:
            target.source = server.origin
        server.violation = threading.Event()
        server.lock = threading.Lock()
        server.failures = Counter()
        server.reset_counts()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


class Client(smoke.Client):
    async def request(self, method, **params):
        reply = await super().request(method, **params)
        encoded = json.dumps(reply)
        require(A not in encoded and B not in encoded, "Storage marker in MCP result")
        if method == "tools/list":
            tools = [tool["name"] for tool in reply["tools"]]
            require(len(tools) == 14 and set(tools) == {"browser_" + name for name in smoke.TOOLS},
                    "Unexpected agent tool surface")
        return reply


def stream_state(task):
    if not task.done():
        return "pending"
    return "error" if task.cancelled() or task.exception() else "closed"


def shutdown_state(process, stdin, stderr, instance, phase):
    code = process.returncode
    process_state = "running" if code is None else "zero" if code == 0 else "nonzero"
    return (f"Browser shutdown failed. instance={instance} phase={phase} process={process_state} "
            f"stdin={stream_state(stdin)} stdout_eof={int(process.stdout.at_eof())} "
            f"stderr={stream_state(stderr)}")


async def close_browser(process, stderr, instance):
    process.stdin.close()
    stdin = asyncio.create_task(process.stdin.wait_closed())
    tasks = [stdin, stderr]
    try:
        try:
            status = await asyncio.wait_for(process.wait(), 10)
        except (OSError, asyncio.TimeoutError):
            # asyncio can observe the process exit before its pipe transports
            # finish. Capture both states before any forced cleanup.
            observed = shutdown_state(process, stdin, stderr, instance, "wait")
            smoke.kill(process)
            reaper = asyncio.create_task(process.wait())
            tasks.append(reaper)
            await asyncio.wait(tasks, timeout=5)
            cleanup = {"pending": "wait-timeout", "error": "wait-error", "closed": "wait-completed"}[stream_state(reaper)]
            raise IsolationError(f"{observed} cleanup={cleanup}") from None

        await asyncio.wait(tasks, timeout=5)
        for phase, task in (("stdin", stdin), ("stderr", stderr)):
            require(stream_state(task) == "closed", shutdown_state(process, stdin, stderr, instance, phase))
        diagnostics = stderr.result()
        require(A.encode() not in diagnostics and B.encode() not in diagnostics,
                "Storage marker in browser diagnostics")
        require(status == 0, shutdown_state(process, stdin, stderr, instance, "exit"))
    finally:
        for task in tasks:
            if not task.done():
                task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)


class Sandbox:
    def __init__(self, root):
        # All processes share the same roots. Giving each one its own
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
        for directory in dirs:
            require(not any(os.path.lexists(directory / name)
                            for name in ("Imports", "Desktop-0.4", "profile.lock", "profile.sqlite")),
                    "Desktop profile or import destination opened in agent mode")
        require(not any(self.scratch.glob("rustriva-disposable-*")),
                "Disposable desktop window opened during the check")
        return dirs

    @asynccontextmanager
    async def browser(self, executable, *origins, active=0, visible=False, instance="agent"):
        require(instance in ("agent", "permitted", "first", "second", "fresh"), "Unknown fixture instance")
        before = self.check(active)
        allowed = [arg for origin in origins for arg in ("--allow-origin", origin)]
        visibility = [] if visible else ["--hidden"]
        process = await asyncio.create_subprocess_exec(
            str(executable), *visibility, "--mcp", *allowed,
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
            self.check(active + 1)
        finally:
            # Keep the bounded reaper and both stream tasks alive if the
            # scenario deadline cancels this context during shutdown.
            cleanup = asyncio.create_task(close_browser(process, errors, instance))
            try:
                await asyncio.shield(cleanup)
            except asyncio.CancelledError:
                smoke.kill(process)
                with suppress(IsolationError, OSError, asyncio.TimeoutError):
                    await cleanup
                raise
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


async def probe_network(client, site, *, permitted):
    for name, marker, path in (("Frame", "Frame requested", "/frame"),
                               ("Navigate", "Requested", "/page"),
                               ("Redirect", "Redirected", "/redirect")):
        page = await client.page("/read-b", "Checked successfully")
        await client.call("click", index=smoke.control(page, name, "button"))
        if permitted and path != "/frame":
            await client.page("Target " + path, "Loaded target")
        else:
            await client.page("/read-b", marker)
        if permitted:
            for _ in range(100):
                if site.counts("/committed" + path) == (1, 1):
                    break
                await asyncio.sleep(0.05)
            else:
                raise IsolationError("Missing document execution in positive control")
            if path == "/page":
                await visit(client, site.origin, "/read-b")
        else:
            # A snapshot immediately after a click can still see the previous
            # document. Also count any late requests through process shutdown.
            await asyncio.sleep(0.5)
            await client.page("/read-b", marker)


async def control(executable, sandbox, site):
    # Repeat the same actions with explicit consent for both ports. A dead
    # listener, missing cookie or broken page script must not yield a pass.
    async with sandbox.browser(executable, site.origin, site.target, instance="permitted") as client:
        await clean_start(client)
        await visit(client, site.origin, "/seed-b")
        await visit(client, site.origin, "/read-b")
        await probe_network(client, site, permitted=True)


async def deny_desktop(client):
    # Test the raw toolbar spelling as well as the snake_case convention
    # used by MCP. A rejected one-use handle must not appear in the reply.
    for tool in ("preview_import", "import_history", "cancel_import"):
        await client.denied(tool)
    await client.denied("apply_import", token=B, duplicate=False)
    for tool in ("undo_import", "browse_import", "page_import", "open_import"):
        await client.denied(tool, token=B)
    for command in ("window-new", "window-private", "window-profile:2", "window-move:2",
                    "window-focus:2", "window-forget", "window-repair", "window-rollback"):
        await client.denied(command)
        name, _, number = command.partition(":")
        await client.denied(name.replace("-", "_"), **({"id": int(number)} if number else {}))


async def exercise(executable, sandbox, site):
    origin = site.origin
    async with sandbox.browser(executable, origin, instance="first") as first:
        await clean_start(first)
        await first.call("create_workspace", name=WORKSPACE)
        workspace, created = await first.inventory("workspaces")
        require(len(created) == 2 and created[workspace]["name"] == WORKSPACE,
                "Missing test workspace")
        tab, _ = await first.inventory("tabs")
        await visit(first, origin, "/seed-a")
        async with sandbox.browser(executable, origin, active=1, instance="second") as second:
            spaces, tabs = await clean_start(second)
            require(workspace not in spaces and tab not in tabs, "Foreign ID is locally valid")
            await second.denied("select_workspace", id=workspace)
            await second.denied("select_tab", id=tab)
            await second.denied("close_tab", id=tab)
            await deny_desktop(second)
            require(await clean_start(second) == (spaces, tabs), "Denied action changed state")
            sandbox.check(2)
            await visit(second, origin, "/seed-b")
            await visit(first, origin, "/read-a")
            await visit(second, origin, "/read-b")
            sandbox.check(2)
            await second.denied("navigate", url=site.target + "/direct")
            await second.denied("navigate", url="file:///rustriva-isolation-unavailable")
            page = await second.page("/read-b", "Checked successfully")
            await second.call("click", index=smoke.control(page, "Popup", "button"))
            await second.page("/read-b", "Attempted")
            await probe_network(second, site, permitted=False)
            require((await second.inventory("tabs"))[1].keys() == tabs.keys(), "Extra tab opened")
            await visit(second, origin, "/resume")
        require((await first.inventory("workspaces"))[0] == workspace
                and (await first.inventory("tabs"))[0] == tab, "Surviving session changed")
        await visit(first, origin, "/survivor")

    async with sandbox.browser(executable, origin, instance="fresh") as fresh:
        await clean_start(fresh)
        await visit(fresh, origin, "/fresh")


def measure(executable, sandbox, source, target, *, permitted):
    label = "Permitted" if permitted else "Excluded"
    scenario = control if permitted else exercise
    try:
        asyncio.run(asyncio.wait_for(scenario(executable, sandbox, source), 120))
    finally:
        for listener, paths in ((target, PROBES + ("/direct",)),
                                (source, ("/bounce", "/popup") + PROOFS)):
            for path in paths:
                requests, cookies = listener.counts(path)
                print(f"{label} scenario {path} GET={requests} with_cookie={cookies}")
        requests, cookies = target.counts()
        print(f"{label} destination total GET={requests} with_cookie={cookies}")
    sandbox.check(0)


def verify(source, target, *, permitted):
    for role, listener in (("source", source), ("destination", target)):
        with listener.lock:
            if listener.failures:
                details = " ".join(f"{reason}={count}" for reason, count in sorted(listener.failures.items()))
                print(f"{role} fixture violations: {details}")
    require(not source.violation.is_set() and not target.violation.is_set(),
            "Foreign cookie, unexpected request or fixture error")
    require(source.counts("/bounce") == (1, 1), "Redirect was not exercised")
    require(target.counts("/direct") == source.counts("/popup") == (0, 0),
            "Direct MCP or popup request reached a listener")
    expected = (1, 1) if permitted else (0, 0)
    require(all(source.counts(path) == expected for path in PROOFS),
            "Unexpected document execution count")
    if permitted:
        require(all(target.counts(path) == expected for path in PROBES),
                "Missing cross-port request or cookie in positive control")
    else:
        require(target.counts() == (0, 0), "Request reached the excluded destination")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    executable = parser.parse_args().executable.resolve()
    require(sys.platform in ("win32", "darwin"), "Expected Windows or macOS")
    require(executable.is_file(), "Missing browser executable")
    with tempfile.TemporaryDirectory(prefix="rustriva-iso-") as directory:
        sandbox = Sandbox(Path(directory).resolve())
        # Keep the same listeners and URLs for both runs. Only reset traffic
        # counts after the positive-control process has exited successfully.
        with site() as target, site(target) as source:
            measure(executable, sandbox, source, target, permitted=True)
            verify(source, target, permitted=True)
            source.reset_counts()
            target.reset_counts()
            measure(executable, sandbox, source, target, permitted=False)
        verify(source, target, permitted=False)
    print("PASS: 14 MCP tools, simultaneous sessions, cookies, local storage, "
          "denied MCP targets, popup, document checks, profile cleanup and fresh start")


if __name__ == "__main__":
    try:
        main()
    except asyncio.TimeoutError:
        sys.exit("FAIL: isolation check timed out")
    except IsolationError as error:
        sys.exit(f"FAIL: {error}")
    except Exception as error:
        sys.exit(f"FAIL: isolation check error ({type(error).__name__})")
