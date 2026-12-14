"""Point samples of our own Rustriva child only. Never enumerate other processes."""

import ctypes as c
import sys
import time


class ProcessMemoryCountersEx(c.Structure):
    _fields_ = [
        ("cb", c.c_uint32), ("faults", c.c_uint32),
        ("peak_working_set", c.c_size_t), ("working_set", c.c_size_t),
        ("quota_and_pagefile", c.c_size_t * 6), ("private_usage", c.c_size_t),
    ]


def windows(pid):
    kernel = c.WinDLL("kernel32")
    kernel.OpenProcess.argtypes = [c.c_uint32, c.c_int, c.c_uint32]
    kernel.OpenProcess.restype = c.c_void_p
    kernel.CloseHandle.argtypes = [c.c_void_p]
    kernel.GetProcessTimes.argtypes = [c.c_void_p] + [c.POINTER(c.c_uint64)] * 4
    kernel.K32GetProcessMemoryInfo.argtypes = [
        c.c_void_p, c.POINTER(ProcessMemoryCountersEx), c.c_uint32,
    ]
    handle = kernel.OpenProcess(0x0400 | 0x0010, 0, pid)  # QUERY_INFORMATION | VM_READ
    if not handle:
        raise OSError
    try:
        times = [c.c_uint64() for _ in range(4)]
        counters = ProcessMemoryCountersEx()
        counters.cb = c.sizeof(counters)
        if not (kernel.GetProcessTimes(handle, *(c.byref(t) for t in times))
                and kernel.K32GetProcessMemoryInfo(handle, c.byref(counters), counters.cb)):
            raise OSError
        # The exit FILETIME is undefined for a live process.
        created, _, kernel_time, user_time = (t.value for t in times)
        return created, {
            "cpu_ns": (kernel_time + user_time) * 100,
            "private_commit_bytes": counters.private_usage,
            "working_set_bytes": counters.working_set,
        }
    finally:
        kernel.CloseHandle(handle)


class RusageV0(c.Structure):
    # XNU bsd/sys/resource.h, RUSAGE_INFO_V0, without child or lifetime counters.
    _fields_ = [
        ("uuid", c.c_ubyte * 16), ("user", c.c_uint64), ("system", c.c_uint64),
        ("wakeups_pageins_wired", c.c_uint64 * 4),
        ("resident", c.c_uint64), ("footprint", c.c_uint64),
        ("start", c.c_uint64), ("exit", c.c_uint64),
    ]


def macos(pid):
    proc = c.CDLL("/usr/lib/libproc.dylib")
    system = c.CDLL("/usr/lib/libSystem.B.dylib")
    proc.proc_pid_rusage.argtypes = [c.c_int, c.c_int, c.POINTER(RusageV0)]
    system.mach_timebase_info.argtypes = [c.POINTER(c.c_uint32)]
    info = RusageV0()
    ratio = (c.c_uint32 * 2)()
    if (proc.proc_pid_rusage(pid, 0, c.byref(info)) or info.exit
            or system.mach_timebase_info(ratio) or not all(ratio)):
        raise OSError
    return info.start, {
        "cpu_ns": (info.user + info.system) * ratio[0] // ratio[1],
        "physical_footprint_bytes": info.footprint, "resident_bytes": info.resident,
    }


class Host:
    def __init__(self, process, start):
        self.process = process
        self.start = start
        self.created = None
        self.read = windows if sys.platform == "win32" else macos

    def sample(self):
        before = time.perf_counter_ns()
        try:
            created, counters = self.read(self.process.pid)
        except (OSError, AttributeError, c.ArgumentError):
            return {"error": "host_counters_unavailable"}
        after = time.perf_counter_ns()
        if (self.process.returncode is not None or not created
                or self.created not in (None, created)):
            return {"error": "host_identity_changed"}
        self.created = created
        return {"elapsed_ns": after - self.start, "read_ns": after - before, **counters}


def idle_delta(first, last):
    if "error" in first or "error" in last:
        return {"error": "incomplete_idle_samples"}
    cpu = last["cpu_ns"] - first["cpu_ns"]
    wall = last["elapsed_ns"] - first["elapsed_ns"]
    if cpu < 0 or wall <= 0:
        return {"error": "invalid_idle_delta"}
    return {"wall_ns": wall, "cpu_ns": cpu, "cpu_seconds_per_wall_second": round(cpu / wall, 6)}
