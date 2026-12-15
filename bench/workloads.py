"""Verify bounded native browser workloads using synthetic, disposable profiles."""

import argparse
import asyncio
from contextlib import suppress
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import host_metrics
import startup

TIERS = (1, 10, 48, 50, 100, 128)
PAGES = tuple(startup.PAGE.replace(b"42", str(i).encode()) for i in (42, 43, 44))
DUPLICATES = tuple(f"<!doctype html><title>Instance {i}</title>".encode() for i in (1, 2))
now = time.perf_counter_ns
require = startup.SMOKE["require"]
ENGINE_PASS = (b"PASS: two live views, duplicate URL, delayed title rejected, "
               b"SQLite identities and lazy restore")


class CheckpointError(Exception):
    """Keep persistence failures separate from browser observations."""


class Checkpoint:
    """Publish complete JSON snapshots, claiming a fresh path only once."""

    def __init__(self, path):
        self.path = path
        self.identity = None

    def write(self, report):
        if self.path is None:
            return
        try:
            stream = tempfile.NamedTemporaryFile(
                mode="w", encoding="utf-8", dir=self.path.parent, delete=False)
            pending = Path(stream.name)
            try:
                with stream:
                    json.dump(report, stream, indent=2)
                    stream.write("\n")
                    stream.flush()
                    os.fsync(stream.fileno())
                identity = pending.stat()
                if self.identity is None:
                    # Atomic create without clobbering a competing writer or dangling link.
                    os.link(pending, self.path)
                else:
                    current = self.path.lstat()
                    if (not os.path.samestat(self.identity, current)
                            or current.st_size != self.identity.st_size
                            or current.st_mtime_ns != self.identity.st_mtime_ns):
                        raise OSError
                    os.replace(pending, self.path)
                    pending = None
                self.identity = identity
            finally:
                if pending is not None:
                    pending.unlink(missing_ok=True)
        except OSError as error:
            self.path = None  # Do not retry from a child's cleanup path.
            raise CheckpointError from error


def phase(row, name, checkpoint):
    row["phase"] = name
    checkpoint()


class Documents(startup.Fixture):
    route = "/probe"
    pages = PAGES
    lock = threading.Lock()

    def do_GET(self):
        if self.path != self.route or self.headers.get_all("Host") != [self.server.authority]:
            self.send_error(404)
            return
        with self.lock:
            index = self.server.served
            if index >= len(self.pages):
                self.server.failed = True
                self.send_error(409)
                return
            if not index:
                self.server.first_get = now()
            self.serve(self.pages[index])


class RestoreDocuments(Documents):
    route = "/duplicate"
    pages = DUPLICATES


def environment(scratch):
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR") if key in os.environ}
    return dict(env, TEMP=scratch, TMP=scratch, TMPDIR=scratch)


def split_tabs(total):
    if total == 1:
        return [1]
    return [total // 3 + int(i < total % 3) for i in range(3)]


async def check_tabs(client, expected, address=None):
    active, items = await client.inventory("tabs")
    require(active == expected[0] and list(items) == expected, "Wrong tab inventory")
    require([item["address"] for item in items.values()] == [address] + [None] * (len(items) - 1),
            "Wrong loaded or blank address")


async def populate(client, first, sizes, test_limit):
    home, spaces = await client.inventory("workspaces")
    require(len(spaces) == 1, "Unexpected workspace on startup")
    layout = {}
    seen = {home}
    for index, count in enumerate(sizes):
        if index:
            reply = await client.call("create_workspace", name=f"Fixture {index}")
            space, first = reply["workspace"], reply["active"]
            require(space not in seen, "Reused workspace")
            seen.add(space)
        else:
            space = home
        tabs = [first]
        for _ in range(count - 1):
            reply = await client.call("new_tab")
            require(reply["workspace"] == space, "Wrong target")
            tabs.append(reply["active"])
        require(len(set(tabs)) == count and seen.isdisjoint(tabs), "Reused tab")
        seen.update(tabs)
        layout[space] = tabs
        if count > 1:
            await client.call("select_tab", id=first)
        if test_limit and index == len(sizes) - 1:
            await client.denied("new_tab")
        await check_tabs(client, tabs)
    current, inventory = await client.inventory("workspaces")
    require(current == space and list(inventory) == list(layout), "Wrong workspace inventory")
    return layout


async def choose(client, space, tab):
    result = await client.call("select_workspace", id=space)
    require(result["workspace"] == space and result["active"] == tab, "Wrong selection")


async def navigate(client, space, tabs, url, marker):
    start = now()
    reply = await client.call("navigate", url=url)
    ack = now()
    require(reply["workspace"] == space and reply["active"] == tabs[0], "Wrong target")
    title = f"PERF {marker}"
    button = await startup.button(client, f"Start {marker}", title)
    ready = now()
    require((await client.call("click", index=button)).get("ok") is True, "Click failed")
    await startup.button(client, f"Done {marker}", title)
    echo = now()
    await check_tabs(client, tabs, url)
    return {"ack_ns": ack - start, "document_ns": ready - start, "click_echo_ns": echo - start}


async def switch(client, layout, index, url):
    space = list(layout)[index]
    tabs = layout[space]
    start = now()
    await choose(client, space, tabs[0])
    ack = now()
    await startup.button(client, f"Done {42 + index}", f"PERF {42 + index}")
    echo = now()
    await check_tabs(client, tabs, url)
    current, inventory = await client.inventory("workspaces")
    require(current == space and list(inventory) == list(layout), "Wrong workspace")
    return {"to": "ABC"[index], "ack_ns": ack - start, "retained_dom_ns": echo - start}


async def exercise(child, origin, row, start, capacity, checkpoint=lambda: None):
    client = startup.Client(child)
    host = host_metrics.Host(child, start)
    phase(row, "startup", checkpoint)
    await client.initialize()
    tab, items = await client.inventory("tabs")
    require(len(items) == 1 and items[tab]["address"] is None, "Wrong initial state")
    row["launch_to_blank_inventory_ns"] = now() - start
    phase(row, "blank_layout", checkpoint)
    sizes = split_tabs(row["requested_tabs"])
    at_limit = sum(sizes) == capacity
    layout = await populate(client, tab, sizes, at_limit)
    row.update(workspace_sizes=sizes, logical_tabs=sum(sizes), checked_limit=at_limit)
    counters = row["host"] = {"blank_layout": host.sample()}
    phase(row, "navigation", checkpoint)
    url = origin + Documents.route
    navigation = row["navigation"] = []
    for index, (space, tabs) in enumerate(layout.items()):
        if len(layout) > 1:
            await choose(client, space, tabs[0])
        async with asyncio.timeout(20):
            navigation.append(await navigate(client, space, tabs, url, 42 + index))
    row.update(loaded_tabs=len(navigation), blank_tabs=sum(sizes) - len(navigation))
    if len(layout) > 1:
        await switch(client, layout, 0, url)
    phase(row, "idle", checkpoint)
    counters["loaded"] = host.sample()
    await asyncio.sleep(1)
    counters["after_idle"] = host.sample()
    counters["idle"] = host_metrics.idle_delta(counters["loaded"], counters["after_idle"])
    phase(row, "retention", checkpoint)
    switches = row["workspace_switches"] = []
    if len(layout) > 1:
        # Time A -> B -> A, then validate the remaining workspace and restore A.
        for index in (1, 0):
            switches.append(await switch(client, layout, index, url))
        for index in (2, 0):
            await switch(client, layout, index, url)
    else:
        await startup.button(client, "Done 42")
        await check_tabs(client, layout[space], url)
    phase(row, "telemetry", checkpoint)
    counters["verified"] = host.sample()
    require(not any("error" in point for point in counters.values()), "Missing host telemetry")


async def reap(child, row):
    """Reap the exact child even on timeout, cancellation or failed verification."""
    try:
        if child.stdin is not None:
            with suppress(OSError):
                child.stdin.close()
            row["exit_code"] = await asyncio.wait_for(child.wait(), 10)
    finally:
        # The engine check normally waits under its own 50-second deadline.
        if row["exit_code"] is None:
            if child.returncode is None:
                row["kill_requested"] = True
                with suppress(ProcessLookupError):
                    child.kill()
            row["exit_code"] = await asyncio.wait_for(child.wait(), 5)


async def finish(child, diagnostic, row, start, checkpoint):
    closing = now()
    try:
        await reap(child, row)
    finally:
        end = now()
        if row["exit_code"] is None:
            row["exit_code"] = child.returncode
        if row["exit_code"] is not None:
            row["launch_to_exit_ns"] = end - start
            if child.stdin is not None:
                row["shutdown_ns"] = end - closing
        try:
            # Preserve the exit even if an inherited pipe delays stderr EOF.
            if not diagnostic.done():
                checkpoint()
        finally:
            try:
                row["stderr_kind"] = await asyncio.wait_for(diagnostic, 2)
            except (OSError, EOFError, RuntimeError, ValueError):
                row["stderr_kind"] = "unavailable"
            finally:
                checkpoint()


async def launch(executable, scratch, server, row, capacity, checkpoint):
    mcp = "requested_tabs" in row
    if mcp:
        origin = "http://" + server.authority
        args = ("--hidden", "--mcp", "--allow-origin", origin)
    else:
        args = ("--check-engine", str(server.server_port))
    phase(row, "launch" if mcp else "engine_check", checkpoint)
    start = now()
    child = await asyncio.create_subprocess_exec(
        str(executable), *args, cwd=scratch, env=environment(scratch),
        stdin=asyncio.subprocess.PIPE if mcp else asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE, limit=2**20,
    )
    diagnostic = asyncio.create_task(startup.SMOKE["drain_stderr"](child.stderr))
    try:
        if mcp:
            async with asyncio.timeout(90):
                await exercise(child, origin, row, start, capacity, checkpoint)
            phase(row, "shutdown", checkpoint)
        else:
            output = b""
            async with asyncio.timeout(50):
                while chunk := await child.stdout.read(4096):
                    output += chunk[:4097 - len(output)]
                row["exit_code"] = await child.wait()
    finally:
        await finish(child, diagnostic, row, start, checkpoint)
    require(row["exit_code"] == 0 and row["stderr_kind"] != "unavailable", "Failed browser exit")
    if mcp:
        row["launch_to_first_get_ns"] = server.first_get - start
    else:
        require(len(output) <= 4096 and ENGINE_PASS in output.splitlines(), "Engine check")
        row.update(logical_tabs=3, loaded_before=2, loaded_after=0)


async def replay(executable, total, capacity, *, row=None, checkpoint=lambda: None):
    if row is None:
        row = {}
    row.update(exit_code=None, stderr_kind="unavailable", kill_requested=False)
    if total:
        row["requested_tabs"] = total
    phase(row, "setup", checkpoint)
    try:
        with startup.temporary_profile() as scratch:
            server = None
            try:
                with startup.fixture(Documents if total else RestoreDocuments) as server:
                    await launch(executable, scratch, server, row, capacity, checkpoint)
                    phase(row, "fixture", checkpoint)
            finally:
                if server is not None:
                    row["responses"] = server.served
                row["agent_directory_remaining"] = any(
                    p.name.startswith("rustriva-agent-") for p in Path(scratch).iterdir())
                checkpoint()
            require(not server.failed and server.served == (row["loaded_tabs"] if total else 2),
                    "Unexpected fixture traffic")
            phase(row, "cleanup", checkpoint)
            require(not row["agent_directory_remaining"], "Residual agent data")
        row.pop("phase")
    except TimeoutError:
        row["error"] = "timeout"
    except startup.Rejected:
        row["error"] = "rejected_operation"
    except (OSError, RuntimeError, LookupError, TypeError, ValueError, AttributeError):
        row["error"] = "invalid_observation_or_process_failure"
    return row


def medians(blocks, tiers):
    def median_ms(values):
        return round(statistics.median(values) / 1e6, 3)

    result = []
    for total in tiers:
        sessions = [s for block in blocks for s in block["mcp"] if s["logical_tabs"] == total]
        summary = {
            "logical_tabs": total, "sessions": len(sessions),
            "launch_to_blank_inventory": median_ms(s["launch_to_blank_inventory_ns"] for s in sessions),
            "first_navigation_to_click_echo": median_ms(s["navigation"][0]["click_echo_ns"] for s in sessions),
        }
        if total > 1:
            for index, direction in enumerate(("a_to_b", "b_to_a")):
                summary[direction] = median_ms(
                    s["workspace_switches"][index]["retained_dom_ns"] for s in sessions)
        result.append(summary)
    return {
        "mcp": result,
        "engine_check_launch_to_exit": median_ms(b["engine_check"]["launch_to_exit_ns"] for b in blocks),
    }


def manifest(executable):
    return {
        "platform": sys.platform, "machine": platform.machine(), "python": list(sys.version_info[:3]),
        "os_build": sys.getwindowsversion().build if sys.platform == "win32" else platform.release(),
        "binary_sha256": startup.digest(executable),
        "clock": "perf_counter_ns",
        "clock_resolution_ns": round(time.get_clock_info("perf_counter").resolution * 1e9),
        "os_trace": "not_collected", "browser_comparison": "blocked",
        "engine_version": "not_measured", "logical_cpus": os.cpu_count(),
        "cache_and_load": "uncontrolled", "visibility": "hidden",
    }


def harness_hashes():
    return {p.name: startup.digest(p) for p in (
        Path(__file__), Path(host_metrics.__file__), Path(startup.__file__),
        HERE.parent / "tools/smoke-browser.py")}


async def measure(executable, runs, capacity, *, role="standalone", output=None):
    tiers = [n for n in TIERS if n <= capacity]
    report = {
        "workload": "bounded-mcp-v1", "capacity": capacity, "role": role,
        "status": "running", "stage": "prepare", "binary_sha256": None, "harness_sha256": {},
        "runs": runs, "tiers": tiers, "excluded_above_capacity": [n for n in TIERS if n > capacity],
        "mcp_pages_sha256": [hashlib.sha256(p).hexdigest() for p in PAGES],
        "mcp_page_bytes": list(map(len, PAGES)), "probe_period_ms": startup.PROBE_MS,
        "idle_requested_ms": 1000, "max_loaded_tabs": 3,
        "resource_scope": "rustriva_host_only_no_helpers",
        "cpu": "cumulative_user_plus_system_except_idle_delta",
        "memory": "point_samples_only", "engine_check": "same_process_save_reopen_includes_launch_and_exit",
        "engine_pages_sha256": [hashlib.sha256(p).hexdigest() for p in DUPLICATES],
        "complete": False, "blocks": [],
    }
    writer = Checkpoint(output)

    def checkpoint():
        writer.write(report)

    try:
        report["harness_sha256"] = harness_hashes()
        if not executable.is_file():
            raise OSError
        report.update(manifest(executable))
        checkpoint()
        for i in range(runs):
            block = {"mcp": []}
            report["blocks"].append(block)
            order = tiers if i % 2 == 0 else reversed(tiers)
            for total in (*order, None):
                # Attach before launch so even a hard stop identifies the active trial.
                row = {}
                if total is None:
                    report["stage"] = "engine_check"
                    block["engine_check"] = row
                else:
                    report["stage"] = "mcp"
                    block["mcp"].append(row)
                await replay(executable, total, capacity, row=row, checkpoint=checkpoint)
                if "error" in row:
                    report["status"] = "failed"
                    checkpoint()
                    return report
        report["stage"] = "verify"
        checkpoint()
        if startup.digest(executable) != report["binary_sha256"]:
            report.update(status="failed", error="binary_changed")
        elif harness_hashes() != report["harness_sha256"]:
            report.update(status="failed", error="harness_changed")
        else:
            report.update(status="complete", stage="complete", complete=True,
                          median_ms=medians(report["blocks"], tiers))
    except (asyncio.CancelledError, KeyboardInterrupt):
        report.update(status="interrupted", complete=False)
        report.pop("median_ms", None)
        checkpoint()
        raise
    except (OSError, RuntimeError, LookupError, TypeError, ValueError, AttributeError):
        report.update(status="failed", error="measurement_or_verification_failed")
        checkpoint()
        raise
    checkpoint()
    return report


class Parser(argparse.ArgumentParser):
    def error(self, message):
        super().error("Invalid arguments. See --help.")


def failure_summary(report):
    stage = report.get("stage")
    row = {}
    if report["blocks"]:
        block = report["blocks"][-1]
        if stage == "engine_check":
            row = block.get("engine_check", {})
        elif stage == "mcp" and block["mcp"]:
            row = block["mcp"][-1]
    phase_name = row.get("phase", stage)
    outcome = row.get("error", report.get("error"))
    load = row.get("requested_tabs")
    exit_code = row.get("exit_code")
    return {
        "phase": phase_name if phase_name in (
            "prepare", "setup", "launch", "startup", "blank_layout", "navigation", "idle", "retention",
            "telemetry", "shutdown", "engine_check", "fixture", "cleanup", "verify",
        ) else "unknown",
        "load": load if type(load) is int and load in TIERS else None,
        "outcome": outcome if outcome in (
            "timeout", "rejected_operation", "invalid_observation_or_process_failure", "binary_changed",
            "harness_changed", "measurement_or_verification_failed",
        ) else "incomplete",
        "exit_code": exit_code if type(exit_code) is int else None,
    }


def main(args):
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--runs", type=int, default=3, help="Independent blocks (1 to 30)")
    parser.add_argument("--capacity", type=int, choices=(48, 128), default=128,
                        help="Expected logical tab limit. Use 48 for phase two.")
    parser.add_argument("--role", choices=("standalone", "release", "previous"), default="standalone",
                        help="Identify the selected build in each report")
    parser.add_argument("--output", type=Path, help="New checkpoint file, otherwise final JSON on stdout")
    options = parser.parse_args(args)
    if (sys.platform not in ("win32", "darwin") or sys.version_info < (3, 11)
            or not 1 <= options.runs <= 30):
        print("Requires Windows or macOS, Python 3.11+ and 1 to 30 runs.", file=sys.stderr)
        return 2
    try:
        if options.output and (os.path.lexists(options.output) or not options.output.parent.is_dir()):
            raise OSError
        report = asyncio.run(measure(options.executable.resolve(), options.runs, options.capacity,
                                     role=options.role, output=options.output))
        if not options.output:
            print(json.dumps(report, indent=2))
        if not report["complete"]:
            print("Workload failure " + json.dumps(failure_summary(report), sort_keys=True), file=sys.stderr)
            return 1
        return 0
    except (KeyboardInterrupt, asyncio.CancelledError):
        print("Workload interrupted.", file=sys.stderr)
        return 130
    except (CheckpointError, OSError, RuntimeError, LookupError, TypeError, ValueError, AttributeError):
        print("Cannot verify executable, run workload or write new report.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
