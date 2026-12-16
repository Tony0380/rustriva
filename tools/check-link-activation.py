"""Verify Windows cold and warm explicit links in disposable regular profiles."""

import argparse
import asyncio
from collections import Counter
from contextlib import closing, contextmanager
from http.server import ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import runpy
import select
import socket
import sqlite3
import sys
from threading import Lock, Thread
import time


ROOT = Path(__file__).resolve().parent
ALLOWED = ("/cold", "/warm")
OWNER_TITLE = "Rustriva \u00b7 1 / 1"
BODY = b'<!doctype html><title>Link fixture</title><link rel="icon" href="data:,">'
MAX_SCENARIO_IDLE = 120
OWNER_DRAIN = 1.5


spec = importlib.util.spec_from_file_location("profiles", ROOT / "check-profiles.py")
profiles = importlib.util.module_from_spec(spec)
spec.loader.exec_module(profiles)


class Fixture(ThreadingHTTPServer):
    daemon_threads = False

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.lock = Lock()
        self.requests = []
        self.counts = Counter()
        self.failures = Counter()
        self.cycle = None
        self.cycles = {}

    def get_request(self):
        connection, address = super().get_request()
        with self.lock:
            self.cycles[connection] = self.cycle
        return connection, address

    def close_request(self, request):
        with self.lock:
            self.cycles.pop(request, None)
        super().close_request(request)

    def begin_cycle(self):
        with self.lock:
            self.cycle = BrowserCycle()

    def end_cycle(self):
        with self.lock:
            if self.cycle.exited is None:
                self.cycle.exited = time.monotonic()

    @contextmanager
    def owner_cycle(self):
        self.begin_cycle()
        try:
            yield
        finally:
            self.end_cycle()

    def record(self, name):
        with self.lock:
            self.counts[name] += 1

    def reject(self, name):
        with self.lock:
            self.failures[name] += 1

    def handle_error(self, _request, _address):
        self.reject("listener_error")

    def answered(self, path):
        with self.lock:
            return self.counts[path[1:] + "_answered"] > 0

    def summary(self):
        fields = ("started", "cold", "warm", "cold_answered", "warm_answered",
                  "idle_before_owner_exit", "empty_eof", "empty_reset",
                  "empty_eof_during_drain", "empty_reset_during_drain", "empty_timeout")
        return {name: self.counts[name] for name in fields}

    def diagnostics(self):
        order_ok = int(tuple(self.requests) == ALLOWED)
        return (f"order_ok={order_ok} {json.dumps(self.summary(), sort_keys=True)} "
                f"{json.dumps(dict(self.failures), sort_keys=True)}")

    def verify(self, require):
        observed = self.summary()
        require(tuple(self.requests) == ALLOWED and observed["started"] == len(ALLOWED)
                and all(observed[name] == 1 for name in ("cold", "warm", "cold_answered", "warm_answered"))
                and observed["empty_timeout"] == 0 and not self.failures,
                f"Unexpected link fixture traffic: {self.diagnostics()}")
        return observed


class BrowserCycle:
    def __init__(self):
        self.started = time.monotonic()
        self.exited = None


class Handler(profiles.Fixture):
    timeout = 3

    def handle(self):
        with self.server.lock:
            cycle = self.server.cycles.get(self.connection)
        if cycle is None:
            self.server.reject("connection_without_owner_cycle")
            return
        if self.wait_for_first_byte(cycle):
            self.server.record("started")
            self.io_phase = "request_io"
            try:
                self.handle_one_request()
            except OSError:
                self.server.reject(self.io_phase)

    def wait_for_first_byte(self, cycle):
        initial = time.monotonic()
        reported_idle = False
        while True:
            now = time.monotonic()
            with self.server.lock:
                exited = cycle.exited
            deadline = cycle.started + MAX_SCENARIO_IDLE if exited is None else exited + OWNER_DRAIN
            if exited is None and not reported_idle and now >= initial + self.timeout:
                self.server.record("idle_before_owner_exit")
                reported_idle = True
            if now >= deadline:
                self.server.record("empty_timeout")
                return False
            try:
                ready, _, _ = select.select([self.connection], [], [], min(.1, deadline - now))
                if not ready:
                    continue
                first = self.connection.recv(1, socket.MSG_PEEK)
            except (ConnectionAbortedError, ConnectionResetError):
                self.finish_empty(cycle, "empty_reset")
                return False
            except OSError:
                self.server.reject("first_byte_io")
                return False
            if first:
                return True
            self.finish_empty(cycle, "empty_eof")
            return False

    def finish_empty(self, cycle, name):
        with self.server.lock:
            self.server.counts[name] += 1
            if cycle.exited is not None:
                self.server.counts[name + "_during_drain"] += 1

    def handle_one_request(self):
        try:
            super().handle_one_request()
        except (ConnectionAbortedError, ConnectionResetError):
            self.server.reject("response_reset" if self.io_phase == "response_io" else "request_reset")
            self.close_connection = True

    def do_GET(self):
        self.io_phase = "response_io"
        if "Cookie" in self.headers or "Authorization" in self.headers:
            self.server.reject("credentials")
            return self.send_error(400)
        if self.headers.get_all("Host") != [f"127.0.0.1:{self.server.server_port}"]:
            self.server.reject("origin")
            return self.send_error(400)
        if self.path not in ALLOWED:
            failure = {"/sender-blocked": "denied_sender", "/receiver-blocked": "denied_receiver"}
            self.server.reject(failure.get(self.path, "unexpected_route"))
            return self.send_error(404)
        phase = self.path[1:]
        with self.server.lock:
            self.server.requests.append(self.path)
            self.server.counts[phase] += 1
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(BODY)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(BODY)
        self.server.record(phase + "_answered")


async def wait_for(ready, limit):
    async with asyncio.timeout(limit):
        while not (value := ready()):
            await asyncio.sleep(.1)
    return value


async def exercise(binary, scratch, harness, interop, fixture):
    require = interop["require"]
    launch = interop["launch"]
    native = interop["Windows"]()
    origin = f"http://127.0.0.1:{fixture.server_port}"

    def link(path):
        return [binary, "--profile", "1", "--open", origin + path]

    for denied in (False, True):
        home = scratch / ("denied" if denied else "allowed")
        home.mkdir()
        env = harness["shared"].environment(home)
        appdata = Path(env["LOCALAPPDATA"])
        blocked = dict(env, RUSTRIVA_MANAGED_POLICY="external=deny")
        if denied:
            # The sender must respect policy even when the profile does not exist.
            async with launch(harness, link("/sender-blocked"), home, blocked) as (job, _):
                require(await asyncio.wait_for(job.wait(), 10) != 0, "Sender ignored policy.")
            require(not (appdata / "Rustriva").exists(), "Denied sender created a profile.")
        command = [binary] if denied else link(ALLOWED[0])
        with fixture.owner_cycle():
            async with launch(harness, command, home, blocked if denied else env) as (owner, _):
                def ready():
                    hwnd = native.visible_windows(owner.pid).get(OWNER_TITLE)
                    return hwnd if hwnd and native.responds(hwnd, owner.pid, OWNER_TITLE) else None

                hwnd = await wait_for(ready, 35)
                if not denied:
                    await wait_for(lambda: fixture.answered(ALLOWED[0]), 20)
                path = "/receiver-blocked" if denied else ALLOWED[1]
                async with launch(harness, link(path), home, env) as (sender, _):
                    code = await asyncio.wait_for(sender.wait(), 15)
                    require((code == 0) != denied, "Unexpected warm activation outcome.")
                    require(not native.visible_windows(sender.pid), "Sender created a second window.")
                if not denied:
                    await wait_for(lambda: fixture.answered(path), 20)
                require(ready() == hwnd, "The owning window was replaced.")
                native.close(hwnd, owner.pid, OWNER_TITLE)
                require(await asyncio.wait_for(owner.wait(), 12) == 0, "Owner failed to close.")
                fixture.end_cycle()
        graph = appdata / "Rustriva" / "Preview-0.2" / "Desktop-0.4"
        with closing(sqlite3.connect((graph / "profile.sqlite").as_uri() + "?mode=ro", uri=True)) as db:
            rows = db.execute("SELECT id, address FROM tabs ORDER BY position").fetchall()
            selected = db.execute("SELECT selected FROM workspaces").fetchone()[0]
            require(len({tab for tab, _ in rows}) == len(rows), "Tab identity was reused.")
            addresses = [url for _, url in rows if url is not None]
            expected = [] if denied else [origin + path for path in ALLOWED]
            require(addresses == expected and selected == rows[-1][0], "Saved link order or selection changed.")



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
            fixture = Fixture()
            try:
                with fixture:
                    worker = Thread(target=fixture.serve_forever)
                    worker.start()
                    try:
                        asyncio.run(exercise(str(binary), scratch, harness, interop, fixture))
                    finally:
                        fixture.shutdown()
                        worker.join()
            except (interop["CheckFailed"], OSError, sqlite3.Error, TimeoutError, ValueError):
                print(f"Observed link fixture listener {fixture.diagnostics()}", file=sys.stderr)
                raise
            observed = fixture.verify(interop["require"])
        interop["require"](not os.path.lexists(scratch), "Temporary profiles remain.")
        interop["require"](harness["startup"].digest(binary) == digest, "Executable changed.")
        print(json.dumps({"status": "pass", "binary_sha256": digest, "cold": 1, "warm": 1,
                          "denied": 2, "fixture_gets": 2, "fixture_listener": observed,
                          "temporary_home_removed": True}))
    except interop["CheckFailed"] as error:
        sys.exit(f"FAIL: {error}")
    except (OSError, sqlite3.Error, TimeoutError, ValueError):
        sys.exit("FAIL: Windows link fixture, native launch or profile readback.")


if __name__ == "__main__":
    main()
