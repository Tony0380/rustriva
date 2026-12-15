"""Run the scoped phase seven TRUST controls against a built native executable."""

import argparse
import asyncio
from contextlib import contextmanager
import hashlib
import importlib.util
from pathlib import Path
import platform
import secrets
import subprocess
import sys
import tempfile
import threading


spec = importlib.util.spec_from_file_location("profiles", Path(__file__).with_name("check-profiles.py"))
profiles = importlib.util.module_from_spec(spec)
spec.loader.exec_module(profiles)
isolation = profiles.isolation
require = isolation.require

POLICY = "external=deny,favorites=deny,imports=deny,compact=false,permissions=deny"
TOOLBAR = b"PASS: native toolbar, workspace, tabs, Italian labels and SQLite reopen"
REGULAR = (b"PASS: profile 2, two explicit opens, favorites, two windows, "
           b"moved workspace, 50 tabs and restart")
REGULAR_CASES = {"/favorite-1": "regular-desktop", "/favorite-2": "regular-page-policy-control"}
DESKTOP_CASES = {
    "/seed-1": "regular-storage",
    "/seed-private": "private",
    "/fresh-private": "private-recreated",
    "/fresh-2": "regular-recreated",
}
AGENT_CASES = {"/agent": "agent", "/fresh-agent": "agent-recreated", "/managed-agent": "agent-managed"}
DESKTOP_COMMANDS = {
    "vertical": {"enabled": True},
    "split": {"tab": 1},
    "unsplit": {},
    "history": {},
    "history_close": {},
    "history_open": {"entry": "1"},
    "history_clear": {"revision": "0"},
    "reader": {},
    "reader_close": {},
}
DESKTOP_ONLY = (
    "favorites", "favorites-list", "favorites-add", "favorites-remove", "favorites-open",
    "history-list", "history-remove", "split-view", "vertical-tabs",
    "new-tab-provider", "reader-mode", "translate-page", "site-settings", "clear-site-data",
    "site-sign-out", "link-account", "unlink-account", "settings", "compact", "managed-policy",
    "grant-permission", "revoke-permission", "install-extension", "open-devtools", "download",
)
PERMISSIONS = ("camera", "microphone", "midi-sysex", "hid", "usb", "serial")
HEADER = "X-Rustriva-Trust"
STAGES = {"start", "storage", "storage-error", "script-error", "query-before",
          "video", "audio", "query-after", "receipt", "receipt-error"}

# The selected ID does not come from enumerateDevices and is never read back.
# No unconstrained request, stream processing, device chooser or payload is used.
AUDIT = """
async function bounded(run) {
    let timer;
    try {
        return await Promise.race([run(), new Promise(resolve => {
            timer = setTimeout(() => resolve('timeout'), 3000);
        })]);
    } finally {
        clearTimeout(timer);
    }
}
async function permission(descriptor) {
    if (!navigator.permissions) return 'unsupported';
    return bounded(async () => {
        try {
            return (await navigator.permissions.query(descriptor)).state;
        } catch (error) {
            return ['TypeError', 'NotSupportedError'].includes(error.name) ? 'unsupported' : 'error';
        }
    });
}
async function missingDevice(kind) {
    const media = navigator.mediaDevices;
    if (!media?.getUserMedia || !media.getSupportedConstraints?.().deviceId) return 'unsupported';
    return bounded(async () => {
        try {
            const stream = await media.getUserMedia({[kind]: {deviceId: {exact: 'MISSING_DEVICE'}}});
            stream.getTracks().forEach(track => track.stop());
            return 'stream';
        } catch (error) {
            if (error.name === 'NotAllowedError' || error.name === 'SecurityError') return 'denied';
            if (error.name === 'NotFoundError' || error.name === 'OverconstrainedError') return 'no-match';
            return 'error';
        }
    });
}
async function trustHeaders() {
    if (REQUIRE_VISIBLE && document.visibilityState !== 'visible') {
        await bounded(() => new Promise(resolve => {
            document.addEventListener('visibilitychange', resolve, {once: true});
        }));
        if (document.visibilityState !== 'visible') {
            return {'X-Rustriva-Trust': 'visibility-timeout'};
        }
    }
    const initialVisibility = document.visibilityState;
    const bridge = typeof window.ipc?.postMessage === 'function' ? 'present' : 'absent';
    const descriptors = [
        {name: 'camera'}, {name: 'microphone'}, {name: 'midi', sysex: true},
        {name: 'hid'}, {name: 'usb'}, {name: 'serial'}
    ];
    const before = await Promise.all(descriptors.map(permission));
    const media = [await missingDevice('video'), await missingDevice('audio')];
    const after = await Promise.all(descriptors.map(permission));
    return {'X-Rustriva-Trust': [isSecureContext ? 'secure' : 'insecure', bridge,
        ...before, ...media, ...after, initialVisibility, document.visibilityState].join(',')};
}
"""


def parse_receipt(headers):
    require(len(headers) == 1, "Expected one trust receipt per audited document")
    require(headers[0] != "visibility-timeout", "Permission probe did not become visible")
    values = headers[0].split(",")
    count = len(PERMISSIONS)
    require(len(values) == 2 + count * 2 + 2 + 2, "Malformed trust receipt")
    require(values[0] == "secure", "Permission probe did not run in a secure context")
    require(values[1] == "absent", "Privileged toolbar IPC binding exposed to a content page")
    before = values[2:2 + count]
    media = values[2 + count:4 + count]
    after = values[4 + count:-2]
    allowed_visibility = {"visible"} if sys.platform == "darwin" else {"visible", "hidden"}
    require(all(state in allowed_visibility for state in values[-2:]),
            "Permission probe did not complete in the required visibility state")
    require("timeout" not in before + after, "Permission query timed out")
    require(all(value in {"denied", "prompt", "unsupported"} for value in before + after),
            "Permission was granted or could not be measured")
    require(all(value in {"denied", "no-match", "unsupported"} for value in media),
            "Missing-device request returned a stream, timed out or failed unexpectedly")
    return before, media, after


class Receipts:
    def __init__(self, cases):
        self.cases = cases
        self.results = {}
        self.failure = None

    def observe(self, path, headers):
        try:
            if path not in self.cases:
                require(not headers, "Unexpected trust receipt")
                return
            require(path not in self.results, "Duplicate trust receipt")
            self.results[path] = parse_receipt(headers)
        except isolation.IsolationError as error:
            self.failure = self.failure or str(error)

    def verify(self):
        require(self.failure is None, self.failure)
        require(self.results.keys() == self.cases.keys(), "Missing audited document")
        for path, label in self.cases.items():
            before, media, after = self.results[path]
            states = " ".join(f"{name}={a}/{b}" for name, a, b in zip(PERMISSIONS, before, after))
            print(f"Observed {label} bridge=absent video={media[0]} audio={media[1]} {states}")


class Sequence(profiles.Sequence):
    def __init__(self, cases, scope, diagnostic=False):
        super().__init__()
        self.audit_paths = cases
        self.scope = scope
        self.script = AUDIT.replace("MISSING_DEVICE", "rustriva-no-device-" + secrets.token_hex(32)).replace(
            "REQUIRE_VISIBLE", "true" if sys.platform == "darwin" else "false")
        self.diagnostic = diagnostic
        if scope == "regular":
            self.cases = (("/favorite", None, None),) * len(cases)
        elif scope == "agent":
            self.cases = tuple((path, None, None) for path in cases)

    def receipt_path(self, path):
        return f"{path}-{self.verified + 1}" if self.scope == "regular" else path

    def observe(self, path, cookies):
        body = super().observe(path, cookies)
        if not body or self.receipt_path(path) not in self.audit_paths:
            return body
        page = body.decode()
        anchor = "{credentials: 'same-origin'}"
        require(page.count(anchor) == 1 and page.count("<script>") == 1,
                "Profile fixture no longer has the expected receipt hook")
        page = page.replace("<script>", "<script>\n" + self.script)
        if self.scope == "regular":
            # The native desktop scenario waits for this title before using the page.
            page = page.replace("'checked' + location.pathname", "'Synthetic favorite'")
            page += '<input aria-label="Test control">'
        if self.diagnostic:
            page = page.replace("<script>", """<script>
async function trace(stage) {
    try {
        await fetch('/trace/' + stage + '/' + document.visibilityState,
                    {mode: 'same-origin', credentials: 'same-origin'});
    } catch {}
}
window.addEventListener('error', () => trace('script-error'));
</script><script>
""", 1)
            page = page.replace("const before = await Promise.all", "await trace('query-before');\n    const before = await Promise.all")
            page = page.replace("const media = [await missingDevice('video'), await missingDevice('audio')];",
                                "await trace('video');\n    const video = await missingDevice('video');\n"
                                "    await trace('audio');\n    const media = [video, await missingDevice('audio')];")
            page = page.replace("const after = await Promise.all", "await trace('query-after');\n    const after = await Promise.all")
            page = page.replace("return {'X-Rustriva-Trust':", "await trace('receipt');\n    return {'X-Rustriva-Trust':")
            page = page.replace("if (!matches(before)) return false;",
                                "await trace('start');\n    if (!matches(before)) { await trace('storage-error'); return false; }")
            page = page.replace("const reply = await fetch", "await trace('storage');\n    const reply = await fetch")
            page = page.replace("check().catch(() => false)", "check().catch(async () => { await trace('receipt-error'); return false; })")
        return page.replace(anchor, "{credentials: 'same-origin', headers: await trustHeaders()}").encode()


class Fixture(profiles.Fixture):
    def do_GET(self):
        if self.path.startswith("/trace/") and self.server.sequence.diagnostic:
            parts = self.path.split("/")
            if (len(parts) != 4 or parts[2] not in STAGES or parts[3] not in {"hidden", "visible"}
                    or self.headers.get_all("Host") != [f"127.0.0.1:{self.server.server_port}"]):
                self.server.reject("unexpected_trace")
                self.send_error(400)
                return
            print(f"Trust checkpoint: {parts[2]} visibility={parts[3]}", flush=True)
            self.send_response(204)
            self.end_headers()
            self.server.record("answered")
            return
        if self.path.startswith("/verified/"):
            with self.server.lock:
                path = self.server.sequence.receipt_path(self.path.removeprefix("/verified"))
                self.server.receipts.observe(path, self.headers.get_all(HEADER, []))
        super().do_GET()

    def end_headers(self):
        sequence = self.server.sequence
        if sequence.scope == "regular" and self.path == "/favorite" and sequence.documents == 2:
            self.send_header("Permissions-Policy", "camera=(), microphone=(), midi=()")
        super().end_headers()


class Site(profiles.Site):
    def __init__(self, sandbox, cases, *, scope, diagnostic=False):
        super().__init__(sandbox)
        self.RequestHandlerClass = Fixture
        self.receipts = Receipts(cases)
        self.sequence = Sequence(cases, scope, diagnostic)
        self.origin = f"http://127.0.0.1:{self.server_port}"

    def check_tree(self, path):
        if self.sequence.scope == "agent":
            self.sandbox.check(1)
        elif self.sequence.scope == "profiles":
            super().check_tree(path)
        else:
            self.sandbox.check(0)

    def verify_exchanges(self, count):
        self.receipts.verify()
        require(not self.failed.is_set() and self.sequence.verified == self.sequence.documents == count
                and self.counts["started"] == self.counts["answered"] == 2 * count,
                "Missing, partial or extra HTTP exchange")

    def diagnose(self, result):
        # Report counts and fixed outcomes only. WebView diagnostics can
        # contain local paths and the receipt includes synthetic storage state.
        attempted = ("origin", "profile_tree", "request_sequence", "unexpected_icon",
                     "method_or_parse", "socket_error", "listener_error")
        counters = " ".join(f"{key}={self.counts[key]}" for key in attempted
                            if self.counts.get(key))
        print(f"Trust fixture {self.sequence.scope}: exit={result.returncode} "
              f"{self.sequence.summary()} {counters}".rstrip())
        if self.sequence.first_cookie_mismatch:
            route, stage, observed = self.sequence.first_cookie_mismatch
            print(f"First cookie mismatch: route={route} stage={stage} observed={observed}")
        for error in (b"Desktop verification timed out.", b"Desktop toolbar check failed.",
                      b"AppKit did not move focus into the address bar.",
                      b"Web content did not receive focus.", b"Profile isolation check timed out.",
                      b"Cannot attach browser keyboard controls.",
                      b"The desktop writer failed to exit cleanly."):
            if error in result.stderr.splitlines() or b"Rustriva: " + error in result.stderr.splitlines():
                print("Native fixture: " + error.decode("ascii"))


@contextmanager
def listener(site):
    with site:
        thread = threading.Thread(target=site.serve_forever, daemon=True)
        thread.start()
        try:
            yield site
        finally:
            site.shutdown()
            thread.join()


def launch(executable, sandbox, *args, timeout=15):
    return subprocess.run([executable, *args], env=sandbox.env, cwd=sandbox.scratch.parent,
                          stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout, check=False)


def verify_cli_modes(executable, sandbox):
    for args in (("--profile", "1", "--mcp"), ("--private", "--mcp")):
        result = launch(executable, sandbox, *args)
        require(result.returncode == 1 and not result.stdout
                and result.stderr.splitlines() == [b"Rustriva: Unknown or conflicting option. See --help."],
                "Regular or private CLI accepted agent options")
        sandbox.check(0)
    result = launch(executable, sandbox, "--check-shell", timeout=45)
    require(result.returncode == 0 and result.stdout.splitlines() == [TOOLBAR],
            "Trusted toolbar control did not complete")
    sandbox.check(0)
    print("PASS: regular/private MCP launch exclusions and trusted toolbar IPC")


def check_desktop(executable, sandbox):
    with listener(Site(sandbox, REGULAR_CASES, scope="regular")) as site:
        result = launch(executable, sandbox, "--check-desktop", str(site.server_port), timeout=70)
    if result.returncode or site.failed.is_set():
        site.diagnose(result)
    site.verify_exchanges(len(REGULAR_CASES))
    require(result.returncode == 0 and result.stdout.splitlines() == [REGULAR],
            "Native regular desktop control did not complete")
    require(not any(sandbox.scratch.glob("rustriva-recovery-*")), "Desktop fixture root survived shutdown")
    if sys.platform == "win32":
        before, _, after = site.receipts.results["/favorite-2"]
        require(before[:3] == after[:3] == ["denied"] * 3,
                "WebView2 page policy did not report camera, microphone and MIDI denied")
    print("PASS: native regular desktop control and page policy fixture")

    with listener(Site(sandbox, DESKTOP_CASES, scope="profiles")) as site:
        flag = "--check-profiles-visible" if sys.platform == "darwin" else "--check-profiles"
        result = launch(executable, sandbox, flag, str(site.server_port), timeout=90)
    if result.returncode or site.failed.is_set():
        site.diagnose(result)
    site.receipts.verify()
    site.verify(result)
    print("PASS: " + site.sequence.summary())


async def deny_agent_operations(client):
    before = await isolation.clean_start(client)
    await isolation.deny_desktop(client)
    for operation, arguments in DESKTOP_COMMANDS.items():
        await client.denied(operation, **arguments)
        await client.denied("desktop", operation=operation, **arguments)
    for command in DESKTOP_ONLY:
        for spelling in dict.fromkeys((command, command.replace("-", "_"))):
            await client.denied(spelling)
    require(await isolation.clean_start(client) == before, "A denied tool changed the agent inventory")


async def check_agent(executable, sandbox, origin):
    visible = sys.platform == "darwin"
    async with sandbox.browser(executable, origin, visible=visible) as client:
        await deny_agent_operations(client)
        await client.call("navigate", url=origin + "/agent")
        await client.page("checked/agent", "")
    async with sandbox.browser(executable, origin, visible=visible) as client:
        await isolation.clean_start(client)
        await client.call("navigate", url=origin + "/fresh-agent")
        await client.page("checked/fresh-agent", "")
    sandbox.env["RUSTRIVA_MANAGED_POLICY"] = POLICY
    try:
        async with sandbox.browser(executable, origin, visible=visible) as client:
            await deny_agent_operations(client)
            await client.call("navigate", url=origin + "/managed-agent")
            await client.page("checked/managed-agent", "")
    finally:
        del sandbox.env["RUSTRIVA_MANAGED_POLICY"]


def verify_agent(executable, sandbox):
    with listener(Site(sandbox, AGENT_CASES, scope="agent")) as site:
        sandbox.env["RUSTRIVA_MANAGED_POLICY"] = POLICY
        try:
            result = launch(executable, sandbox, "--profile", "2", "--open", site.origin + "/denied")
        finally:
            del sandbox.env["RUSTRIVA_MANAGED_POLICY"]
        require(result.returncode == 1 and not result.stdout
                and result.stderr.splitlines() == [b"Rustriva: External activation is disabled by policy."],
                "Managed external activation was not denied")
        sandbox.check(0)
        asyncio.run(asyncio.wait_for(check_agent(executable, sandbox, site.origin), 120))
    site.verify_exchanges(len(AGENT_CASES))
    sandbox.check(0)
    print("PASS: managed external denial, exactly 14 MCP tools, desktop denials and agent cleanup")


def verify_filter(executable, sandbox):
    with isolation.site() as target, isolation.site(target) as source:
        isolation.measure(executable, sandbox, source, target, permitted=True)
        isolation.verify(source, target, permitted=True)
        source.reset_counts()
        target.reset_counts()
        isolation.measure(executable, sandbox, source, target, permitted=False)
    isolation.verify(source, target, permitted=False)


def binary_sha256(executable):
    digest = hashlib.sha256()
    with executable.open("rb") as artifact:
        for block in iter(lambda: artifact.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--diagnose-regular", action="store_true",
                        help="trace the regular fixture only, without issuing qualification evidence")
    args = parser.parse_args()
    executable = args.executable.resolve()
    require(sys.platform in ("win32", "darwin"), "Expected Windows or macOS")
    require(executable.is_file(), "Missing browser executable")
    digest = binary_sha256(executable)
    print(f"Native target {sys.platform} {platform.machine()} sha256={digest}")
    with tempfile.TemporaryDirectory(prefix="rustriva-trust-") as directory:
        sandbox = isolation.Sandbox(Path(directory).resolve())
        if args.diagnose_regular:
            with listener(Site(sandbox, REGULAR_CASES, scope="regular", diagnostic=True)) as site:
                result = launch(executable, sandbox, "--check-desktop", str(site.server_port), timeout=70)
            site.diagnose(result)
            require(not site.failed.is_set(), "Unexpected trace or fixture request")
            site.receipts.verify()
            require(result.returncode == 0 and result.stdout.splitlines() == [REGULAR],
                    "Native regular desktop control did not complete")
            print("DIAGNOSTIC ONLY: regular fixture completed")
            return
        verify_cli_modes(executable, sandbox)
        check_desktop(executable, sandbox)
        verify_agent(executable, sandbox)
        verify_filter(executable, sandbox)
    require(binary_sha256(executable) == digest, "Browser executable changed during the check")
    print("UNVERIFIED: live grant and revocation, hardware access, packaged host acceptance")
    print("PASS: scoped phase seven trust negative controls")


if __name__ == "__main__":
    try:
        main()
    except (asyncio.TimeoutError, subprocess.TimeoutExpired):
        sys.exit("FAIL: phase seven trust check timed out")
    except isolation.IsolationError as error:
        sys.exit(f"FAIL: {error}")
    except Exception as error:
        sys.exit(f"FAIL: phase seven trust check error ({type(error).__name__})")
