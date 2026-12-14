"""MIG-02. Use a fresh, synthetic Edge Stable profile on Windows or macOS."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import plistlib
import queue
import re
import secrets
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
INSPECTOR = ROOT / "target/release" / ("rustriva-inspect.exe" if sys.platform == "win32"
                                     else "rustriva-inspect")
PAGES = ("Setup", "Portal", "Lectures", "Exercises", "Archive")
STAGES = ("start", "startup", "create", "group", "load", "first", "reversal",
          "replacement", "collapse", "result")


class Failure(Exception):
    """Fixed diagnostics only. Never include a path, URL, title or captured body."""


class SignatureFailure(Failure):
    """Signed vendor build is ineligible. Stop before creating a profile."""


def require(condition, reason="Unexpected fixture state"):
    if not condition:
        raise Failure(reason)


def mac_preflight(app, executable):
    domain = "com.microsoft.edgemac"
    # The leading '=' tells codesign this is inline text, not a file name.
    requirement = (f'=anchor apple generic and identifier "{domain}" and '
                   'certificate leaf[subject.OU] = "UBF8T346G9"')
    for kind, path in (("bundle", app), ("executable", executable)):
        result = subprocess.run(
            ["/usr/bin/codesign", "--verify", "--strict", "--arch", "arm64",
             "-R", requirement, path], capture_output=True, timeout=60, check=False,
        )
        if result.returncode:
            category = "verification error"
            for marker in (b"code or signature have been modified", b"invalid signature",
                           b"does not satisfy", b"failed to satisfy", b"not signed",
                           b"resource envelope", b"sealed resource", b"unrecognized",
                           b"no usable signature", b"not valid for use", b"ambiguous",
                           b"internal error", b"syntax error", b"no such file"):
                if marker in result.stderr.lower():
                    category = marker.decode("ascii")
                    break
            raise SignatureFailure(
                f"Edge arm64 {kind} signature check ({result.returncode}, {category})")
    for name in ("UserDataDir", "DiskCacheDir", "RoamingProfileLocation",
                 "CloudManagementEnrollmentToken"):
        result = subprocess.run(["/usr/bin/defaults", "read", domain, name],
                                stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                                timeout=10, check=False)
        require(result.returncode == 1 and b"does not exist" in result.stderr,
                "Managed Edge settings or unavailable preference check")


def installation():
    if sys.platform == "darwin":
        require(platform.machine() == "arm64", "Apple silicon required")
        app = Path("/Applications/Microsoft Edge.app")
        executable = app / "Contents/MacOS/Microsoft Edge"
        require(executable.is_file() and executable.resolve() == executable,
                "Missing standalone Microsoft Edge Stable installation")
        mac_preflight(app, executable)
        with (app / "Contents/Info.plist").open("rb") as stream:
            version = plistlib.load(stream)["CFBundleShortVersionString"]
        require(re.fullmatch(r"\d+\.\d+\.\d+\.\d+", version))
        return executable, version
    require(sys.platform == "win32", "Windows Edge Stable required")
    import winreg
    for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
        try:
            key = winreg.OpenKey(hive, r"SOFTWARE\Policies\Microsoft\Edge")
        except FileNotFoundError:
            continue
        with key:
            for name in ("UserDataDir", "DiskCacheDir", "RoamingProfileLocation"):
                try:
                    winreg.QueryValueEx(key, name)
                except FileNotFoundError:
                    continue
                raise Failure("Managed profile or cache path")
    candidate = next((Path(os.environ[key]) / "Microsoft/Edge/Application/msedge.exe"
                      for key in ("ProgramFiles(x86)", "ProgramFiles")
                      if key in os.environ and
                      (Path(os.environ[key]) / "Microsoft/Edge/Application/msedge.exe").is_file()), None)
    require(candidate, "Missing system-wide Edge Stable")
    report = subprocess.run(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-File",
         ROOT / "tools/measure-edge-components.ps1"],
        capture_output=True, stdin=subprocess.DEVNULL, timeout=60, check=False,
    )
    require(report.returncode == 0, "Microsoft signature verification failed")
    version = json.loads(report.stdout)["edgeVersion"]
    require(re.fullmatch(r"\d+\.\d+\.\d+\.\d+", version))
    return candidate, version


@contextmanager
def temporary_root():
    parent = Path(tempfile.gettempdir()).resolve()
    root = Path(tempfile.mkdtemp(prefix="rustriva-edge-mig02-", dir=parent))
    identity = root.stat()
    try:
        yield root
    finally:
        # Helpers may briefly retain locks after closing the disposable browser.
        for _ in range(80):
            require(root.resolve() == root and root.parent == parent and
                    os.path.samestat(identity, root.lstat()) and
                    not any(item.name not in ("profile", "extension", "session.json")
                            or item.is_symlink()
                            or (sys.platform == "win32" and item.lstat().st_file_attributes
                                & stat.FILE_ATTRIBUTE_REPARSE_POINT)
                            for item in root.iterdir()), "Unrecognized workspace")
            try:
                shutil.rmtree(root)
                break
            except OSError:
                time.sleep(0.1)
        require(not root.exists(), "Temporary Edge profile remains locked")


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def valid_host(self):
        return self.headers.get_all("Host") == [f"127.0.0.1:{self.server.server_port}"]

    def do_GET(self):
        name = self.path.rsplit("/", 1)[-1]
        if (not self.valid_host() or name not in PAGES or
                self.path != self.server.prefix + "/" + name):
            self.send_error(404)
            return
        body = f"<!doctype html><meta charset=utf-8><title>{name}</title><p>{name}</p>".encode()
        self.send_response(200)
        self.send_header("Content-Security-Policy", "default-src 'none'")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        length = self.headers.get("Content-Length", "")
        origin = self.headers.get("Origin", "")
        if (not self.valid_host() or self.path != self.server.prefix + "/result"
                or self.headers.get_all("Origin") != [origin]
                or not re.fullmatch(r"chrome-extension://[a-p]{32}", origin)
                or self.headers.get_all("Content-Length") != [length]
                or "Transfer-Encoding" in self.headers
                or not re.fullmatch("[0-9]{1,5}", length) or int(length) > 16384):
            self.send_error(403)
            return
        self.connection.settimeout(3)
        data = self.rfile.read(int(length))
        if len(data) != int(length):
            self.send_error(400)
            return
        try:
            self.server.responses.put_nowait(data)
        except queue.Full:
            self.send_error(409)
            return
        self.send_response(204)
        self.end_headers()


def capture(browser, root, *, worker=HERE / "worker.js", permissions=("tabGroups",)):
    """Shared launcher for the two repository-owned, loopback-only trials."""
    require((worker, permissions) in (
        (HERE / "worker.js", ("tabGroups",)),
        (HERE.parent / "edge-roundtrip/worker.js", ("tabGroups", "bookmarks")),
    ), "Unknown extension fixture")
    require(not any(root.iterdir()), "Expected a new trial directory")
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        server.prefix = "/" + secrets.token_urlsafe(24)
        server.responses = queue.Queue(maxsize=1)
        base = f"http://127.0.0.1:{server.server_port}{server.prefix}"
        ext = root / "extension"
        ext.mkdir()
        (ext / "manifest.json").write_text(json.dumps({
            "manifest_version": 3, "name": "Rustriva disposable capture test", "version": "1.0",
            "host_permissions": ["http://127.0.0.1/*"], "incognito": "not_allowed",
            "permissions": permissions, "background": {"service_worker": "worker.js"},
        }), encoding="utf-8")
        script = worker.read_text(encoding="utf-8")
        (ext / "worker.js").write_text(script.replace("__FIXTURE__", base), encoding="utf-8")
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        args = [browser, "--headless=new", "--no-first-run", "--no-default-browser-check",
                "--disable-background-networking", f"--user-data-dir={root / 'profile'}",
                f"--load-extension={ext}", base + "/Setup"]
        try:
            with subprocess.Popen(args, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                  stdout=subprocess.DEVNULL) as edge:
                try:
                    body = server.responses.get(timeout=30)
                except queue.Empty:
                    raise Failure("Extension produced no result") from None
                finally:
                    try:
                        edge.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        edge.terminate()
                        edge.wait(timeout=8)
        finally:
            server.shutdown()
            thread.join(timeout=3)
        result = json.loads(body)
        require(type(result) is dict)
        if result.get("failed") in STAGES:
            raise Failure("Extension stopped at " + result["failed"])
        return result


def inspect(root, session, labelled):
    path = root / "session.json"
    path.write_text(json.dumps(session), encoding="utf-8")
    result = subprocess.run([INSPECTOR, "session", path], stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=10)
    expected = f"windows=2 labeled_windows={int(labelled)} groups=1 tabs=4 pinned=1\n".encode()
    require((result.returncode, result.stdout, result.stderr) == (0, expected, b""),
            "Inspector rejected the fixture or returned unexpected counts")


def project(windows):
    aliases = {"/Portal": "https://example.org/", "/Lectures": "https://example.org/lectures",
               "/Exercises": "https://example.org/exercises"}
    require(len(windows) == 2 and windows[0]["id"] != windows[1]["id"])
    session = {"version": 1, "windows": []}
    tab_ids = set()
    for window in windows:
        require(set(window) == {"id", "tabs", "groups"})
        require(type(window["id"]) is int and window["id"] >= 0)
        groups, tabs = [], []
        group_map = {}
        for group in window["groups"]:
            require(set(group) == {"id", "color", "title", "collapsed"})
            require(type(group["id"]) is int and group["id"] >= 0
                    and type(group["collapsed"]) is bool)
            require(group["id"] not in group_map)
            group_map[group["id"]] = len(groups) + 7
            groups.append({**group, "id": group_map[group["id"]]})
        for tab in window["tabs"]:
            require(set(tab) == {"id", "title", "pinned", "active", "path", "group"})
            require(type(tab["id"]) is int and tab["id"] >= 0
                    and type(tab["pinned"]) is bool and type(tab["active"]) is bool)
            require(tab["id"] not in tab_ids and tab["path"] in aliases)
            require(tab["group"] is None or
                    (type(tab["group"]) is int and tab["group"] in group_map))
            tab_ids.add(tab["id"])
            tabs.append({"url": aliases[tab["path"]], "title": tab["title"],
                         "active": tab["active"], "pinned": tab["pinned"],
                         "group": None if tab["group"] is None else group_map[tab["group"]]})
        session["windows"].append({"incognito": False, "workspace": None, "groups": groups,
                                   "tabs": tabs})
    return session


def identities(windows):
    return [(window["id"], [tab["id"] for tab in window["tabs"]],
             [group["id"] for group in window["groups"]]) for window in windows]


def compare_inventory(session):
    inventory = json.loads((ROOT / "fixtures/migration-inventory.json").read_text(encoding="utf-8"))
    windows, tabs = [], []
    for w, window in enumerate(session["windows"]):
        label = window["workspace"]
        windows.append({"label": [label["name"], label["color"]] if label else None,
                        "groups": window["groups"]})
        for t, tab in enumerate(window["tabs"]):
            group = tab["group"]
            tabs.append({**tab, "path": [w, t], "group": [w, group] if group is not None else None})
    require(windows == inventory["windows"] and tabs == inventory["tabs"],
            "Independent inventory mismatch")
    for key in ("open_workspaces", "closed_workspaces", "saved_groups", "remote_tabs", "tab_history"):
        unavailable = inventory["source_only"][key]
        reason = "NoWorkspaceIdentity" if key == "open_workspaces" else "NotInFormat"
        require(unavailable["reason"] == reason and unavailable["items"] and key not in session)


def verify(result, root):
    keys = ("original", "restored", "retry", "collapsed")
    require(set(result) == set(keys))
    previous = -1
    for key in keys:
        reading = result[key]
        require(set(reading) == {"generation", "windows"})
        require(type(reading["generation"]) is int and reading["generation"] > previous,
                "A change did not invalidate the previous read")
        previous = reading["generation"]
    original, restored, retry, collapsed = (result[key]["windows"] for key in keys)
    require(original == restored, "Reversal did not restore the original state")
    # Only the successful new pair reaches the inspector, never the stale read.
    session = project(retry)
    expected = json.loads((ROOT / "fixtures/session-v1.json").read_text(encoding="utf-8"))
    label = expected["windows"][0]["workspace"]
    expected["windows"][0]["workspace"] = None
    require(session == expected, "Captured order, selection or metadata differed")
    require(original[1]["tabs"][0]["id"] != retry[1]["tabs"][0]["id"]
            and original[0] == retry[0] and original[1]["id"] == retry[1]["id"]
            and project(original) == session, "Replacement not observed")
    first = expected["windows"][0]
    first["groups"][0]["collapsed"] = True
    first["tabs"][0]["active"], first["tabs"][1]["active"] = True, False
    after = project(collapsed)
    require(after == expected and identities(retry) == identities(collapsed),
            "Collapse changed identities or produced unexpected metadata")
    inspect(root, session, False)
    session["windows"][0]["workspace"] = label
    compare_inventory(session)
    inspect(root, session, True)
    inspect(root, after, False)


def trial(browser, version):
    require(INSPECTOR.is_file(), "Build the release inspector first")
    with temporary_root() as root:
        observed = capture(browser, root)
        verify(observed, root)
    print(f"PASS Edge {version} windows=2 tabs=4 active=2 pinned=1 groups=1")
    print("PASS duplicates, reversal, replacement, collapse, inventory and three inspector checks")
    print("UNAVAILABLE workspace identity, closed workspaces, saved groups, remote tabs and history")


if __name__ == "__main__":
    try:
        require(sys.argv[1:] == ["--run"], "Use --run to launch a disposable Edge fixture")
        trial(*installation())
    except Failure as error:
        sys.exit(f"FAIL {error}")
    except (OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError, IndexError):
        sys.exit("FAIL preflight, transport or capture format")
