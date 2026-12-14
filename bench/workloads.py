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
import subprocess
import sys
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


async def exercise(child, origin, row, start, capacity):
    client = startup.Client(child)
    host = host_metrics.Host(child, start)
    row["phase"] = "startup"
    await client.initialize()
    tab, items = await client.inventory("tabs")
    require(len(items) == 1 and items[tab]["address"] is None, "Wrong initial state")
    row["launch_to_blank_inventory_ns"] = now() - start
    row["phase"] = "blank_layout"
    sizes = split_tabs(row["requested_tabs"])
    at_limit = sum(sizes) == capacity
    layout = await populate(client, tab, sizes, at_limit)
    row.update(workspace_sizes=sizes, logical_tabs=sum(sizes), checked_limit=at_limit)
    counters = row["host"] = {"blank_layout": host.sample()}
    row["phase"] = "navigation"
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
    row["phase"] = "idle"
    counters["loaded"] = host.sample()
    await asyncio.sleep(1)
    counters["after_idle"] = host.sample()
    counters["idle"] = host_metrics.idle_delta(counters["loaded"], counters["after_idle"])
    row["phase"] = "retention"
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
    row["phase"] = "telemetry"
    counters["verified"] = host.sample()
    require(not any("error" in point for point in counters.values()), "Missing host telemetry")


async def mcp(executable, scratch, server, row, capacity):
    origin = "http://" + server.authority
    row["phase"] = "launch"
    start = now()
    child = await asyncio.create_subprocess_exec(
        str(executable), "--hidden", "--mcp", "--allow-origin", origin,
        cwd=scratch, env=environment(scratch), stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL, limit=2**20,
    )
    try:
        async with asyncio.timeout(90):
            await exercise(child, origin, row, start, capacity)
        row["phase"] = "shutdown"
    finally:
        with suppress(OSError):
            child.stdin.close()
        try:
            status = await asyncio.wait_for(child.wait(), 10)
        except TimeoutError:
            if child.returncode is None:
                with suppress(ProcessLookupError):
                    child.kill()
            await asyncio.wait_for(child.wait(), 5)
            raise
        row["launch_to_exit_ns"] = now() - start
        row["exit_code"] = status
    require(status == 0, "Failed browser exit")
    row["launch_to_first_get_ns"] = server.first_get - start


def restore(executable, scratch, server, row):
    row["phase"] = "engine_check"
    start = now()
    result = subprocess.run(
        [str(executable), "--check-engine", str(server.server_port)],
        cwd=scratch, env=environment(scratch), stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=50,
    )
    row["launch_to_exit_ns"] = now() - start
    row["exit_code"] = result.returncode
    require(result.returncode == 0 and
            b"PASS: two live views, duplicate URL, delayed title rejected, SQLite identities and lazy restore"
            in result.stdout.splitlines(), "Engine check")
    row.update(logical_tabs=3, loaded_before=2, loaded_after=0)


async def replay(executable, total, capacity):
    row = {"phase": "setup"}
    if total:
        row["requested_tabs"] = total
    try:
        with startup.temporary_profile() as scratch:
            with startup.fixture(Documents if total else RestoreDocuments) as server:
                if total:
                    await mcp(executable, scratch, server, row, capacity)
                else:
                    restore(executable, scratch, server, row)
                row["phase"] = "cleanup"
            row["phase"] = "fixture"
            row["responses"] = server.served
            require(not server.failed and server.served == (row["loaded_tabs"] if total else 2),
                    "Unexpected fixture traffic")
            row["phase"] = "cleanup"
        row.pop("phase")
    except (TimeoutError, subprocess.TimeoutExpired):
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


async def measure(executable, runs, capacity):
    tiers = [n for n in TIERS if n <= capacity]
    report = {
        **manifest(executable), "workload": "bounded-mcp-v1", "capacity": capacity,
        "runs": runs, "tiers": tiers, "excluded_above_capacity": [n for n in TIERS if n > capacity],
        "harness_sha256": {p.name: startup.digest(p) for p in (
            Path(__file__), Path(host_metrics.__file__), Path(startup.__file__),
            HERE.parent / "tools/smoke-browser.py")},
        "mcp_pages_sha256": [hashlib.sha256(p).hexdigest() for p in PAGES],
        "mcp_page_bytes": list(map(len, PAGES)), "probe_period_ms": startup.PROBE_MS,
        "idle_requested_ms": 1000, "max_loaded_tabs": 3,
        "resource_scope": "rustriva_host_only_no_helpers",
        "cpu": "cumulative_user_plus_system_except_idle_delta",
        "memory": "point_samples_only", "engine_check": "same_process_save_reopen_includes_launch_and_exit",
        "engine_pages_sha256": [hashlib.sha256(p).hexdigest() for p in DUPLICATES],
        "complete": False, "blocks": [],
    }
    for i in range(runs):
        block = {"mcp": []}
        report["blocks"].append(block)
        for total in (tiers if i % 2 == 0 else reversed(tiers)):
            session = await replay(executable, total, capacity)
            block["mcp"].append(session)
            if "error" in session:
                return report
        block["engine_check"] = await replay(executable, None, capacity)
        if "error" in block["engine_check"]:
            return report
    if startup.digest(executable) != report["binary_sha256"]:
        report["error"] = "binary_changed"
        return report
    report["median_ms"] = medians(report["blocks"], tiers)
    report["complete"] = True
    return report


class Parser(argparse.ArgumentParser):
    def error(self, message):
        super().error("Invalid arguments. See --help.")


def main(args):
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--runs", type=int, default=3, help="Independent blocks (1 to 30)")
    parser.add_argument("--capacity", type=int, choices=(48, 128), default=128,
                        help="Expected logical tab limit. Use 48 for phase two.")
    parser.add_argument("--output", type=Path, help="New report file, otherwise stdout")
    options = parser.parse_args(args)
    if (sys.platform not in ("win32", "darwin") or sys.version_info < (3, 11)
            or not 1 <= options.runs <= 30):
        print("Requires Windows or macOS, Python 3.11+ and 1 to 30 runs.", file=sys.stderr)
        return 2
    try:
        if options.output and (options.output.exists() or not options.output.parent.is_dir()):
            raise OSError
        report = asyncio.run(measure(options.executable.resolve(strict=True),
                                     options.runs, options.capacity))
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
