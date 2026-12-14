"""Time a disposable desktop import, reopen and undo against a silent fixture."""

import argparse
import asyncio
from contextlib import suppress
import json
import os
from pathlib import Path
import platform
import statistics
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import startup

EXPECTED = {"folders": 3, "favorites": 4, "skipped_links": 1,
            "layouts": 2, "tabs": 4, "active_batches": 0}
TIMERS = ("apply_us", "reopen_us", "undo_us")
PREFIX = b"PASS: import "
MAX_RESULT = 1024
TIMEOUT = 50
GRACE_MS = 250
LOOPBACK = "127.0.0.1"
RESPONSE = b"HTTP/1.0 204 No Content\r\nConnection: close\r\n\r\n"


class Fixture:
    """Count every connection, including preconnects. Read at most one request each."""

    def __init__(self):
        self.connections = self.requests = self.controls = 0
        self.failed = False
        self.pending = set()

    async def accept(self, reader, writer):
        self.connections += 1
        self.pending.add(asyncio.current_task())
        try:
            async with asyncio.timeout(1):
                # Even a partial request or unknown method counts. Never log the bytes.
                if await reader.read(4096):
                    self.requests += 1
                    writer.write(RESPONSE)
                    await writer.drain()
        except OSError:
            self.failed = True
        finally:
            writer.close()
            self.pending.remove(asyncio.current_task())

    async def control(self, port):
        # Only the driver's own completed exchanges are subtracted. A browser
        # request for this same path would still count against the trial.
        async with asyncio.timeout(2):
            reader, writer = await asyncio.open_connection(LOOPBACK, port)
            try:
                writer.write(b"GET /control HTTP/1.0\r\n\r\n")
                await writer.drain()
                if await reader.readexactly(len(RESPONSE)) != RESPONSE:
                    raise ValueError
                self.controls += 1
            finally:
                writer.close()

    def record(self, row):
        row["control_requests"] = self.controls
        if self.failed or self.controls != 2:
            row["errors"].append("fixture_failed")
        if self.controls == 2:
            row["browser_connections"] = self.connections - self.controls
            row["browser_requests"] = self.requests - self.controls
            if row["browser_connections"] or row["browser_requests"]:
                row["errors"].append("fixture_traffic")


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError
    return fields


def metrics(raw, elapsed_ns):
    lines = raw.splitlines()
    if len(raw) > MAX_RESULT or len(lines) != 1 or not lines[0].startswith(PREFIX):
        raise ValueError
    data = json.loads(lines[0][len(PREFIX):].decode("ascii"), object_pairs_hook=unique_fields)
    if (type(data) is not dict or set(data) != EXPECTED.keys() | set(TIMERS)
            or any(type(value) is not int or value < 0 for value in data.values())
            or any(data[key] != value for key, value in EXPECTED.items())
            or sum(data[key] for key in TIMERS) * 1000 > elapsed_ns):
        raise ValueError
    return data


def environment(root):
    home, temp = root / "home", root / "tmp"
    local, roaming = home / "AppData/Local", home / "AppData/Roaming"
    support = home / "Library/Application Support"
    for path in (local, roaming, support, temp):
        path.mkdir(parents=True)
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR") if key in os.environ}
    env.update(HOME=str(home), USERPROFILE=str(home), CFFIXED_USER_HOME=str(home),
               LOCALAPPDATA=str(local), APPDATA=str(roaming), TEMP=str(temp),
               TMP=str(temp), TMPDIR=str(temp) + os.sep)
    return env


async def launch(executable, root, port, row):
    env = environment(root)
    start = time.perf_counter_ns()
    child = await asyncio.create_subprocess_exec(
        str(executable), "--check-import", str(port), cwd=root, env=env,
        stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.DEVNULL, limit=4096,
    )
    raw = b""
    try:
        async with asyncio.timeout(TIMEOUT):
            # Drain even noisy children. Retain one overflow byte to reject truncation.
            while chunk := await child.stdout.read(4096):
                raw += chunk[:MAX_RESULT + 1 - len(raw)]
            await child.wait()
    except TimeoutError:
        row["errors"].append("timeout")
    finally:
        if child.returncode is None:
            with suppress(ProcessLookupError):
                child.kill()
            async with asyncio.timeout(5):
                while await child.stdout.read(4096):
                    pass
                await child.wait()
        row["launch_to_exit_ns"] = time.perf_counter_ns() - start
        row["exit_code"] = child.returncode
    if child.returncode != 0:
        row["errors"].append("nonzero_exit")
    if not row["errors"]:
        try:
            row.update(metrics(raw, row["launch_to_exit_ns"]))
        except (ValueError, RecursionError):
            row["errors"].append("invalid_result")
    if (any(p.name.startswith("rustriva-agent-") for p in (root / "tmp").iterdir())
            or os.path.lexists(Path(env["LOCALAPPDATA"]) / "Rustriva")
            or os.path.lexists(Path(env["HOME"]) / "Library/Application Support/Rustriva")):
        row["errors"].append("profile_residue")


async def replay(executable):
    row = {"errors": [], "cleanup": False}
    fixture = Fixture()
    scratch = None
    try:
        with startup.temporary_profile() as scratch:
            async with await asyncio.start_server(fixture.accept, LOOPBACK, 0, limit=4096) as server:
                port = server.sockets[0].getsockname()[1]
                await fixture.control(port)
                if fixture.connections != 1 or fixture.requests != 1:
                    raise ValueError
                try:
                    await launch(executable, Path(scratch), port, row)
                except (OSError, RuntimeError, ValueError):
                    row["errors"].append("process_failed")
                await asyncio.sleep(GRACE_MS / 1000)
                await fixture.control(port)
            await asyncio.gather(*fixture.pending)
    except (OSError, EOFError, ValueError, RuntimeError):
        row["errors"].append("setup_or_cleanup_failed")
    if scratch is not None:
        row["cleanup"] = not os.path.lexists(scratch)
        if not row["cleanup"]:
            row["errors"].append("cleanup_failed")
    fixture.record(row)
    return row


async def measure(executable, runs):
    report = {
        "workload": "desktop-import-v1", "platform": sys.platform, "machine": platform.machine(),
        "os_build": sys.getwindowsversion().build if sys.platform == "win32" else platform.release(),
        "python": list(sys.version_info[:3]), "binary_sha256": startup.digest(executable),
        "harness_sha256": {p.name: startup.digest(p) for p in (
            Path(__file__), Path(startup.__file__), HERE.parent / "tools/smoke-browser.py")},
        "clock": "perf_counter_ns",
        "clock_resolution_ns": round(time.get_clock_info("perf_counter").resolution * 1e9),
        "timeout_seconds": TIMEOUT, "post_exit_ms": GRACE_MS,
        "traffic_scope": "fixture_tcp_only", "cache_and_load": "uncontrolled",
        "engine_version": "not_measured", "os_trace": "not_collected",
        "browser_comparison": "blocked",
        "exclusions": ["other_network_traffic", "process_tree", "cpu_memory_energy",
                       "visible_input", "restart_recovery", "live_migration"],
        "runs": runs, "complete": False, "samples": [],
    }
    for _ in range(runs):
        row = await replay(executable)
        report["samples"].append(row)
        if row["errors"]:
            return report
    if startup.digest(executable) != report["binary_sha256"]:
        report["error"] = "binary_changed"
        return report
    report["median_ms"] = {
        key.rsplit("_", 1)[0]: round(
            statistics.median(row[key] for row in report["samples"])
            / (1e6 if key.endswith("_ns") else 1e3), 3)
        for key in (*TIMERS, "launch_to_exit_ns")
    }
    report["complete"] = True
    return report


class Parser(argparse.ArgumentParser):
    def error(self, message):
        super().error("Invalid arguments. See --help.")


def main(args):
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--runs", type=int, default=3, help="Fresh launches (1 to 30)")
    parser.add_argument("--output", type=Path, help="New report file, otherwise stdout")
    options = parser.parse_args(args)
    if (sys.platform not in ("win32", "darwin") or sys.version_info < (3, 11)
            or not 1 <= options.runs <= 30):
        print("Requires Windows or macOS, Python 3.11+ and 1 to 30 runs.", file=sys.stderr)
        return 2
    try:
        if options.output and (os.path.lexists(options.output) or not options.output.parent.is_dir()):
            raise OSError
        executable = options.executable.resolve(strict=True)
        if not executable.is_file():
            raise OSError
        report = asyncio.run(measure(executable, options.runs))
        data = json.dumps(report, indent=2)
        if options.output:
            with options.output.open("x", encoding="utf-8") as output:
                print(data, file=output)
        else:
            print(data)
        return 0 if report["complete"] else 1
    except (OSError, ValueError, RuntimeError):
        print("Cannot verify executable, run workload or write new report.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
