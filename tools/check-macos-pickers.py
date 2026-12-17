"""Exercise regular-profile AppKit pickers in a fresh Apple silicon Aqua environment."""

import argparse
from contextlib import contextmanager, closing
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading


ROOT = Path(__file__).resolve().parents[1]
CONTROLLER = "tools/macos-picker-controller.swift"
BLOCKED = {"aqua-unavailable", "accessibility-unavailable", "targeted-input-unavailable"}
FAILURES = {"isolation", "launch", "foreground-lost", "window", "sheet", "control",
            "timeout", "action", "result", "cleanup", "initial-activation", "initial-foreground",
            "initial-key-window", "panel-authorization", "panel-foreground-lost", "fixture-close-handshake",
            "native-process-unavailable", "native-executable-unavailable", "native-executable-mismatch",
            "native-creation-changed", "app-not-registered", "app-executable-unavailable",
            "app-executable-mismatch", "app-launch-date-lost", "app-launch-date-changed",
            "process-exited", "fixture-signal",
            "unexpected-fixture-file", "unexpected-fixture-cancel", "unexpected-fixture-accept", "fixture-folder",
            "folder-recipient", "folder-no-transition", "folder-focus-unchanged", "folder-outside-scope",
            "folder-selector-ambiguous",
            "collision-unverified", *BLOCKED}
APPKIT_FAILURES = {f"appkit-{panel}-{choice}-{reason}" for panel in ("open", "save")
                   for choice in ("accept", "cancel", "move") for reason in FAILURES}
APPKIT_STAGES = {"fixture-stage=started", "fixture-stage=window-ready",
                 "fixture-stage=key-window-ready", "fixture-stage=panel-requested", "fixture-stage=panel-visible",
                 "fixture-stage=panel-responded", "fixture-stage=window-closed"}
APPKIT_CASES = ("open-cancel", "save-cancel", "open-accept", "save-accept", "open-move", "save-move")
APPKIT_PROGRESS = tuple(f"appkit-{case}-complete" for case in APPKIT_CASES)
PICKER_OBSERVATION = re.compile(
    r"picker-stage=(initial-focus|folder-shortcut|folder-selector|folder-confirm|folder-location|"
    r"file-selection|final-button|panel-dismissal|close-window) "
    r"role=(absent|sheet|window|overlay|text-field|combo-box|row|cell|item|button|list|path|other) "
    r"scope=(absent|owned|outside) count=[012]"
    r"(?:(?P<ax> ax=(?:success|unavailable|unsupported|denied|failed|other))|"
    r"(?P<nav> tree=(?:same|changed) focus=(?:same|changed|absent|outside) fields=[012]"
    r" overlays=[012] recipient=(?:owned|other|unread)"
    r" entries=[012] entry-action=(?:unread|absent|ambiguous|press|unsupported)))?"
)
LOCALES = ("en", "it")
BODY = "Rustriva native picker: café.\n".encode()
SENTINEL = b"Rustriva owned replacement sentinel\n"
IMPORT_RELATIVE = Path("Library/Application Support/Rustriva/Preview-0.2/Imports")


class Failure(Exception):
    """A fixed diagnostic safe for a CI log."""


def require(condition, category):
    if not condition:
        raise Failure(category)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def capability(result):
    message = result.stdout.strip()
    if result.returncode == 0 and message == "ready" and not result.stderr:
        return "ready"
    if result.returncode == 77 and message in BLOCKED and not result.stderr:
        return message
    raise Failure("controller-preflight")


def command(args, seconds):
    return subprocess.run(args, cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True,
                          text=True, encoding="utf-8", errors="replace", timeout=seconds)


def eligible():
    require(sys.platform == "darwin" and platform.machine() == "arm64", "requires-apple-silicon")
    require(os.getuid() != 0 and not any(name.startswith(("RUSTRIVA_", "WEBVIEW2_", "DYLD_"))
                                        for name in os.environ), "requires-unmanaged-test-environment")
    for name in ("Rustriva", "rustriva"):
        result = command(("/usr/bin/pgrep", "-x", "-u", str(os.getuid()), name), 5)
        require(result.returncode == 1 and not result.stdout and not result.stderr, "browser-already-present")


def build_controller(work):
    exe = work / "macos-picker-controller"
    result = command(("/usr/bin/xcrun", "swiftc", "-target", "arm64-apple-macos14.0",
                      CONTROLLER, "-o", str(exe)), 90)
    if result.returncode != 0:
        # Source locations are useful without printing compiler command lines, environment or SDK paths.
        for line in result.stderr.splitlines():
            if match := re.match(r"^(?:.*/)?(macos-picker-controller\.swift:\d+:\d+): error:", line):
                print(f"Swift error at {match[1]}")
        raise Failure("controller-build")
    require(exe.is_file() and not exe.is_symlink(), "controller-build")
    return exe


def controller_action(exe, expected, *args):
    result = command((str(exe), *map(str, args)), 60)
    lines = result.stdout.splitlines()
    control = args[0] == "control"
    cases = APPKIT_CASES
    if control and len(args) == 4:
        cases = tuple(case for case in APPKIT_CASES if case.endswith("-cancel") == (args[3] == "cancel"))
    progress = tuple(f"appkit-{case}-complete" for case in cases)
    completed = []
    if control:
        for marker in progress:
            if not lines or lines[0] != marker:
                break
            completed.append(lines.pop(0))
    if result.returncode == 0 and lines == [expected] and not result.stderr:
        if not control or tuple(completed) == progress:
            return
    if result.returncode == 1 and lines:
        category, *details = lines
        if control and category in APPKIT_FAILURES:
            if (len(completed) == len(cases)
                    or (len(args) == 4 or completed)
                    and not category.startswith(f"appkit-{cases[len(completed)]}-")):
                raise Failure("controller-process")
            stage = [details.pop(0)] if details and details[0] in APPKIT_STAGES else []
            if picker_details(details):
                raise Failure(" ".join([category, *stage, *details, *completed]))
        if args[0] == "regular" and category in FAILURES:
            if picker_details(details):
                raise Failure(" ".join(lines))
    raise Failure("controller-process")


def picker_details(details):
    if not details:
        return True
    observation = PICKER_OBSERVATION.fullmatch(details[0])
    return (len(details) == 1 and observation is not None
            and (observation["ax"] is None or observation[1] == "close-window")
            and (observation["nav"] is None or observation[1] in
                 {"initial-focus", "folder-shortcut", "folder-selector", "folder-confirm"}))


def appkit_fixture(controller, work):
    contents = work / "PickerControl.app" / "Contents"
    macos = contents / "MacOS"
    macos.mkdir(parents=True)
    executable = macos / "PickerControl"
    shutil.copy2(controller, executable)
    require(digest(executable) == digest(controller), "control-identity")
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": "org.rustriva.tests.native-picker-control",
        "CFBundleName": "Picker Control",
        "CFBundleExecutable": executable.name,
        "CFBundlePackageType": "APPL",
        "LSMinimumSystemVersion": "14.0",
    }))
    return executable


def preflight(exe):
    status = capability(command((str(exe), "preflight"), 10))
    print(f"macOS picker capability: {status}", flush=True)
    return status


class Traffic(http.server.ThreadingHTTPServer):
    daemon_threads = False

    def __init__(self):
        self.observed = threading.Condition()
        self.events = []
        super().__init__(("127.0.0.1", 0), Handler)

    @property
    def origin(self):
        return f"http://127.0.0.1:{self.server_port}"

    def add(self, event):
        with self.observed:
            self.events.append(event)
            self.observed.notify_all()

    def wait_for(self, count):
        with self.observed:
            return self.observed.wait_for(lambda: len(self.events) >= count, timeout=3)

    def handle_error(self, _request, _address):
        self.add("fixture-error")

    def drain_pending(self):
        # serve_forever has relinquished the listener. Accept the remaining backlog before close.
        self.socket.setblocking(False)
        for _ in range(32):
            try:
                request, address = self.get_request()
            except BlockingIOError:
                return
            self.process_request(request, address)
        self.add("drain-overflow")


def request_category(method, path, headers, host):
    if method != "GET" or path != "/text" or headers.get_all("Host") != [host]:
        return "unexpected"
    if any(field in headers for field in ("Cookie", "Authorization", "Proxy-Authorization", "Referer",
                                          "Transfer-Encoding", "Content-Length", "Range")):
        return "unexpected"
    if headers.get("Accept", "").strip() == "text/plain":
        return "worker" if headers.get("Accept-Encoding", "").strip() == "identity" else "unexpected"
    return "page"


class Handler(http.server.BaseHTTPRequestHandler):
    def setup(self):
        self.request.settimeout(3)
        super().setup()

    def handle(self):
        self.completed = "incomplete"
        try:
            super().handle()
        except OSError:
            self.completed = "incomplete"
        finally:
            self.server.add(self.completed)

    def do_GET(self):
        category = request_category(self.command, self.path, self.headers, self.server.origin[7:])
        if category == "unexpected":
            self.completed = category
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(BODY)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        self.end_headers()
        try:
            self.wfile.write(BODY)
            self.wfile.flush()
        except OSError:
            return
        self.completed = category

    def log_message(self, *_):
        pass


@contextmanager
def traffic():
    with Traffic() as server:
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": .05})
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()
            server.drain_pending()
    # ThreadingHTTPServer joins handlers during close, including malformed and empty requests.


def database(home):
    directory = home / IMPORT_RELATIVE
    require(not directory.is_symlink() and directory.is_dir(), "import-directory")
    actual = {entry.name for entry in directory.iterdir() if entry.is_file() and not entry.is_symlink()}
    require(actual == {"imports.lock", "imports.sqlite"}
            and len(list(directory.iterdir())) == len(actual), "import-files")
    return directory / "imports.sqlite"


def imported(home, revision, expected):
    with closing(sqlite3.connect(database(home).as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
        require(db.execute("PRAGMA application_id").fetchone() == (0x5256494D,)
                and db.execute("PRAGMA user_version").fetchone() == (1,)
                and db.execute("PRAGMA quick_check").fetchall() == [("ok",)]
                and db.execute("PRAGMA foreign_key_check").fetchall() == [], "import-schema")
        require(db.execute("SELECT profile, revision FROM destination").fetchall() ==
                [((1).to_bytes(16, "big"), revision)], "import-revision")
        batches = db.execute("SELECT revision, undone FROM batches ORDER BY revision").fetchall()
        require(batches == ([(1, None)] if revision == 1 else [(1, None), (2, 3 if revision == 3 else None)]),
                "import-batches")
        rows = db.execute("SELECT b.revision, o.kind, o.position, o.id, o.payload FROM objects o "
                          "JOIN batches b ON b.batch=o.batch ORDER BY b.revision, o.position").fetchall()
        actual = []
        for index, row in enumerate(rows):
            batch, kind, position, identity, raw = row
            require(batch == index + 1 and kind == 0 and position == 0 and len(identity) == 16,
                    "import-object-identity")
            data = json.loads(raw)
            actual.append((data.get("title"), data.get("url"), identity))
        require([(title, url) for title, url, _ in actual] == expected, "import-contents")
        require(len({identity for _, _, identity in actual}) == len(actual), "import-object-identity")
        return actual


def bookmark(path, title, url):
    content = (f'<!DOCTYPE NETSCAPE-Bookmark-file-1><META HTTP-EQUIV="Content-Type" '
               f'CONTENT="text/html; charset=UTF-8"><TITLE>Bookmarks</TITLE>'
               f'<DL><DT><A HREF="{url}">{title}</A></DL>').encode()
    path.write_bytes(content)
    return content


def saved(path, mode):
    require(not path.is_symlink(), "output-symlink")
    if mode == "cancel":
        require(not path.exists(), "cancel-created-output")
    elif mode == "collision":
        require(path.read_bytes() == SENTINEL, "collision-changed-output")
        attributes = command(("/usr/bin/xattr", str(path)), 4)
        require(attributes.returncode == 0 and not attributes.stderr
                and "com.apple.quarantine" not in attributes.stdout.splitlines(), "collision-changed-metadata")
    else:
        require(path.read_bytes() == BODY, "save-bytes")
        tag = command(("/usr/bin/xattr", "-p", "com.apple.quarantine", str(path)), 4)
        require(tag.returncode == 0 and not tag.stderr
                and re.fullmatch(r"0081;[0-9a-fA-F]+;Rustriva;", tag.stdout.removesuffix("\n")),
                "save-quarantine")


def observe_import(driver, temp, locale, route, mode):
    with tempfile.TemporaryDirectory(prefix="native-picker-import-", dir=temp) as owned:
        case = Path(owned).resolve()
        home, file = case / "home", case / "native-picker-bookmarks.html"
        home.mkdir()
        with traffic() as server:
            first = ("Native picker bookmark one", server.origin + "/never-load-one")
            content = bookmark(file, *first)
            driver(home, file if mode != "cancel" else "-", locale, route, mode, "-")
            require(file.read_bytes() == content, "import-source-changed")
            if mode != "accept":
                require(not os.path.lexists(home / IMPORT_RELATIVE), "cancel-created-import")
            else:
                before = imported(home, 1, [first])
                if route == "settings":
                    second = ("Native picker bookmark two", server.origin + "/never-load-two")
                    second_file = case / "native-picker-second.html"
                    second_content = bookmark(second_file, *second)
                    driver(home, second_file, locale, route, "append", "-")
                    require(imported(home, 2, [first, second])[:1] == before, "import-replaced-first")
                    driver(home, "-", locale, route, "undo", "-")
                    require(imported(home, 3, [first]) == before, "undo-changed-first")
                    require(second_file.read_bytes() == second_content and file.read_bytes() == content,
                            "undo-changed-source")
        require(server.events == [], "import-browser-traffic")


def observe_save(driver, temp, locale, mode):
    with tempfile.TemporaryDirectory(prefix="native-picker-save-", dir=temp) as owned:
        case = Path(owned).resolve()
        home, file = case / "home", case / "native-picker-output.txt"
        home.mkdir()
        if mode == "collision":
            file.write_bytes(SENTINEL)
        with traffic() as server:
            driver(home, file if mode != "cancel" else "-", locale, "save", mode, server.origin + "/text")
        require(server.events == (["page", "worker"] if mode == "accept" else ["page"]), "save-request-count")
        saved(file, mode)
        require(set(case.iterdir()) == ({home} if mode == "cancel" else {home, file}), "save-staging")


def exercise_appkit(controller, work, suite):
    require(suite in {"cancel", "select"}, "controller-process")
    with tempfile.TemporaryDirectory(prefix="native-picker-control-", dir=work) as owned:
        control = Path(owned).resolve()
        fixture = appkit_fixture(controller, control)
        files = control / "files"
        files.mkdir()
        (files / "control-input.txt").write_bytes(SENTINEL)
        moved = files / "moved"
        moved.mkdir()
        (moved / "control-input.txt").write_bytes(SENTINEL)
        controller_action(controller, "appkit-control-complete", "control", fixture, files, suite)
        require({p.name for p in files.iterdir()} == {"control-input.txt", "moved"}
                and {p.name for p in moved.iterdir()} == {"control-input.txt"}
                and (files / "control-input.txt").read_bytes() == SENTINEL
                and (moved / "control-input.txt").read_bytes() == SENTINEL, "control-state")
    if suite == "cancel":
        print("PASS: AppKit Open and Save cancellation", flush=True)
    else:
        print("PASS: AppKit Open and Save acceptance in initial and changed folders", flush=True)


def exercise(controller, binary, work):
    original = digest(binary)
    driver_hash = digest(controller)
    require(preflight(controller) == "ready", "capability-changed")

    def driver(home, path, locale, route, mode, url):
        require(digest(binary) == original and digest(controller) == driver_hash, "native-binary-changed")
        controller_action(controller, "regular-ui-complete", "regular", binary, home, path, locale, route, mode, url)
        require(digest(binary) == original and digest(controller) == driver_hash, "native-binary-changed")

    exercise_appkit(controller, work, "cancel")
    for locale in LOCALES:
        for route in ("setup", "settings"):
            observe_import(driver, work, locale, route, "cancel")
            print(f"PASS: regular {route} import {locale} cancel", flush=True)
        observe_save(driver, work, locale, "cancel")
        print(f"PASS: regular text save {locale} cancel", flush=True)

    exercise_appkit(controller, work, "select")
    for locale in LOCALES:
        for route in ("setup", "settings"):
            for mode in ("preview-cancel", "accept"):
                observe_import(driver, work, locale, route, mode)
                print(f"PASS: regular {route} import {locale} {mode}", flush=True)
        for mode in ("accept", "collision"):
            observe_save(driver, work, locale, mode)
            print(f"PASS: regular text save {locale} {mode}", flush=True)


def ci_workspace():
    require(os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted",
            "requires-github-hosted-aqua")
    root = Path(os.environ["RUNNER_TEMP"])
    require(root.is_absolute() and root.is_dir(), "runner-workspace")
    return root.resolve() / "rustriva-macos-native-pickers"


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--ci-preflight", action="store_true")
    modes.add_argument("--ci-exercise", type=Path, metavar="BINARY")
    modes.add_argument("--isolated-session", type=Path, metavar="BINARY")
    args = parser.parse_args()
    eligible()
    if args.isolated_session:
        with tempfile.TemporaryDirectory(prefix="rustriva-macos-native-pickers-") as directory:
            work = Path(directory).resolve()
            controller = build_controller(work)
            status = preflight(controller)
            if status != "ready":
                return 77
            exercise(controller, args.isolated_session.resolve(strict=True), work)
        return 0

    work = ci_workspace()
    if args.ci_preflight:
        work.mkdir(mode=0o700)
        ready = False
        try:
            controller = build_controller(work)
            ready = preflight(controller) == "ready"
            if ready:
                (work / "controller.sha256").write_text(digest(controller), encoding="ascii")
            with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="ascii") as output:
                output.write(f"ready={'true' if ready else 'false'}\n")
        finally:
            if not ready:
                shutil.rmtree(work)
        if not ready:
            print("SKIP: regular native pickers require an eligible controller and Aqua session")
    else:
        require(work.is_dir() and not work.is_symlink(), "runner-workspace")
        controller = work / "macos-picker-controller"
        try:
            require(controller.is_file() and not controller.is_symlink()
                    and digest(controller) == (work / "controller.sha256").read_text(encoding="ascii"),
                    "runner-controller")
            exercise(controller, args.ci_exercise.resolve(strict=True), work)
        finally:
            shutil.rmtree(work)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Failure as error:
        sys.exit(f"FAIL: macOS native picker stage {error}")
    except (OSError, KeyError, ValueError, sqlite3.Error, subprocess.TimeoutExpired) as error:
        sys.exit(f"FAIL: macOS native picker infrastructure ({type(error).__name__})")
