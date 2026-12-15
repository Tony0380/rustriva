"""Observe retained Wry documents and idle helper activity on owned loopback."""

import argparse
import asyncio
from contextlib import ExitStack, asynccontextmanager, suppress
import ctypes
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import sys
import threading
import time
from types import SimpleNamespace

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import host_metrics
import restore_workload as recovery
import startup
import workloads

require = startup.SMOKE["require"]
now = time.perf_counter_ns
TEARDOWN_GRACE_SECONDS = 1

# The listener issues different documents at the same address. State exists
# only in the live document. Even a cache hit cannot recover a dirty value.
PAGE = """<!doctype html><meta charset="utf-8"><title>Engine document @</title>
<link rel="icon" href="data:,">
<style>body{min-height:1800px} main{position:fixed;top:8px;left:8px}</style>
<main>
<label for="draft">Draft</label><input id="draft" autocomplete="off">
<button id="ready">Set state</button><button id="read">Read state</button>
<p id="state">Engine ready @</p>
</main>
<script>
const draft = document.getElementById("draft");
const state = document.getElementById("state");
const counts = {ticks: 0, hiddenTicks: 0, pagehide: 0, freeze: 0, resume: 0, visibility: 0};
setInterval(() => {
    counts.ticks++;
    if (document.hidden) counts.hiddenTicks++;
}, 250);
addEventListener("pagehide", () => counts.pagehide++);
for (const name of ["freeze", "resume"]) {
    document.addEventListener(name, () => counts[name]++);
}
document.addEventListener("visibilitychange", () => counts.visibility++);
document.getElementById("ready").onclick = () => {
    history.pushState({instance: @}, "");
    scrollTo(0, 320 + @);
};
document.getElementById("read").onclick = () => {
    const values = [@, draft.value, history.state?.instance || 0, Math.round(scrollY),
        counts.ticks, counts.hiddenTicks, counts.pagehide, counts.freeze, counts.resume,
        counts.visibility, Number(document.hidden),
        document.wasDiscarded === undefined ? 2 : Number(document.wasDiscarded)];
    state.textContent = "Phase8[" + values.join("|") + "]";
};
</script>"""

STATE = re.compile(r"Phase8\[([12])\|(draft-[12])\|" + r"([0-9]+)\|" * 8 + r"([012])\|([012])\]")


class Documents(startup.Fixture):
    def do_GET(self):
        with self.server.count_lock:
            if self.path != "/phase8" or self.headers.get("Host") != self.server.authority:
                self.server.unexpected += 1
                self.send_error(404)
                return
            number = self.server.served + 1
            self.serve(PAGE.replace("@", str(number)).encode("ascii"))


async def windows_start(job, command, scratch, env, stack, helpers):
    """Assign the browser itself to the job before WebView2 can start."""
    import _winapi
    from asyncio.windows_utils import PipeHandle, pipe

    job.helpers = helpers
    child_in, parent_in = pipe(duplex=True, overlapped=(False, True))
    parent_in = stack.enter_context(PipeHandle(parent_in))
    with ExitStack() as inherited:
        handles = [inherited.enter_context(PipeHandle(child_in))]
        readers = []
        for _ in range(2):
            parent, child = pipe(overlapped=(True, False))
            handles.append(inherited.enter_context(PipeHandle(child)))
            source = stack.enter_context(PipeHandle(parent))
            reader = asyncio.StreamReader(limit=2**20)
            readers.append((reader, asyncio.StreamReaderProtocol(reader), source))
        child_ends = [item.handle for item in handles]
        for handle in child_ends:
            os.set_handle_inheritable(handle, True)
        info = subprocess.STARTUPINFO(
            dwFlags=subprocess.STARTF_USESTDHANDLES,
            hStdInput=child_ends[0], hStdOutput=child_ends[1], hStdError=child_ends[2],
            lpAttributeList={"handle_list": child_ends},
        )
        job.process, thread, job.pid, _ = _winapi.CreateProcess(
            command[0], subprocess.list2cmdline(command), None, None, True,
            0x00000004, env, scratch, info,  # CREATE_SUSPENDED
        )
    stack.callback(_winapi.CloseHandle, job.process)
    try:
        if not job.api.AssignProcessToJobObject(job.job, job.process):
            raise OSError
        loop = asyncio.get_running_loop()
        for _, protocol, source in readers:
            transport, _ = await loop.connect_read_pipe(lambda: protocol, source)
            stack.callback(transport.close)
        write_protocol = asyncio.streams.FlowControlMixin()
        transport, _ = await loop.connect_write_pipe(lambda: write_protocol, parent_in)
        stack.callback(transport.close)
        writer = asyncio.StreamWriter(transport, write_protocol, None, loop)
        if job.api.ResumeThread(thread) != 1:
            raise OSError
        return SimpleNamespace(
            pid=job.pid, stdin=writer, stdout=readers[0][0], stderr=readers[1][0],
            wait=job.wait, returncode=None,
        )
    except BaseException:
        _winapi.TerminateProcess(job.process, 1)
        raise
    finally:
        _winapi.CloseHandle(thread)


def temporary_state(scratch):
    root = Path(scratch)
    entries = list(root.iterdir())
    agent = sum(path.name.startswith("rustriva-agent-") for path in entries)
    return {
        "agent_entries": agent,
        "other_entries": len(entries) - agent,
        "regular_profile_present": any(os.path.lexists(root / path) for path in (
            "Rustriva", "Library/Application Support/Rustriva",
        )),
    }


@asynccontextmanager
async def browser(executable, scratch, origin, report, start):
    args = [str(executable), "--hidden", "--mcp", "--allow-origin", origin]
    env = startup.SMOKE["environment"](scratch)
    helpers = recovery.Helpers()
    with ExitStack() as stack:
        if sys.platform == "win32":
            job = recovery.WindowsJob(stack)
            child = await windows_start(job, args, scratch, env, stack, helpers)
            stop, snapshot = job.stop, job.snapshot
        else:
            job = None
            child = await asyncio.create_subprocess_exec(
                *args, cwd=scratch, env=env, start_new_session=True,
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE, limit=2**20,
            )
            stop = lambda: os.killpg(child.pid, signal.SIGKILL)
            snapshot = recovery.MacChildren(child.pid, helpers).snapshot
        diagnostic = asyncio.create_task(startup.SMOKE["drain_stderr"](child.stderr))
        try:
            yield child, host_metrics.Host(child, start), job, snapshot, helpers
        finally:
            child.stdin.close()
            try:
                report["exit_code"] = await asyncio.wait_for(child.wait(), 10)
            except TimeoutError:
                report["forced_shutdown"] = True
                with suppress(ProcessLookupError):
                    stop()
                report["exit_code"] = await asyncio.wait_for(child.wait(), 5)
            finally:
                try:
                    report["temporary_home_at_exit"] = temporary_state(scratch)
                    if job:
                        info = job.query(1, recovery.JobAccounting())
                        report["job_active_at_launcher_exit"] = info.active
                        report["job_total_descendants"] = info.total - 1
                    report["stderr_kind"] = await asyncio.wait_for(diagnostic, 2)
                finally:
                    if job:
                        await asyncio.sleep(TEARDOWN_GRACE_SECONDS)
                        report["job_active_after_grace"] = job.query(1, recovery.JobAccounting()).active
                    else:
                        # Reap any surviving processes in the owned session.
                        with suppress(ProcessLookupError):
                            stop()
                    report["temporary_home_before_cleanup"] = temporary_state(scratch)


def observe(host, job, snapshot, helpers):
    counters = {"host": host.sample(), "elapsed_ns": now() - host.start}
    if job is not None:
        info = job.query(1, recovery.JobAccounting())
        counters["job_cpu_ns"] = (info.kernel + info.user) * 100
        counters["job_active_processes"] = info.active
    live = snapshot()
    engine = {key for key, matched in live.items() if matched}
    helpers.seen.update(live)
    helpers.engine.update(engine)
    counters["observed_engine_processes"] = len(engine)
    # Windows membership was checked by WindowsJob. Match each creation time
    # again when reading per-process resource counters. Never export identities.
    metrics = {}
    if job is not None:
        for pid, birth in engine:
            try:
                created, sample = host_metrics.windows(pid)
            except OSError:
                continue
            if created == birth:
                metrics[pid, birth] = sample
        counters["engine_resource_samples"] = len(metrics)
        if metrics:
            for name in ("working_set_bytes", "private_commit_bytes"):
                counters[f"sampled_engine_{name}"] = sum(row[name] for row in metrics.values())
    counters["sweep_ns"] = now() - counters["elapsed_ns"] - host.start
    return counters, metrics


def interval(before, after):
    first, first_engine = before
    last, last_engine = after
    wall = last["elapsed_ns"] - first["elapsed_ns"]
    delta = {"wall_ns": wall, "host": host_metrics.idle_delta(first["host"], last["host"])}
    if "job_cpu_ns" in first:
        overlap = first_engine.keys() & last_engine.keys()
        delta["job_cpu_ns"] = last["job_cpu_ns"] - first["job_cpu_ns"]
        delta["matched_engine_processes"] = len(overlap)
        unmatched = last_engine.keys() - first_engine.keys()
        delta["unmatched_end_engine_processes"] = len(unmatched)
        delta["unmatched_end_engine_lifetime_cpu_ns"] = sum(
            last_engine[key]["cpu_ns"] for key in unmatched)
        if overlap:
            delta["matched_engine_cpu_ns"] = sum(
                last_engine[key]["cpu_ns"] - first_engine[key]["cpu_ns"] for key in overlap)
    return delta


async def expect_tabs(client, tab, blank, address):
    active, items = await client.inventory("tabs")
    require(active == tab and list(items) == [tab, blank], "Tab identity or order changed")
    require([item["address"] for item in items.values()] == [address, None], "Tab address changed")


async def add_blank(client, workspace, tab):
    reply = await client.call("new_tab")
    blank = reply["active"]
    require(reply["workspace"] == workspace and blank != tab, "Invalid blank tab")
    await client.denied("snapshot")
    require(await client.call("select_tab", id=tab) == {"workspace": workspace, "active": tab},
            "Wrong selected tab")
    await expect_tabs(client, tab, blank, None)
    return blank


async def read_state(client, instance):
    page = await client.call("snapshot")
    require(page["title"] == f"Engine document {instance}", "Wrong retained document")
    index = startup.SMOKE["control"](page, "Read state", "button")
    await client.call("click", index=index)
    page = await client.call("snapshot")
    match = STATE.search(page["text"])
    require(match is not None, "Missing document state")
    document, draft, history, scroll, ticks, hidden, pagehide, freeze, resume, changes, hidden_now, discarded = match.groups()
    require(page["title"] == f"Engine document {instance}"
            and int(document) == int(history) == instance and draft == f"draft-{instance}"
            and abs(int(scroll) - (320 + instance)) <= 1, "Document state changed")
    require(int(pagehide) == int(freeze) == int(resume) == 0 and discarded != "1",
            "Observed unexpected document lifecycle")
    state = {
        "ticks": int(ticks), "hidden_ticks": int(hidden), "visibility_changes": int(changes),
        "document_hidden": hidden_now == "1", "discard_flag": None if discarded == "2" else False,
    }
    return state, startup.SMOKE["control"](page, "Read state", "button")


async def load(client, workspace, tab, blank, address, instance):
    require(await client.call("navigate", url=address) == {"workspace": workspace, "active": tab},
            "Navigation acknowledgement targeted the wrong tab")
    page = await client.page(f"Engine document {instance}", f"Engine ready {instance}")
    await client.call("fill", index=startup.SMOKE["control"](page, "Draft", "textbox"),
                      text=f"draft-{instance}")
    page = await client.call("snapshot")
    await client.call("click", index=startup.SMOKE["control"](page, "Set state", "button"))
    await expect_tabs(client, tab, blank, address)
    return await read_state(client, instance)


async def exercise(child, host, job, snapshot, helpers, server, origin, idle_seconds, report):
    client = startup.Client(child)
    address = origin + "/phase8"
    await client.initialize()
    a, _ = await client.inventory("workspaces")
    tab_a, _ = await client.inventory("tabs")
    blank_a = await add_blank(client, a, tab_a)
    require(server.served == 0 and server.unexpected == 0, "Blank tab caused fixture traffic")
    a_first, stale_a = await load(client, a, tab_a, blank_a, address, 1)
    reply = await client.call("create_workspace", name="Engine fixture")
    b, tab_b = reply["workspace"], reply["active"]
    blank_b = await add_blank(client, b, tab_b)
    require(len({a, b, tab_a, blank_a, tab_b, blank_b}) == 6, "Reused fixture identity")
    require(server.served == 1 and server.unexpected == 0, "Blank workspace caused fixture traffic")
    b_first, _ = await load(client, b, tab_b, blank_b, address, 2)
    await workloads.choose(client, a, tab_a)
    await client.denied("click", index=stale_a)
    await expect_tabs(client, tab_a, blank_a, address)
    a_before, stale_a = await read_state(client, 1)
    report["before_idle"] = {"a": a_before, "b": b_first}
    require(a_before["ticks"] >= a_first["ticks"] and server.served == 2,
            "Failed first A to B to A transition")

    # No MCP requests from here to the final timer boundary.
    report["phase"] = "idle"
    points = {"0": observe(host, job, snapshot, helpers)}
    start = now()
    deadlines = [*range(60, idle_seconds, 60), idle_seconds]
    for seconds in deadlines:
        await asyncio.sleep(max(0, (start + seconds * 10**9 - now()) / 10**9))
        points[str(seconds)] = observe(host, job, snapshot, helpers)
    report["resource_samples"] = {key: value[0] for key, value in points.items()}
    report["idle_deltas"] = {
        key: interval(points["0"], value) for key, value in points.items() if key != "0"
    }
    report["adjacent_idle_deltas"] = {
        f"{left}-{right}": interval(points[left], points[right])
        for left, right in zip(points, list(points)[1:])
    }
    report["engine_identity_read_failures"] = helpers.failures
    if job is not None:
        require(all(value[1] for value in points.values()), "Missing WebView2 resource samples")

    report["phase"] = "return"
    require(server.served == 2 and server.unexpected == 0, "Unexpected idle fixture traffic")
    a_after, stale_a = await read_state(client, 1)
    await workloads.choose(client, b, tab_b)
    await expect_tabs(client, tab_b, blank_b, address)
    b_after, _ = await read_state(client, 2)
    await workloads.choose(client, a, tab_a)
    await client.denied("click", index=stale_a)
    await expect_tabs(client, tab_a, blank_a, address)
    a_final, _ = await read_state(client, 1)
    active, spaces = await client.inventory("workspaces")
    require(active == a and list(spaces) == [a, b], "Workspace identity or order changed")
    for before, after in ((a_before, a_after), (b_first, b_after), (a_after, a_final)):
        require(after["ticks"] >= before["ticks"] and after["hidden_ticks"] >= before["hidden_ticks"],
                "Document timer state moved backwards")
    report.update(after_idle={"a": a_after, "b": b_after, "a_return": a_final},
                  loaded_documents=2, blank_tabs=2, stale_control_rejections=2)


async def run(executable, expected, idle_seconds):
    report = {
        "workload": "retained-engine-documents-v2", "platform": sys.platform,
        "machine": platform.machine(), "os_build": platform.version(),
        "python": list(sys.version_info[:3]), "idle_target_seconds": idle_seconds,
        "binary_sha256": startup.digest(executable), "probe_sha256": startup.digest(Path(__file__)),
        "complete": False, "forced_shutdown": False, "phase": "identity",
    }
    if report["binary_sha256"] != expected:
        return dict(report, error="unexpected_binary_sha256")
    scratch = None
    try:
        report["phase"] = "setup"
        with startup.temporary_profile() as scratch, startup.fixture(Documents) as server:
            server.count_lock = threading.Lock()
            server.unexpected = 0
            origin = "http://" + server.authority
            start = now()
            try:
                async with browser(executable, scratch, origin, report, start) as handles:
                    report["phase"] = "prepare_documents"
                    async with asyncio.timeout(idle_seconds + 90):
                        await exercise(*handles, server, origin, idle_seconds, report)
                    report["phase"] = "shutdown"
            finally:
                report["fixture_responses"] = server.served
                report["unexpected_fixture_gets"] = server.unexpected
            require(all(not state["agent_entries"] and not state["regular_profile_present"]
                        for state in (report["temporary_home_at_exit"],
                                      report["temporary_home_before_cleanup"])),
                    "Residual browser profile")
            require(report.get("job_active_after_grace", 0) == 0, "Surviving job process")
            require(report["exit_code"] == 0 and report["stderr_kind"] == "empty"
                    and not report["forced_shutdown"], "Unclean shutdown")
        require(not server.failed and server.served == 2 and server.unexpected == 0,
                "Unexpected fixture traffic")
        require(startup.digest(executable) == report["binary_sha256"], "Binary changed during run")
        report.update(complete=True, phase="done")
    except TimeoutError:
        report["error"] = "timeout"
    except startup.Rejected:
        report["error"] = "unexpected_tool_rejection"
    except (OSError, EOFError, RuntimeError, LookupError, TypeError, ValueError, ctypes.ArgumentError):
        report["error"] = "observation_failed"
    report["scratch_cleanup"] = scratch is not None and not os.path.lexists(scratch)
    report["complete"] &= report["scratch_cleanup"]
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--sha256", required=True, help="Expected executable SHA-256")
    parser.add_argument("--idle-seconds", type=int, default=600, help="5-600, shorter runs are smoke checks")
    args = parser.parse_args()
    if (sys.platform not in ("win32", "darwin") or not args.executable.is_file()
            or not re.fullmatch(r"[a-fA-F0-9]{64}", args.sha256)
            or not 5 <= args.idle_seconds <= 600):
        parser.error("Supply a native Windows or macOS executable, SHA-256 and valid idle duration")
    result = asyncio.run(run(args.executable.resolve(), args.sha256.lower(), args.idle_seconds))
    print(json.dumps(result, indent=2))
    return 0 if result["complete"] else 1


if __name__ == "__main__":
    sys.exit(main())
