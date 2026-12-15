"""Exercise the extracted Windows preview through two normal, visible launches.

The hidden --check-recovery-seed command prepares a committed profile 1 graph
with two windows, selected tabs, pins, and a group, then exits at its recovery
checkpoint. Only that graph is installed in the synthetic regular profile.
Both measured launches take no arguments. The driver sends Windows messages
only to their own windows and compares the stored graph after each clean exit.
The listener observes the one loopback origin present in the fixture.
"""

import argparse
import asyncio
from contextlib import ExitStack, asynccontextmanager, closing
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import platform
import runpy
import sqlite3
import sys


SEED_TIMEOUT = 55
WINDOW_TIMEOUT = 35
EXIT_TIMEOUT = 10
TITLES = ("Rustriva \u00b7 1 / 1", "Rustriva \u00b7 1 / 2")


class CheckFailed(Exception):
    """Fixed diagnostics keep profile paths and fixture data out of the logs."""


def require(condition, message):
    if not condition:
        raise CheckFailed(message)


class Windows:
    def __init__(self):
        self.user = ctypes.WinDLL("user32", use_last_error=True)
        self.dwm = ctypes.WinDLL("dwmapi")
        hwnd, dword, boolean = wintypes.HWND, wintypes.DWORD, wintypes.BOOL
        self.callback = ctypes.WINFUNCTYPE(boolean, hwnd, wintypes.LPARAM)
        self.user.EnumWindows.argtypes = [self.callback, wintypes.LPARAM]
        self.user.GetWindowThreadProcessId.argtypes = [hwnd, ctypes.POINTER(dword)]
        self.user.GetWindowThreadProcessId.restype = dword
        self.user.GetWindowTextW.argtypes = [hwnd, wintypes.LPWSTR, ctypes.c_int]
        self.user.IsWindowVisible.argtypes = self.user.IsIconic.argtypes = [hwnd]
        self.user.GetClientRect.argtypes = [hwnd, ctypes.POINTER(wintypes.RECT)]
        self.user.MonitorFromWindow.argtypes = [hwnd, dword]
        self.user.MonitorFromWindow.restype = wintypes.HMONITOR
        message = [hwnd, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
        self.user.PostMessageW.argtypes = message
        self.user.SendMessageTimeoutW.argtypes = message + [
            wintypes.UINT, wintypes.UINT, ctypes.POINTER(ctypes.c_size_t),
        ]
        self.user.SendMessageTimeoutW.restype = wintypes.LPARAM
        self.dwm.DwmGetWindowAttribute.argtypes = [hwnd, dword, ctypes.c_void_p, dword]

    def owner(self, hwnd):
        pid = wintypes.DWORD()
        self.user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        return pid.value

    def title(self, hwnd):
        title = ctypes.create_unicode_buffer(128)
        self.user.GetWindowTextW(hwnd, title, len(title))
        return title.value

    def visible(self, hwnd):
        rect, cloaked = wintypes.RECT(), wintypes.DWORD()
        return (self.user.IsWindowVisible(hwnd) and not self.user.IsIconic(hwnd)
                and self.user.GetClientRect(hwnd, ctypes.byref(rect))
                and rect.right > rect.left and rect.bottom > rect.top
                and self.user.MonitorFromWindow(hwnd, 0)  # MONITOR_DEFAULTTONULL
                and self.dwm.DwmGetWindowAttribute(
                    hwnd, 14, ctypes.byref(cloaked), ctypes.sizeof(cloaked),  # DWMWA_CLOAKED
                ) == 0 and not cloaked.value)

    def visible_windows(self, pid):
        windows = []

        @self.callback
        def visit(hwnd, _):
            if self.owner(hwnd) == pid:
                windows.append(hwnd)
            return True

        require(self.user.EnumWindows(visit, 0), "Cannot enumerate the current Windows desktop.")
        visible = [(self.title(hwnd), hwnd) for hwnd in windows if self.visible(hwnd)]
        matches = [(title, hwnd) for title, hwnd in visible if title in TITLES]
        require(len(matches) == len(dict(matches)), "Duplicate regular Rustriva window.")
        return dict(matches)

    def responds(self, hwnd, pid, title):
        result = ctypes.c_size_t()
        # WM_NULL with SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT.
        return (self.owner(hwnd) == pid and self.title(hwnd) == title
                and self.user.SendMessageTimeoutW(hwnd, 0, 0, 0, 0x23, 300, ctypes.byref(result)))

    def close(self, hwnd, pid, title):
        require(self.owner(hwnd) == pid and self.title(hwnd) == title,
                "Regular Rustriva window disappeared before close.")
        require(self.user.PostMessageW(hwnd, 0x0010, 0, 0), "Cannot post WM_CLOSE.")


@asynccontextmanager
async def launch(harness, command, cwd, environment):
    with ExitStack() as stack:
        job = harness["WindowsJob"](stack)
        reader = await job.start(command, cwd, environment, stack, harness["Helpers"]())
        output = asyncio.create_task(harness["drain"](reader))
        try:
            yield job, output
        finally:
            try:
                accounting = harness["JobAccounting"]()
                if job.query(1, accounting).active:  # JobObjectBasicAccountingInformation
                    job.stop()
                    async with asyncio.timeout(EXIT_TIMEOUT):
                        while job.query(1, accounting).active:
                            await asyncio.sleep(0.05)
            finally:
                output.cancel()
                await asyncio.gather(output, return_exceptions=True)


async def seed(harness, exe, port, seed_dir, environment):
    try:
        async with launch(harness, [exe, "--check-recovery-seed", str(port)],
                          seed_dir, environment) as (job, output):
            async with asyncio.timeout(SEED_TIMEOUT):
                code = await job.wait()
                require(code == 73 and (await output).strip() == b"COMMITTED",
                        "The synthetic seed did not reach its committed checkpoint.")
    except TimeoutError:
        raise CheckFailed("The synthetic seed or its cleanup timed out.") from None


async def regular_launch(harness, native, exe, cwd, environment):
    import _winapi

    async with launch(harness, [exe], cwd, environment) as (job, _):
        try:
            async with asyncio.timeout(WINDOW_TIMEOUT):
                while True:
                    require(_winapi.WaitForSingleObject(job.process, 0) == _winapi.WAIT_TIMEOUT,
                            "Regular launch exited before its windows became responsive.")
                    windows = native.visible_windows(job.pid)
                    if windows.keys() == set(TITLES) and all(
                        native.responds(hwnd, job.pid, title) for title, hwnd in windows.items()
                    ):
                        break
                    await asyncio.sleep(0.1)
        except TimeoutError:
            raise CheckFailed("The two visible regular windows did not become responsive.") from None

        try:
            async with asyncio.timeout(EXIT_TIMEOUT):
                for title in reversed(TITLES):
                    hwnd = windows[title]
                    native.close(hwnd, job.pid, title)
                    while native.owner(hwnd) == job.pid:
                        await asyncio.sleep(0.05)
                require(await job.wait() == 0, "Regular launch did not exit cleanly after WM_CLOSE.")
        except TimeoutError:
            raise CheckFailed("Regular windows did not close in time.") from None


def read_graph(graph):
    database = graph / "profile.sqlite"
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True, timeout=2)) as db:
        require(db.execute("PRAGMA quick_check").fetchall() == [("ok",)],
                "Synthetic desktop database failed its integrity check.")
        require(not db.execute("PRAGMA foreign_key_check").fetchall(),
                "Synthetic desktop graph contains dangling references.")
        row = db.execute("SELECT id, identity, revision, high_water, active FROM profile").fetchone()
        require(row and row[0] == (1).to_bytes(16, "big") and row[2] > 0 and row[4] in (1, 2),
                "Expected a committed regular profile 1 graph.")
        # The foreground window may change as Windows opens or closes it.
        # Preserve its valid reference above and compare the other logical rows.
        return (
            row[1], row[3],
            db.execute("SELECT id, position, issued, language, compact, active "
                       "FROM windows ORDER BY position").fetchall(),
            db.execute("SELECT window_id, id, position, name, selected "
                       "FROM workspaces ORDER BY window_id, position").fetchall(),
            db.execute("SELECT window_id, workspace, id, position, name, color, collapsed "
                       "FROM tab_groups ORDER BY window_id, workspace, position").fetchall(),
            db.execute("SELECT window_id, workspace, id, position, address, pinned, group_id "
                       "FROM tabs ORDER BY window_id, workspace, position").fetchall(),
        )


def verify_seed(graph, port):
    _, high_water, windows, workspaces, groups, tabs = graph
    require(high_water == 2 and [(r[0], r[1]) for r in windows] == [(1, 0), (2, 1)],
            "Synthetic seed did not contain both ordered windows.")
    require(workspaces == [(1, 1, 0, "Personal", 5), (2, 1, 0, "Personal", 3)]
            and groups == [(1, 1, 4, 0, "Study", "green", 0)],
            "Synthetic seed did not contain the expected workspace selections and group.")
    address = f"http://127.0.0.1:{port}/same"
    require(tabs == [(1, 1, 2, 0, address, 1, None), (1, 1, 3, 1, address, 0, 4),
                     (1, 1, 5, 2, address, 0, None), (2, 1, 2, 0, address, 1, None),
                     (2, 1, 3, 1, address, 0, None)],
            "Synthetic seed did not contain the expected ordered duplicate tabs and pins.")


async def check(exe, scratch, harness):
    shared = harness["shared"]
    environment = shared.environment(scratch)
    seed_dir = scratch / "tmp" / "rustriva-recovery-package"
    seed_dir.mkdir()
    profile = Path(environment["LOCALAPPDATA"]) / "Rustriva" / "Preview-0.2"
    fixture = shared.Fixture()
    native = Windows()
    async with await asyncio.start_server(fixture.accept, shared.LOOPBACK, 0, limit=4096) as server:
        port = server.sockets[0].getsockname()[1]
        await fixture.control(port)
        await seed(harness, exe, port, seed_dir, environment)
        source = seed_dir / "Desktop-0.4"
        expected = read_graph(source)
        verify_seed(expected, port)
        profile.mkdir(parents=True)
        graph = profile / source.name
        require(source.resolve().is_relative_to(scratch) and graph.resolve().is_relative_to(scratch),
                "Synthetic desktop graph is outside the temporary home.")
        source.rename(graph)
        for _ in range(2):
            await regular_launch(harness, native, exe, scratch, environment)
            require((profile / "WebView").is_dir(), "Regular launch did not use the synthetic home.")
            require(read_graph(graph) == expected, "Regular launch changed the synthetic desktop graph.")
        await fixture.control(port)
    await asyncio.gather(*fixture.pending)
    require((fixture.connections, fixture.requests, fixture.controls, fixture.failed) == (2, 2, 2, False),
            "Expected two listener controls and zero browser connections or requests.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("executable", type=Path)
    args = parser.parse_args()
    require(sys.platform == "win32" and platform.machine().lower() in ("amd64", "x86_64")
            and sys.version_info >= (3, 11), "Expected Windows x64 and Python 3.11 or later.")
    exe = args.executable.resolve()
    require(exe.is_file() and exe.suffix.lower() == ".exe", "Expected an extracted Windows executable.")
    harness = runpy.run_path(str(Path(__file__).resolve().parents[1] / "bench" / "restore_workload.py"))
    startup = harness["startup"]
    checksum = startup.digest(exe)
    with startup.temporary_profile() as directory:
        scratch = Path(directory).resolve(strict=True)
        asyncio.run(check(str(exe), scratch, harness))
    require(not os.path.lexists(scratch), "The synthetic home was not removed.")
    require(startup.digest(exe) == checksum, "The extracted executable changed during the check.")
    print(json.dumps({
        "status": "pass", "binary_sha256": checksum, "launches_without_arguments": 2,
        "responsive_windows_per_launch": 2, "clean_window_closes": 4, "clean_process_exits": 2,
        "matching_profile_readbacks": 2, "saved_workspaces": 2, "saved_tabs": 5,
        "listener_controls": 2, "browser_loopback_connections": 0, "browser_loopback_requests": 0,
        "temporary_home_removed": True,
    }, sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except CheckFailed as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, EOFError, ValueError, sqlite3.Error, ctypes.ArgumentError):
        sys.exit("FAIL: Cannot complete Windows setup, profile readback, or cleanup.")
