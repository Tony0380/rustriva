"""Time the release CLI on deterministic favorites files. No browser is run."""

import hashlib
import json
import math
import os
import platform
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def fixture(links):
    lines = ["<!DOCTYPE NETSCAPE-Bookmark-file-1>", "<DL><p>"]
    for folder in range(links // 100):
        lines.extend([f"<DT><H3>Group {folder}</H3>", "<DL><p>"])
        for i in range(folder * 100, folder * 100 + 100):
            address = i - 1 if i % 10 == 9 else i
            lines.append(f'<DT><A HREF="https://example.test/{address}">Café {i}</A>')
        lines.append("</DL><p>")
    lines.extend(["<DT><H3>Empty</H3>", "<DL><p></DL><p>", "</DL><p>"])
    return "\n".join(lines).encode("utf-8")


def measure(executable, path, count):
    expected = f"folders={count // 100 + 1} favorites={count} skipped_links=0"
    start = time.perf_counter_ns()
    run = subprocess.run(
        [executable, "favorites", path], capture_output=True, timeout=30, check=True
    )
    elapsed = time.perf_counter_ns() - start
    if run.stdout.decode("ascii").strip() != expected or run.stderr:
        raise RuntimeError("Unexpected CLI output")
    return elapsed


def main():
    root = Path(__file__).resolve().parents[1]
    binary = root / "target" / "release" / ("rustriva-inspect.exe" if os.name == "nt" else "rustriva-inspect")
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    results = {
        "os": platform.system(),
        "machine": platform.machine(),
        "binarySha256": digest,
        "clock": "perf_counter_ns",
        "scope": "warm file, new CLI process through exit and output capture",
        "schedule": "one warm-up per size, then 30 blocks alternating AB and BA",
        "cases": [],
    }
    sizes = [1000, 10000]
    with tempfile.TemporaryDirectory(prefix="rustriva-inspector-") as directory:
        files = {}
        samples = {size: [] for size in sizes}
        for size in sizes:
            files[size] = Path(directory) / f"synthetic-{size}.html"
            files[size].write_bytes(fixture(size))
            measure(binary, files[size], size)
        for block in range(30):
            for size in (sizes if block % 2 == 0 else reversed(sizes)):
                samples[size].append(measure(binary, files[size], size))
        for size in sizes:
            data = samples[size]
            results["cases"].append({
                "favorites": size,
                "bytes": files[size].stat().st_size,
                "sha256": hashlib.sha256(files[size].read_bytes()).hexdigest(),
                "medianMs": round(statistics.median(data) / 1e6, 3),
                "p95Ms": round(sorted(data)[math.ceil(len(data) * .95) - 1] / 1e6, 3),
                "samplesNs": data,
            })
    if Path(directory).exists():
        raise RuntimeError("Fixture cleanup failed")
    if hashlib.sha256(binary.read_bytes()).hexdigest() != digest:
        raise RuntimeError("CLI changed during measurement")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
