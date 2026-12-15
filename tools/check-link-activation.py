"""Verify Windows cold and warm explicit links in disposable regular profiles."""

import argparse
import asyncio
from contextlib import closing
import json
import os
from pathlib import Path
import runpy
import sqlite3
import sys


ROOT = Path(__file__).resolve().parent
ALLOWED = (b"/cold", b"/warm")
OWNER_TITLE = "Rustriva \u00b7 1 / 1"
BODY = b'<!doctype html><title>Link fixture</title><link rel="icon" href="data:,">'


class Fixture:
    def __init__(self):
        self.requests = []
        self.failed = False

    async def serve(self, reader, writer):
        try:
            if not (first := await asyncio.wait_for(reader.readline(), 3)):
                return
            headers = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 3)
            method, path, _ = first.rstrip(b"\r\n").split(b" ")
            self.requests.append(path)
            self.failed |= method != b"GET" or b"cookie:" in headers.lower()
            writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n"
                         b"Content-Length: %d\r\n\r\n" % len(BODY) + BODY)
            await writer.drain()
        except (ValueError, asyncio.IncompleteReadError, OSError):
            self.failed = True
        finally:
            writer.close()


async def wait_for(ready, limit):
    async with asyncio.timeout(limit):
        while not (value := ready()):
            await asyncio.sleep(.1)
    return value


async def exercise(binary, scratch, harness, interop):
    require = interop["require"]
    launch = interop["launch"]
    native = interop["Windows"]()
    fixture = Fixture()
    async with await asyncio.start_server(fixture.serve, "127.0.0.1", 0, limit=4096) as server:
        origin = f"http://127.0.0.1:{server.sockets[0].getsockname()[1]}"

        def link(path):
            return [binary, "--profile", "1", "--open", origin + path.decode("ascii")]

        for denied in (False, True):
            home = scratch / ("denied" if denied else "allowed")
            home.mkdir()
            env = harness["shared"].environment(home)
            appdata = Path(env["LOCALAPPDATA"])
            blocked = dict(env, RUSTRIVA_MANAGED_POLICY="external=deny")
            if denied:
                # The sender must respect policy even when the profile does not exist.
                async with launch(harness, link(b"/sender-blocked"), home, blocked) as (job, _):
                    require(await asyncio.wait_for(job.wait(), 10) != 0, "Sender ignored policy.")
                require(not (appdata / "Rustriva").exists(), "Denied sender created a profile.")
            command = [binary] if denied else link(ALLOWED[0])
            async with launch(harness, command, home, blocked if denied else env) as (owner, _):
                def ready():
                    hwnd = native.visible_windows(owner.pid).get(OWNER_TITLE)
                    return hwnd if hwnd and native.responds(hwnd, owner.pid, OWNER_TITLE) else None

                hwnd = await wait_for(ready, 35)
                if not denied:
                    await wait_for(lambda: ALLOWED[0] in fixture.requests, 20)
                path = b"/receiver-blocked" if denied else ALLOWED[1]
                async with launch(harness, link(path), home, env) as (sender, _):
                    code = await asyncio.wait_for(sender.wait(), 15)
                    require((code == 0) != denied, "Unexpected warm activation outcome.")
                    require(not native.visible_windows(sender.pid), "Sender created a second window.")
                if not denied:
                    await wait_for(lambda: path in fixture.requests, 20)
                require(ready() == hwnd, "The owning window was replaced.")
                native.close(hwnd, owner.pid, OWNER_TITLE)
                require(await asyncio.wait_for(owner.wait(), 12) == 0, "Owner failed to close.")
            graph = appdata / "Rustriva" / "Preview-0.2" / "Desktop-0.4"
            with closing(sqlite3.connect((graph / "profile.sqlite").as_uri() + "?mode=ro", uri=True)) as db:
                rows = db.execute("SELECT id, address FROM tabs ORDER BY position").fetchall()
                selected = db.execute("SELECT selected FROM workspaces").fetchone()[0]
                require(len({tab for tab, _ in rows}) == len(rows), "Tab identity was reused.")
                addresses = [url for _, url in rows if url is not None]
                expected = [] if denied else [origin + path.decode("ascii") for path in ALLOWED]
                require(addresses == expected and selected == rows[-1][0], "Saved link order or selection changed.")
        require(tuple(fixture.requests) == ALLOWED and not fixture.failed,
                "Unexpected fixture traffic.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("executable", type=Path)
    args = parser.parse_args()
    interop = runpy.run_path(str(ROOT / "check-package-launch.py"))
    try:
        interop["require"](sys.platform == "win32", "This check needs Windows.")
        binary = args.executable.resolve(strict=True)
        harness = runpy.run_path(str(ROOT.parent / "bench" / "restore_workload.py"))
        digest = harness["startup"].digest(binary)
        with harness["startup"].temporary_profile() as directory:
            scratch = Path(directory).resolve(strict=True)
            asyncio.run(exercise(str(binary), scratch, harness, interop))
        interop["require"](not os.path.lexists(scratch), "Temporary profiles remain.")
        interop["require"](harness["startup"].digest(binary) == digest, "Executable changed.")
        print(json.dumps({"status": "pass", "binary_sha256": digest, "cold": 1, "warm": 1,
                          "denied": 2, "fixture_gets": 2, "temporary_home_removed": True}))
    except interop["CheckFailed"] as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, sqlite3.Error, TimeoutError, ValueError):
        sys.exit("FAIL: Windows link fixture, native launch or profile readback.")


if __name__ == "__main__":
    main()
