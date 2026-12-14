"""Time a disposable two-window desktop recovery against a counted loopback listener."""

import asyncio
from contextlib import ExitStack, suppress
import ctypes as c
import json
import os
from pathlib import Path
import platform
import signal
import statistics
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import import_workload as shared
import startup

EXPECTED = {"windows": 2, "tabs": 5, "loaded": 0, "late_rejected": True, "cleanup": True}
TIMERS = ("restore_us", "project_us")
PREFIX = b"PASS: recovery "
TIMEOUT = 90
GRACE_MS = 250
PERIOD_MS = 10
WEBVIEW2 = "msedgewebview2.exe"


def metrics(raw, elapsed_ns):
    lines = raw.splitlines()
    if len(raw) > shared.MAX_RESULT or len(lines) != 1 or not lines[0].startswith(PREFIX):
        raise ValueError
    data = json.loads(lines[0][len(PREFIX):].decode("ascii"), object_pairs_hook=shared.unique_fields)
    if (type(data) is not dict or set(data) != EXPECTED.keys() | set(TIMERS)
            or any(type(data[k]) is not type(v) or data[k] != v for k, v in EXPECTED.items())
            or any(type(data[k]) is not int or data[k] <= 0 for k in TIMERS)
            or sum(data[k] for k in TIMERS) * 1000 > elapsed_ns):
        raise ValueError
    return data


class Helpers:
    """Keep process identities in memory only. Counts are lower bounds."""

    def __init__(self):
        self.seen = set()
        self.engine = set()
        self.peak = self.ticks = self.failures = 0

    def sample(self, snapshot):
        try:
            live = snapshot()
            self.ticks += 1
            self.peak = max(self.peak, len(live))
            self.seen.update(live)
            self.engine.update(key for key, engine in live.items() if engine)
        except (OSError, AttributeError, c.ArgumentError):
            self.failures += 1

    async def observe(self, snapshot):
        while True:
            self.sample(snapshot)
            await asyncio.sleep(PERIOD_MS / 1000)

    def record(self, row):
        row["helpers"] = {
            "samples": self.ticks, "read_failures": self.failures,
            "distinct_descendants": len(self.seen), "peak_sampled_descendants": self.peak,
            "engine_descendants": len(self.engine),
            "engine_coverage": "partial" if self.engine else "unobserved",
        }
        if sys.platform == "win32" and not self.engine:
            row["errors"].append("webview2_unobserved")


class JobPids(c.Structure):
    _fields_ = [("assigned", c.c_uint32), ("count", c.c_uint32), ("pids", c.c_size_t * 256)]


class JobAccounting(c.Structure):
    _fields_ = [
        ("user", c.c_int64), ("kernel", c.c_int64), ("period_times", c.c_int64 * 2),
        ("faults", c.c_uint32), ("total", c.c_uint32), ("active", c.c_uint32),
        ("terminated", c.c_uint32),
    ]


class JobLimits(c.Structure):
    # JOBOBJECT_EXTENDED_LIMIT_INFORMATION includes the basic limits and IO_COUNTERS.
    _fields_ = [
        ("time_limits", c.c_int64 * 2), ("flags", c.c_uint32),
        ("working_sets", c.c_size_t * 2), ("active_limit", c.c_uint32),
        ("affinity", c.c_size_t), ("priorities", c.c_uint32 * 2),
        ("io_counters", c.c_uint64 * 6), ("memory_limits", c.c_size_t * 2),
        ("peak_process", c.c_size_t), ("peak_job", c.c_size_t),
    ]


class WindowsJob:
    """Only enumerate the unnamed job created for this invocation."""

    def __init__(self, stack):
        import _winapi

        self.api = api = c.WinDLL("kernel32")
        handle, dword = c.c_void_p, c.c_uint32
        api.CreateJobObjectW.restype = handle
        api.AssignProcessToJobObject.argtypes = [handle, handle]
        api.TerminateJobObject.argtypes = [handle, dword]
        api.SetInformationJobObject.argtypes = [handle, c.c_int, handle, dword]
        api.QueryInformationJobObject.argtypes = [handle, c.c_int, handle, dword, handle]
        api.IsProcessInJob.argtypes = [handle, handle, c.POINTER(c.c_int)]
        api.GetProcessTimes.argtypes = [handle] + [c.POINTER(c.c_uint64)] * 4
        api.QueryFullProcessImageNameW.argtypes = [handle, dword, c.c_wchar_p, c.POINTER(dword)]
        api.ResumeThread.argtypes = [handle]
        self.job = api.CreateJobObjectW(None, None)
        if not self.job:
            raise OSError
        stack.callback(_winapi.CloseHandle, self.job)
        # Keep the job open through the last listener control. Close it even
        # on an interrupted trial so a detached seed cannot retain the profile.
        limits = JobLimits(flags=0x2000)  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        if not api.SetInformationJobObject(self.job, 9, c.byref(limits), c.sizeof(limits)):
            raise OSError
        self.image = c.create_unicode_buffer(32768)

    def query(self, kind, value):
        if not self.api.QueryInformationJobObject(
                self.job, kind, c.byref(value), c.sizeof(value), None):
            raise OSError
        return value

    def snapshot(self):
        import _winapi

        listing = self.query(3, JobPids())  # JobObjectBasicProcessIdList
        if listing.assigned != listing.count:
            raise OSError
        live = {}
        for pid in listing.pids[:listing.count]:
            if pid == self.pid:
                continue
            try:
                handle = _winapi.OpenProcess(0x1000, False, pid)  # QUERY_LIMITED_INFORMATION
                try:
                    member = c.c_int()
                    times = [c.c_uint64() for _ in range(4)]
                    if (not self.api.IsProcessInJob(handle, self.job, c.byref(member))
                            or not member.value
                            or not self.api.GetProcessTimes(handle, *(c.byref(t) for t in times))):
                        raise OSError
                    key = pid, times[0].value
                    if key in self.helpers.seen:
                        live[key] = key in self.helpers.engine
                    else:
                        size = c.c_uint32(len(self.image))
                        if not self.api.QueryFullProcessImageNameW(handle, 0, self.image, c.byref(size)):
                            raise OSError
                        live[key] = Path(self.image.value).name.casefold() == WEBVIEW2
                finally:
                    _winapi.CloseHandle(handle)
            except OSError:
                self.helpers.failures += 1
        return live

    async def wait(self):
        import _winapi

        while _winapi.WaitForSingleObject(self.process, 0) == _winapi.WAIT_TIMEOUT:
            await asyncio.sleep(0.001)
        return _winapi.GetExitCodeProcess(self.process)

    def stop(self):
        if not self.api.TerminateJobObject(self.job, 1):
            raise OSError

    async def start(self, command, root, env, stack, helpers):
        # Retain the primary thread handle until job assignment. A running
        # launcher could otherwise spawn the seed before the observer attaches.
        import _winapi
        import msvcrt
        from asyncio.windows_utils import PipeHandle, pipe

        self.helpers = helpers
        rx, tx = pipe(overlapped=(True, False))
        source = stack.enter_context(PipeHandle(rx))
        with PipeHandle(tx), open(os.devnull, "r+b") as null:
            sink = msvcrt.get_osfhandle(null.fileno())
            for h in (sink, tx):
                os.set_handle_inheritable(h, True)
            startup_info = subprocess.STARTUPINFO(
                dwFlags=subprocess.STARTF_USESTDHANDLES, hStdInput=sink, hStdError=sink,
                hStdOutput=tx, lpAttributeList={"handle_list": [sink, tx]},
            )
            self.process, thread, self.pid, _ = _winapi.CreateProcess(
                command[0], subprocess.list2cmdline(command), None, None, True,
                0x00000004, env, str(root), startup_info,  # CREATE_SUSPENDED
            )
        stack.callback(_winapi.CloseHandle, self.process)
        try:
            if not self.api.AssignProcessToJobObject(self.job, self.process):
                raise OSError
            reader = asyncio.StreamReader(limit=4096)
            transport, _ = await asyncio.get_running_loop().connect_read_pipe(
                lambda: asyncio.StreamReaderProtocol(reader), source)
            stack.callback(transport.close)
            if self.api.ResumeThread(thread) != 1:
                raise OSError
            return reader
        except BaseException:
            _winapi.TerminateProcess(self.process, 1)
            raise
        finally:
            _winapi.CloseHandle(thread)


class BSDInfo(c.Structure):
    # XNU proc_bsdinfo (PROC_PIDTBSDINFO). The session leader has its own group.
    _fields_ = [
        ("status_fields", c.c_uint32 * 3), ("pid", c.c_uint32), ("parent", c.c_uint32),
        ("credentials_reserved", c.c_uint32 * 7), ("comm", c.c_char * 16),
        ("name", c.c_char * 32), ("files", c.c_uint32), ("group", c.c_uint32),
        ("job_tty_nice", c.c_uint32 * 4), ("sec", c.c_uint64), ("usec", c.c_uint64),
    ]


class MacChildren:
    """Follow child links only. Services parented by launchd are out of scope."""

    def __init__(self, root, helpers):
        self.root, self.helpers = root, helpers
        self.proc = c.CDLL("/usr/lib/libproc.dylib")
        self.proc.proc_listchildpids.argtypes = [c.c_int, c.c_void_p, c.c_int]
        self.proc.proc_pidinfo.argtypes = [c.c_int, c.c_int, c.c_uint64, c.c_void_p, c.c_int]

    def snapshot(self):
        live, pending = {}, [self.root]
        while pending:
            parent = pending.pop()
            ids = (c.c_int * 256)()
            n = self.proc.proc_listchildpids(parent, ids, c.sizeof(ids))
            if not 0 <= n < len(ids):
                raise OSError
            for pid in ids[:n]:
                info = BSDInfo()
                if (self.proc.proc_pidinfo(pid, 3, 0, c.byref(info), c.sizeof(info)) != c.sizeof(info)
                        or info.pid != pid or info.parent != parent or info.group != self.root):
                    self.helpers.failures += 1
                    continue
                live[pid, info.sec, info.usec] = info.name.startswith(b"com.apple.WebKit.")
                pending.append(pid)
        return live


def command(executable, port):
    return [str(executable), "--check-recovery", str(port)]


async def drain(reader):
    raw = b""
    while chunk := await reader.read(4096):
        raw += chunk[:shared.MAX_RESULT + 1 - len(raw)]
    return raw


async def launch(executable, root, port, row, job):
    env = shared.environment(root)
    args = command(executable, port)
    helpers = Helpers()
    with ExitStack() as stack:
        start = time.perf_counter_ns()
        if job:
            reader = await job.start(args, root, env, stack, helpers)
            wait, stop, snapshot = job.wait, job.stop, job.snapshot
        else:
            child = await asyncio.create_subprocess_exec(
                *args, cwd=root, env=env, start_new_session=True,
                stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.DEVNULL, limit=4096,
            )
            reader, wait = child.stdout, child.wait

            def stop():
                os.killpg(child.pid, signal.SIGKILL)

            try:
                snapshot = MacChildren(child.pid, helpers).snapshot
            except (OSError, AttributeError):
                helpers.failures += 1
                snapshot = None

        observer = asyncio.create_task(helpers.observe(snapshot)) if snapshot else None
        raw = b""
        try:
            async with asyncio.timeout(TIMEOUT - (time.perf_counter_ns() - start) / 1e9):
                raw = await drain(reader)
                row["exit_code"] = await wait()
        except TimeoutError:
            row["errors"].append("timeout")
        finally:
            try:
                if "exit_code" not in row:
                    with suppress(ProcessLookupError):
                        stop()
                    async with asyncio.timeout(5):
                        await drain(reader)
                        row["exit_code"] = await wait()
            finally:
                row["launch_to_exit_ns"] = time.perf_counter_ns() - start
                if observer:
                    observer.cancel()
                    with suppress(asyncio.CancelledError):
                        await observer
                helpers.record(row)
        if job:
            info = job.query(1, JobAccounting())  # JobObjectBasicAccountingInformation
            row["helpers"].update(
                job_descendants=info.total - 1, active_at_exit=info.active,
                job_cpu_ns=(info.kernel + info.user) * 100,
                job_peak_commit_bytes=job.query(9, JobLimits()).peak_job,
                unsampled_descendants=max(0, info.total - 1 - len(helpers.seen)),
            )
    if row["exit_code"] != 0:
        row["errors"].append("nonzero_exit")
    elif "timeout" not in row["errors"]:
        try:
            row.update(metrics(raw, row["launch_to_exit_ns"]))
        except (ValueError, RecursionError):
            row["errors"].append("invalid_result")
    if (any(p.name.startswith("rustriva-") for p in (root / "tmp").iterdir())
            or os.path.lexists(Path(env["LOCALAPPDATA"]) / "Rustriva")
            or os.path.lexists(Path(env["HOME"]) / "Library/Application Support/Rustriva")):
        row["errors"].append("profile_residue")


async def replay(executable):
    row = {"errors": [], "scratch_cleanup": False}
    fixture = shared.Fixture()
    scratch = None
    try:
        with startup.temporary_profile() as scratch, ExitStack() as stack:
            async with await asyncio.start_server(
                    fixture.accept, shared.LOOPBACK, 0, limit=4096) as server:
                port = server.sockets[0].getsockname()[1]
                await fixture.control(port)
                if fixture.connections != 1 or fixture.requests != 1:
                    raise ValueError
                job = None
                try:
                    job = WindowsJob(stack) if sys.platform == "win32" else None
                    await launch(executable, Path(scratch), port, row, job)
                except (OSError, RuntimeError, ValueError, AttributeError, c.ArgumentError):
                    row["errors"].append("process_failed")
                await asyncio.sleep(GRACE_MS / 1000)
                await fixture.control(port)
                if job and "helpers" in row:
                    row["helpers"]["active_after_grace"] = job.query(1, JobAccounting()).active
            await asyncio.gather(*fixture.pending)
    except (OSError, EOFError, ValueError, RuntimeError):
        row["errors"].append("setup_or_cleanup_failed")
    if scratch is not None:
        row["scratch_cleanup"] = not os.path.lexists(scratch)
        if not row["scratch_cleanup"]:
            row["errors"].append("cleanup_failed")
    fixture.record(row)
    return row


async def measure(executable, runs):
    report = {
        "workload": "desktop-recovery-v1", "platform": sys.platform, "machine": platform.machine(),
        "os_build": sys.getwindowsversion().build if sys.platform == "win32" else platform.release(),
        "python": list(sys.version_info[:3]), "binary_sha256": startup.digest(executable),
        "harness_sha256": {p.name: startup.digest(p) for p in (
            Path(__file__), Path(shared.__file__), Path(startup.__file__),
            HERE.parent / "tools/smoke-browser.py")},
        "clock": "perf_counter_ns",
        "clock_resolution_ns": round(time.get_clock_info("perf_counter").resolution * 1e9),
        "timeout_seconds": TIMEOUT, "post_exit_ms": GRACE_MS,
        "traffic_scope": "fixture_tcp_only", "cache_and_load": "uncontrolled",
        "helper_period_ms": PERIOD_MS,
        "helper_scope": "windows_job" if sys.platform == "win32" else "macos_child_tree_same_group",
        "engine_family": "WebView2" if sys.platform == "win32" else "WKWebView",
        "engine_version": "not_measured", "os_trace": "not_collected",
        "browser_comparison": "blocked",
        "exclusions": ["other_network_traffic", "external_services", "verified_engine_roles",
                       "full_tree_resources", "visible_input", "tab_wake", "live_migration"],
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


def main(args):
    parser = shared.Parser(description=__doc__, allow_abbrev=False)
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
