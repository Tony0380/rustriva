"""PERF-01 synthetic process calibration. No browser, profile or OS trace."""

from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess
import sys
import time


HELPER = Path(__file__).with_name("helper.py")
REPLAYS = {
    "input_echo": (b"input R42\n", b"R42\n"),
    "page_ready": (b"activate 42\n", b"fixture ready\n"),
}
BLOCKS = (("A", "B"), ("B", "A"))
TIMEOUT_NS = 3_000_000_000


def receive(pipe, expected):
    line = pipe.readline(64)
    received = time.perf_counter_ns()
    return received if line == expected else None


def observe(child, start, period_ns, markers):
    """Wait for exit, sampling only this launch's handle on independent ticks."""
    deadline = start + TIMEOUT_NS
    tick = start + period_ns
    while True:
        now = time.perf_counter_ns()
        if now >= deadline:
            raise subprocess.TimeoutExpired("helper", TIMEOUT_NS / 1e9)
        if now >= tick:
            if child.poll() is not None:
                return
            markers.setdefault("first_live_sample", now - start)
            # Never backfill missed ticks after a scheduling delay.
            tick = now + period_ns
        try:
            child.wait(timeout=(min(tick, deadline) - now) / 1e9)
            return
        except subprocess.TimeoutExpired:
            continue


def replay(endpoint, period_ns, reader):
    request, expected = REPLAYS[endpoint]
    markers = {"launch_request": 0}
    errors = []
    sample = {"replay": endpoint, "markers_ns": markers, "errors": errors}
    start = time.perf_counter_ns()
    try:
        child = subprocess.Popen(
            [sys.executable, "-I", "-B", "-S", str(HELPER)],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
    except OSError:
        errors.append("launch_failed")
        return sample

    markers["launched"] = time.perf_counter_ns() - start
    with child:
        reply = reader.submit(receive, child.stdout, expected)
        try:
            markers["probe_request"] = time.perf_counter_ns() - start
            child.stdin.write(request)
            child.stdin.close()
            observe(child, start, period_ns, markers)
        except subprocess.TimeoutExpired:
            errors.append("timeout")
        except OSError:
            errors.append("pipe_or_wait_failed")
        finally:
            if child.poll() is None:
                child.kill()
            child.wait(timeout=2)
            markers["exited"] = time.perf_counter_ns() - start

        if child.returncode != 0:
            errors.append("nonzero_exit")
        if "first_live_sample" not in markers:
            errors.append("missed_helper")
        try:
            received = reply.result(timeout=1)
        except (OSError, TimeoutError):
            received = None
        if received is None:
            errors.append("missing_or_invalid_reply")
        elif not markers["probe_request"] <= received - start <= markers["exited"]:
            errors.append("out_of_order_reply")
        else:
            markers[endpoint] = received - start
    return sample


def calibrate(period_ms):
    clock = time.get_clock_info("perf_counter")
    if not clock.monotonic:
        raise RuntimeError("Clock is not monotonic")
    samples = []
    with ThreadPoolExecutor(max_workers=1) as reader:
        for block, order in enumerate(BLOCKS, 1):
            for control in order:
                for endpoint in REPLAYS:
                    row = replay(endpoint, period_ms * 1_000_000, reader)
                    samples.append({"block": block, "control": control, **row})

    def count(marker):
        return sum(marker in row["markers_ns"] for row in samples)

    expected = sum(map(len, BLOCKS)) * len(REPLAYS)
    launched = count("launched")
    exited = count("exited")
    captured = count("first_live_sample")
    complete = expected == launched == exited == captured
    return {
        "fixture": "synthetic-pipes-v1",
        "platform": sys.platform,
        "python": list(sys.version_info[:3]),
        "clock": "perf_counter_ns",
        "clock_resolution_ns": round(clock.resolution * 1e9),
        "sample_period_ms": period_ms,
        "os_trace": "not_collected",
        "browser_comparison": "blocked",
        "calibration_passed": complete and all(not row["errors"] for row in samples),
        "helpers": {
            "expected": expected,
            "launched": launched,
            "exited": exited,
            "captured": captured,
            "missed": launched - captured,
        },
        "samples": samples,
    }


def main(args):
    if args not in ([], ["--coarse"]) or sys.version_info < (3, 11):
        print("Usage: Python 3.11+ bench/calibrate.py [--coarse]", file=sys.stderr)
        return 2
    try:
        report = calibrate(1000 if args else 10)
    except (OSError, RuntimeError, subprocess.SubprocessError):
        print("Calibration incomplete. Check clock and helper access.", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2))
    return 0 if report["calibration_passed"] else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
