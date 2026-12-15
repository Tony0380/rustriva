"""Reopen one synthetic native profile under candidate, previous and candidate.

Use Python 3.11+, trusted extracted Rustriva preview executables and a desktop
with WebView2 on Windows or AppKit on Apple silicon. The listener observes HTTP at the fixture origin only.
"""

import argparse
from contextlib import closing, contextmanager
import ctypes
from ctypes import wintypes as win
import hashlib
from http.client import HTTPConnection, HTTPException
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import sqlite3
import stat
import struct
import subprocess
import sys
import tempfile
from threading import Lock, Thread
import time


AMD64 = 0x8664
PROFILE = "Preview-0.4-Profile-2"
OWNER = (2).to_bytes(16, "big")
TITLES = {f"Rustriva \u00b7 2 / {number}" for number in (1, 2)}
SCHEMAS = {
    "Desktop-0.4": ("profile", "profile.lock", 0x52564453, 3),
    "Favorites": ("favorites", "favorites.lock", 0x52564641, 1),
    "History": ("history", "history.lock", 0x52564849, 1),
}
POLL = 0.05


class CheckFailed(Exception):
    """Diagnostics that contain no input paths or captured child output."""


def require(condition, message):
    if not condition:
        raise CheckFailed(message)


class JobPids(ctypes.Structure):
    _fields_ = [
        ("assigned", win.DWORD), ("count", win.DWORD), ("pids", ctypes.c_size_t * 256),
    ]


class JobLimits(ctypes.Structure):
    # JOBOBJECT_EXTENDED_LIMIT_INFORMATION, with its basic limits followed by
    # IO_COUNTERS and four SIZE_T memory fields. Only LimitFlags is set.
    _fields_ = [
        ("process_time", ctypes.c_int64), ("job_time", ctypes.c_int64),
        ("flags", win.DWORD), ("min_working_set", ctypes.c_size_t),
        ("max_working_set", ctypes.c_size_t), ("active_processes", win.DWORD),
        ("affinity", ctypes.c_size_t), ("priority", win.DWORD),
        ("scheduling", win.DWORD), ("io", ctypes.c_uint64 * 6),
        ("memory", ctypes.c_size_t * 4),
    ]


class OwnedJob:
    def __init__(self, native, handle):
        self.api = native.process_api
        self.kernel = native.kernel
        self.handle = handle
        self.processes = {}

    def track(self):
        listing = JobPids()
        require(self.kernel.QueryInformationJobObject(
            self.handle, 3, ctypes.byref(listing), ctypes.sizeof(listing), None,
        ) and listing.assigned == listing.count, "Cannot enumerate owned browser processes")
        for pid in listing.pids[:listing.count]:
            if pid in self.processes:
                continue
            try:
                process = self.api.OpenProcess(0x101000, False, pid)  # SYNCHRONIZE | QUERY_LIMITED_INFORMATION
            except OSError as error:
                if error.winerror == 87:  # Process exited after enumeration.
                    continue
                raise
            member = win.BOOL()
            queried = self.kernel.IsProcessInJob(process, self.handle, ctypes.byref(member))
            if queried and member.value:
                self.processes[pid] = process
            else:
                self.api.CloseHandle(process)
                require(queried, "Cannot verify membership of an owned browser process")
        return listing.count

    def exited(self):
        return self.track() == 0 and all(
            self.api.WaitForSingleObject(process, 0) == 0 for process in self.processes.values()
        )

    def wait(self, seconds):
        deadline = time.monotonic() + seconds
        while not self.exited():
            require(time.monotonic() < deadline, "Owned browser processes did not exit")
            time.sleep(POLL)

    def close(self):
        self.api.CloseHandle(self.handle)
        for process in self.processes.values():
            self.api.CloseHandle(process)


class Windows:
    def __init__(self):
        require(sys.platform == "win32", "Run on native Windows x64")
        import _winapi

        self.process_api = _winapi
        k = self.kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        u = self.user = ctypes.WinDLL("user32", use_last_error=True)
        self.window_callback = ctypes.WINFUNCTYPE(win.BOOL, win.HWND, win.LPARAM)
        pointer = ctypes.c_void_p
        apis = (
            (k.GetCurrentProcess, win.HANDLE, []),
            (k.IsWow64Process2, win.BOOL, [win.HANDLE, pointer, pointer]),
            (k.CreateJobObjectW, win.HANDLE, [pointer, win.LPCWSTR]),
            (k.SetInformationJobObject, win.BOOL, [win.HANDLE, ctypes.c_int, pointer, win.DWORD]),
            (k.QueryInformationJobObject, win.BOOL, [win.HANDLE, ctypes.c_int, pointer, win.DWORD, pointer]),
            (k.AssignProcessToJobObject, win.BOOL, [win.HANDLE, win.HANDLE]),
            (k.IsProcessInJob, win.BOOL, [win.HANDLE, win.HANDLE, pointer]),
            (k.TerminateJobObject, win.BOOL, [win.HANDLE, win.UINT]),
            (k.ResumeThread, win.DWORD, [win.HANDLE]),
            (u.EnumWindows, win.BOOL, [self.window_callback, win.LPARAM]),
            (u.GetWindowThreadProcessId, win.DWORD, [win.HWND, pointer]),
            (u.GetWindowTextW, ctypes.c_int, [win.HWND, win.LPWSTR, ctypes.c_int]),
            (u.GetClassNameW, ctypes.c_int, [win.HWND, win.LPWSTR, ctypes.c_int]),
            (u.IsWindowVisible, win.BOOL, [win.HWND]),
            (u.PostMessageW, win.BOOL, [win.HWND, win.UINT, win.WPARAM, win.LPARAM]),
        )
        for function, result, arguments in apis:
            function.restype, function.argtypes = result, arguments
        process, native = win.WORD(), win.WORD()
        require(k.IsWow64Process2(k.GetCurrentProcess(), ctypes.byref(process), ctypes.byref(native))
                and process.value == 0 and native.value == AMD64, "Run on native Windows x64")

    @contextmanager
    def launch(self, args, cwd, environment, scratch):
        import msvcrt

        k = self.kernel
        api = self.process_api
        job_handle = k.CreateJobObjectW(None, None)
        require(job_handle, "Cannot create owned process job")
        job = OwnedJob(self, job_handle)
        process, thread, assigned = None, None, False
        try:
            limits = JobLimits(flags=0x2000)  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            require(k.SetInformationJobObject(
                job_handle, 9, ctypes.byref(limits), ctypes.sizeof(limits),
            ), "Cannot configure owned process job")
            with (open(os.devnull, "rb") as stdin,
                  tempfile.TemporaryFile(dir=scratch) as stdout,
                  tempfile.TemporaryFile(dir=scratch) as stderr):
                handles = [msvcrt.get_osfhandle(stream.fileno()) for stream in (stdin, stdout, stderr)]
                startup = subprocess.STARTUPINFO(
                    dwFlags=subprocess.STARTF_USESTDHANDLES | subprocess.STARTF_USESHOWWINDOW,
                    wShowWindow=subprocess.SW_HIDE, hStdInput=handles[0], hStdOutput=handles[1],
                    hStdError=handles[2], lpAttributeList={"handle_list": handles},
                )
                try:
                    for handle in handles:
                        os.set_handle_inheritable(handle, True)
                    # Attach before the browser can start WebView2 or any other child.
                    process, thread, pid, _ = api.CreateProcess(
                        str(args[0]), subprocess.list2cmdline(args), None, None, True,
                        0x4, environment, str(cwd), startup,  # CREATE_SUSPENDED
                    )
                finally:
                    for handle in handles:
                        os.set_handle_inheritable(handle, False)
                require(k.AssignProcessToJobObject(job_handle, process), "Cannot own the browser process tree")
                assigned = True
                require(k.ResumeThread(thread) == 1, "Cannot resume owned browser")
                yield process, pid, job, stdout, stderr
        finally:
            try:
                if assigned and not job.exited():
                    require(k.TerminateJobObject(job_handle, 1), "Cannot terminate owned browser job")
                    job.wait(8)
                elif process is not None and not assigned:
                    if api.WaitForSingleObject(process, 0) == api.WAIT_TIMEOUT:
                        api.TerminateProcess(process, 1)
                    require(api.WaitForSingleObject(process, 8000) == 0, "Suspended browser did not exit")
            finally:
                if thread is not None:
                    api.CloseHandle(thread)
                if process is not None:
                    api.CloseHandle(process)
                job.close()

    def wait_for_exit(self, process, job, seconds):
        api = self.process_api
        deadline = time.monotonic() + seconds
        while api.WaitForSingleObject(process, 50) == api.WAIT_TIMEOUT:
            require(time.monotonic() < deadline, "Browser did not exit within its deadline")
            job.track()
        code = api.GetExitCodeProcess(process)
        require(code == 0, f"Browser exit was unsuccessful (code {code})")

    def windows(self, pid):
        found = {}
        extras = []
        u = self.user

        @self.window_callback
        def examine(handle, _):
            owner = win.DWORD()
            u.GetWindowThreadProcessId(handle, ctypes.byref(owner))
            if owner.value == pid:
                title = ctypes.create_unicode_buffer(80)
                u.GetWindowTextW(handle, title, len(title))
                if title.value in TITLES and title.value not in found:
                    found[title.value] = handle
                elif title.value in TITLES or u.IsWindowVisible(handle):
                    window_class = ctypes.create_unicode_buffer(80)
                    u.GetClassNameW(handle, window_class, len(window_class))
                    # Tao's untitled event target can have the visible style.
                    if title.value or window_class.value != "Tao Thread Event Target":
                        extras.append(handle)
            return True

        require(u.EnumWindows(examine, 0), "Cannot enumerate native windows")
        require(not extras, "Unexpected window owned by the browser")
        return found

    def close_windows(self, process, pid, job):
        deadline = time.monotonic() + 20
        handles, stable_since = {}, time.monotonic()
        api = self.process_api
        while time.monotonic() < deadline:
            require(api.WaitForSingleObject(process, 0) == api.WAIT_TIMEOUT,
                    "Browser exited before a native close")
            job.track()
            current = self.windows(pid)
            now = time.monotonic()
            if current != handles:
                handles, stable_since = current, now
            if handles.keys() == TITLES and now - stable_since >= 0.8:
                break
            time.sleep(POLL)
        else:
            raise CheckFailed("The two expected restored windows did not appear")
        # A normal OS close suspends windows. It sends no app command or consent.
        for handle in handles.values():
            owner = win.DWORD()
            self.user.GetWindowThreadProcessId(handle, ctypes.byref(owner))
            require(owner.value == pid and self.user.PostMessageW(handle, 0x0010, 0, 0),
                    "Cannot send WM_CLOSE to a restored window")


class FixtureHandler(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *_):
        pass

    def log_error(self, message, *_):
        if message.startswith("Request timed out"):
            self.server.record("unexpected")

    def handle(self):
        # An idle speculative WebKit connection is not an HTTP request.
        try:
            first = self.rfile.peek(1)
        except (ConnectionAbortedError, ConnectionResetError, TimeoutError):
            return
        if first:
            super().handle()

    def do_GET(self):
        if self.headers.get_all("Host") != [f"127.0.0.1:{self.server.server_port}"] or "Cookie" in self.headers:
            self.send_error(400)
            return
        if self.path == self.server.control_path:
            self.server.record("controls")
            body = b"ready"
        elif self.path == "/favorite":
            self.server.record("pages")
            body = (b'<!doctype html><title>Synthetic favorite</title>'
                    b'<link rel="icon" href="data:,"><input aria-label="Test control">')
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def send_error(self, code, message=None, explain=None):
        self.server.record("unexpected")
        super().send_error(code)


class Fixture(ThreadingHTTPServer):
    daemon_threads = False
    allow_reuse_address = False

    def __init__(self):
        self.control_path = "/check-" + os.urandom(16).hex()
        self.pages = self.controls = self.unexpected = 0
        self.lock = Lock()
        super().__init__(("127.0.0.1", 0), FixtureHandler)

    def record(self, name):
        with self.lock:
            setattr(self, name, getattr(self, name) + 1)

    def handle_error(self, *_):
        self.record("unexpected")

    def verify(self, controls):
        # Each control is sent after the owned browser has exited. Closing
        # the server joins outstanding handlers before the final count.
        with closing(HTTPConnection("127.0.0.1", self.server_port, timeout=5)) as client:
            client.request("GET", self.control_path)
            with client.getresponse() as response:
                require(response.status == 200 and response.read(6) == b"ready",
                        "Fixture listener failed its control")
        with self.lock:
            require((self.pages, self.controls, self.unexpected) == (2, controls, 0),
                    f"Unexpected fixture HTTP count (pages={self.pages}, controls={self.controls}, "
                    f"unexpected={self.unexpected})")


@contextmanager
def listener():
    with Fixture() as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join(timeout=3)
            require(not worker.is_alive(), "Fixture listener did not stop")


@contextmanager
def workspace():
    parent = Path(tempfile.gettempdir()).resolve(strict=True)
    root = Path(tempfile.mkdtemp(prefix="rustriva-rollback-", dir=parent))
    try:
        yield root
    finally:
        require(root.resolve() == root and root.parent == parent, "Scratch directory moved")
        deadline = time.monotonic() + 8
        while root.exists():
            try:
                shutil.rmtree(root)
            except OSError as error:
                if getattr(error, "winerror", None) not in (5, 32, 145) or time.monotonic() >= deadline:
                    raise CheckFailed("Cannot clean up the owned rollback workspace") from None
                time.sleep(0.1)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def copy_binary(source, root, target):
    if target == "macos-arm64":
        expected = b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01"
        with source.open("rb") as stream:
            require(stream.read(8) == expected, "Input is not an Apple silicon executable")
        if root is None:
            return source, sha(source)
        # Preserve the bundle of the tested candidate. The earlier baseline may be a raw build.
        if source.parent.name == "MacOS" and source.parent.parent.name == "Contents":
            app = source.parent.parent.parent
            binary = root / app.name / source.relative_to(app)
            shutil.copytree(app, root / app.name)
        else:
            root.mkdir()
            binary = root / source.name
            shutil.copy2(source, binary)
        digest = sha(source)
        require(sha(binary) == digest, "Executable copy hash mismatch")
        return binary, digest
    with source.open("rb") as stream:
        dos = stream.read(64)
        require(len(dos) == 64 and dos.startswith(b"MZ"), "Input is not a Windows x64 executable")
        stream.seek(struct.unpack_from("<I", dos, 60)[0])
        pe = stream.read(26)
        require(len(pe) == 26 and pe[:6] == b"PE\0\0" + struct.pack("<H", AMD64)
                and pe[24:] == b"\x0b\x02"
                and (int.from_bytes(pe[22:24], "little") & 0x2002) == 2,
                "Input is not a Windows x64 executable")
        stream.seek(0)
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if root is None:
            return source, digest
        stream.seek(0)
        root.mkdir()
        binary = root / "rustriva.exe"
        with binary.open("xb") as target:
            shutil.copyfileobj(stream, target)
    require(sha(binary) == digest, "Executable copy hash mismatch")
    return binary, digest


@contextmanager
def database(profile, family):
    basename, lock, app_id, version = SCHEMAS[family]
    directory = profile / family
    path = directory / (basename + ".sqlite")
    require({entry.name for entry in directory.iterdir()} == {path.name, lock},
            f"{family} store has a missing file or pending journal")
    for entry in (directory, path, directory / lock):
        attrs = entry.lstat()
        require(not stat.S_ISLNK(attrs.st_mode)
                and not (getattr(attrs, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
                and attrs.st_size <= 8 * 1024 * 1024,
                f"{family} store has an unexpected file")
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
        db.execute("PRAGMA trusted_schema = OFF")
        db.set_progress_handler(lambda: 1, 2_000_000)
        require(db.execute("PRAGMA application_id").fetchone() == (app_id,)
                and db.execute("PRAGMA user_version").fetchone() == (version,),
                f"{family} schema is incompatible with this rollback check")
        require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
                and not db.execute("PRAGMA foreign_key_check").fetchone(),
                f"{family} store failed SQLite integrity checks")
        yield db, path, directory / lock


def read_graph(profile):
    with database(profile, "Desktop-0.4") as (db, _, lock):
        state = {
            "schema": db.execute("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY name").fetchall(),
            "windows": db.execute("SELECT * FROM windows ORDER BY position").fetchall(),
            "workspaces": db.execute("SELECT * FROM workspaces ORDER BY window_id, position").fetchall(),
            "tab_groups": db.execute(
                "SELECT * FROM tab_groups ORDER BY window_id, workspace, position",
            ).fetchall(),
            "tabs": db.execute("SELECT * FROM tabs ORDER BY window_id, workspace, position").fetchall(),
            "lock": sha(lock),
        }
        receipts = db.execute("SELECT * FROM receipts ORDER BY revision").fetchall()
        owners = db.execute("SELECT id, identity, high_water, active, revision, history FROM profile").fetchall()
        require(len(owners) == 1, "Expected one graph owner")
        owner, identity, high_water, active, revision, history = owners[0]
        state["owner"] = (owner, identity, high_water)
        require(owner == OWNER and len(receipts) == revision
                and all(row[2] == index for index, row in enumerate(receipts, 1)),
                "Graph owner or receipt sequence changed")
        # Match the durable receipt chain so the final close is covered too.
        chain = hashlib.sha256(b"Rustriva desktop receipts v1" + owner + identity)
        for (sql,) in db.execute("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name"):
            chain.update(sql.encode("utf-8") + b"\0")
        digest = chain.digest()
        for _, intent, number, request in receipts:
            digest = hashlib.sha256(digest + number.to_bytes(8, "big") + intent + request).digest()
        require(digest == history, "Desktop receipt chain failed validation")
        return state, active, receipts


def read_collections(profile, url):
    digests = {}
    for family, table, count in (("Favorites", "favorites", 1), ("History", "visits", 2)):
        with database(profile, family) as (db, path, lock):
            owners = db.execute("SELECT profile FROM collection").fetchall()
            entries = db.execute(f"SELECT url FROM {table} ORDER BY id").fetchall()
            require(owners == [(OWNER,)] and entries == [(url,)] * count,
                    f"{family} synthetic entries changed")
            digests[family] = (sha(path), sha(lock))
    return digests


def run_browser(native, binary, args, cwd, environment, root, *, seed=False):
    with native.launch([binary, *args], cwd, environment, root) as (process, pid, job, stdout, stderr):
        if not seed:
            native.close_windows(process, pid, job)
        native.wait_for_exit(process, job, 60 if seed else 15)
        job.wait(15)
        expected = b"DESKTOP SAVED\n" if seed else b""
        stdout.seek(0)
        stderr.seek(0)
        require(stdout.read(len(expected) + 1) == expected and not stderr.read(1),
                "Browser emitted unexpected output")


def mac_run_browser(binary, args, cwd, environment, root, *, seed=False):
    helper = root / "window-check"
    if not helper.is_file():
        subprocess.run(["swiftc", "-o", helper, Path(__file__).with_name("rollback-window.swift")],
                       check=True, timeout=90, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    with subprocess.Popen([binary, *args], cwd=cwd, env=environment, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True) as process:
        try:
            if not seed:
                subprocess.run([helper, str(process.pid)], check=True, timeout=20,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            output, error = process.communicate(timeout=60 if seed else 15)
            require(process.returncode == 0 and not error and output == (b"DESKTOP SAVED\n" if seed else b""),
                    "AppKit fixture failed to exit cleanly")
        finally:
            if process.poll() is None:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.communicate(timeout=15)
    deadline = time.monotonic() + 15
    while True:
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            break
        if time.monotonic() >= deadline:
            os.killpg(process.pid, signal.SIGKILL)
            raise CheckFailed("Owned AppKit process group did not drain normally")
        time.sleep(POLL)


def check(native, previous, candidate, target, *, installed=False):
    runner = run_browser if target == "windows-x64" else lambda _, *args, **kw: mac_run_browser(*args, **kw)
    with workspace() as root:
        old, old_hash = copy_binary(previous, root / "previous", target)
        new, new_hash = copy_binary(candidate, None if installed else root / "candidate", target)
        require(old_hash != new_hash, "Previous and candidate must be distinct builds")
        home, temp = root / "home", root / "temp"
        home.mkdir()
        temp.mkdir()
        seed = temp / "rustriva-recovery-seed"
        seed.mkdir()
        system = ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "PROGRAMDATA", "PROGRAMFILES",
                  "PROGRAMFILES(X86)", "PROGRAMW6432", "COMSPEC")
        environment = {name: os.environ[name] for name in system if name in os.environ}
        environment.update({name: str(home) for name in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA")})
        environment.update(TEMP=str(temp), TMP=str(temp))
        if target == "macos-arm64":
            environment.update(CFFIXED_USER_HOME=str(home), TMPDIR=str(temp) + "/")
        with listener() as fixture:
            runner(native, old, ["--check-desktop-seed", str(fixture.server_port)],
                   seed, environment, root, seed=True)
            fixture.verify(1)
            url = f"http://127.0.0.1:{fixture.server_port}/favorite"
            data = home if target == "windows-x64" else home / "Library" / "Application Support"
            profile = data / "Rustriva" / PROFILE
            profile.mkdir(parents=True)
            for family in SCHEMAS:
                # Carry only app-owned state into the regular profile.
                (seed / PROFILE / family).rename(profile / family)
            graph, active, receipts = read_graph(profile)
            require(len(graph["windows"]) == 2 and len(graph["tabs"]) == 50
                    and len(graph["workspaces"]) == 3 and len(graph["tab_groups"]) == 1
                    and len(receipts) > 0, "Predecessor did not seed the expected desktop graph")
            collections = read_collections(profile, url)
            rounds = []
            for index, (role, binary) in enumerate((("candidate", new), ("previous", old), ("candidate", new)), 1):
                try:
                    runner(native, binary, ["--profile", "2"], home, environment, root)
                    restored, focused, kept = read_graph(profile)
                    require(restored == graph and kept[:len(receipts)] == receipts,
                            "Desktop graph or existing receipts changed")
                    require(read_collections(profile, url) == collections, "Favorites or history bytes changed")
                    fixture.verify(index + 1)
                except CheckFailed as error:
                    raise CheckFailed(f"Round {index} ({role}). {error}") from None
                except (OSError, sqlite3.Error, HTTPException, ValueError):
                    raise CheckFailed(f"Round {index} ({role}) could not read the profile or fixture") from None
                rounds.append({
                    "build": role, "windows": len(TITLES), "exit_code": 0,
                    "close": "WM_CLOSE" if target == "windows-x64" else "AppKit terminate",
                    "graph_unchanged": True, "favorites_unchanged": True, "history_unchanged": True,
                    "focus_changed": focused != active, "new_receipts": len(kept) - len(receipts),
                    "new_fixture_requests": 0,
                })
                active, receipts = focused, kept
        require((fixture.pages, fixture.controls, fixture.unexpected) == (2, 4, 0), "Unexpected fixture traffic")
        require(sha(old) == sha(previous) == old_hash and sha(new) == sha(candidate) == new_hash,
                "An input executable changed during the check")
    return {
        "version": 1, "platform": target,
        "previous_sha256": old_hash, "candidate_sha256": new_hash,
        "schema_versions": {family: spec[3] for family, spec in SCHEMAS.items()},
        "seed_build": "previous", "installed_candidate": installed,
        "windows": 2, "tabs": 50, "favorites": 1, "history_visits": 2,
        "http_scope": "fixture origin only", "seed_fixture_requests": 2,
        "listener_control_requests": 4, "rounds": rounds,
        "owned_processes_exited": True, "cleanup": True,
    }


def write_report(path, report):
    pending = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="ascii", dir=path.parent, prefix=".rustriva-rollback-",
            suffix=".tmp", delete=False,
        ) as output:
            pending = Path(output.name)
            json.dump(report, output, indent=2)
            output.write("\n")
        # Windows rename fails if the destination appeared during the drill.
        pending.rename(path)
        pending = None
    finally:
        if pending is not None:
            pending.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("previous", "candidate", "output_json"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--installed-candidate", action="store_true",
                        help="launch the already qualified installed candidate in place with a disposable profile")
    args = parser.parse_args()
    require(sys.version_info >= (3, 11), "Use Python 3.11 or later")
    require(not os.path.lexists(args.output_json) and args.output_json.parent.is_dir(),
            "Choose a new report file in an existing directory")
    if sys.platform == "win32":
        native, target = Windows(), "windows-x64"
    else:
        require(sys.platform == "darwin" and platform.machine() == "arm64", "Use a native desktop runner")
        native, target = None, "macos-arm64"
    report = check(native, args.previous.resolve(strict=True), args.candidate.resolve(strict=True),
                   target, installed=args.installed_candidate)
    write_report(args.output_json, report)
    print("PASS: candidate, previous and candidate reopened the same profile with zero fixture requests")


if __name__ == "__main__":
    try:
        main()
    except CheckFailed as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, sqlite3.Error, HTTPException, ValueError):
        sys.exit("FAIL: rollback check could not access its executable, workspace, listener or store")
    except KeyboardInterrupt:
        sys.exit("FAIL: rollback check interrupted")
