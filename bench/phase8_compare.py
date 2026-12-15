"""Compare two pinned Rustriva releases with the same native workload."""

import asyncio
from dataclasses import dataclass
import hashlib
import math
import os
from pathlib import Path
import random
import re
import statistics
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import phase7_workload as phase7

from phase7_workload import import_workload, restore_workload, startup, workloads

TIERS = (1, 10, 50, 128)
CAPACITY = 128
PROBES = tuple((f"tabs_{n}", n) for n in TIERS) + (
    ("engine_check", None), ("restore", None), ("import", None),
)
ERRORS = (OSError, RuntimeError, LookupError, TypeError, ValueError, AttributeError)
SHA256 = re.compile(r"[a-f0-9]{64}")
REVISION = re.compile(r"[a-f0-9]{40}(?:[a-f0-9]{24})?")


@dataclass(frozen=True)
class Build:
    executable: Path
    sha256: str
    revision: str


def block_orders(blocks, seed):
    first = random.Random(seed).choice(("AB", "BA"))
    return [first if index % 2 == 0 else first[::-1] for index in range(blocks)]


def harness_hashes():
    return phase7.harness_hashes() | {Path(__file__).name: startup.digest(Path(__file__))}


def expected_observations(stage, total):
    if total is not None:
        sizes = workloads.split_tabs(total)
        return {"exit_code": 0, "kill_requested": False, "agent_directory_remaining": False,
                "logical_tabs": total, "requested_tabs": total, "workspace_sizes": sizes,
                "checked_limit": total == CAPACITY, "loaded_tabs": len(sizes),
                "blank_tabs": total - len(sizes), "responses": len(sizes)}
    if stage == "engine_check":
        return {"exit_code": 0, "kill_requested": False, "agent_directory_remaining": False,
                "logical_tabs": 3, "loaded_before": 2, "loaded_after": 0, "responses": 2}
    desktop = {"exit_code": 0, "control_requests": 2, "browser_connections": 0,
               "browser_requests": 0, "cleanup": True, "errors": []}
    if stage == "restore":
        return desktop | restore_workload.EXPECTED | {"scratch_cleanup": True}
    return desktop | import_workload.EXPECTED


def exact_fields(row, expected):
    return all(type(row.get(key)) is type(value) and row[key] == value
               for key, value in expected.items())


def metric_paths(stage, total):
    if total is not None:
        paths = {key: (key,) for key in (
            "launch_to_blank_inventory_ns", "launch_to_first_get_ns", "launch_to_exit_ns", "shutdown_ns",
        )}
        paths.update({f"first_navigation_{key}": ("navigation", 0, key) for key in (
            "ack_ns", "document_ns", "click_echo_ns",
        )})
        if total > 1:
            paths.update({f"{direction}_{key}": ("workspace_switches", index, key)
                          for index, direction in enumerate(("a_to_b", "b_to_a"))
                          for key in ("ack_ns", "retained_dom_ns")})
        memory = (("private_commit_bytes", "working_set_bytes") if sys.platform == "win32"
                  else ("physical_footprint_bytes", "resident_bytes"))
        paths.update({f"host_{point}_{key}": ("host", point, key)
                      for point in ("blank_layout", "loaded", "after_idle") for key in memory})
        paths.update({"host_idle_cpu_ns": ("host", "idle", "cpu_ns"),
                      "host_idle_wall_ns": ("host", "idle", "wall_ns"),
                      "host_verified_cpu_ns": ("host", "verified", "cpu_ns")})
        return paths
    paths = {"launch_to_exit_ns": ("launch_to_exit_ns",)}
    if stage == "restore":
        paths.update({key: (key,) for key in restore_workload.TIMERS})
        if sys.platform == "win32":
            paths.update({key: ("helpers", key) for key in ("job_cpu_ns", "job_peak_commit_bytes")})
    if stage == "import":
        paths.update({key: (key,) for key in import_workload.TIMERS})
    return paths


def metric_values(row, stage, total):
    result = {}
    for metric, path in metric_paths(stage, total).items():
        value = row
        for key in path:
            value = value[key]
        if type(value) is not int or value < 0:
            raise ValueError
        result[metric] = value
    return result


def verification_error(row, stage, total):
    if "error" in row or row.get("errors") or "phase" in row:
        return "native_probe_failed"
    if not exact_fields(row, expected_observations(stage, total)):
        return "verification_mismatch"
    if total is not None:
        navigation = row.get("navigation")
        switches = row.get("workspace_switches")
        directions = ["B", "A"] if total > 1 else []
        if (not isinstance(navigation, list) or len(navigation) != row["loaded_tabs"]
                or not isinstance(switches, list) or len(switches) != len(directions)
                or any(not isinstance(switch, dict) or switch.get("to") != direction
                       for switch, direction in zip(switches, directions))):
            return "verification_mismatch"
    if stage == "restore" and sys.platform == "win32":
        if row.get("helpers", {}).get("active_after_grace") != 0:
            return "windows_job_not_drained"
    try:
        metric_values(row, stage, total)
    except (LookupError, TypeError, ValueError):
        return "missing_metric"
    return None


async def replay(executable, stage, total, row):
    if stage == "restore":
        row.update(await restore_workload.replay(executable))
    elif stage == "import":
        row.update(await import_workload.replay(executable))
    else:
        # The outer checkpoint records entry and exit. Disk writes inside a
        # timed probe would grow with the report and load the two arms differently.
        await workloads.replay(executable, total, CAPACITY, row=row)


def nearest_rank(values, percentile):
    ordered = sorted(values)
    return ordered[math.ceil(percentile * len(ordered)) - 1]


def distribution(values):
    q1, _, q3 = statistics.quantiles(values, n=4, method="inclusive")
    return {"median": statistics.median(values), "p95": nearest_rank(values, 0.95), "iqr": q3 - q1}


def paired_summary(blocks, seed):
    """Use complete pairs, with one observation per endpoint per arm per block."""
    pairs = [block for block in blocks if block["status"] == "matched"]
    if len(pairs) != len(blocks) or len(pairs) < 2:
        raise ValueError
    samples = []
    if len(pairs) >= 30:
        rng = random.Random(seed)
        ab, ba = ([i for i, block in enumerate(pairs) if block["order"] == order] for order in ("AB", "BA"))
        samples = [rng.choices(ab, k=len(ab)) + rng.choices(ba, k=len(ba)) for _ in range(5000)]

    result = {}
    for stage, total in PROBES:
        arm_values = {arm: [metric_values(block["arms"][arm][stage]["observations"], stage, total)
                            for block in pairs] for arm in "AB"}
        metrics = result[stage] = {}
        for endpoint in metric_paths(stage, total):
            a, b = ([row[endpoint] for row in arm_values[arm]] for arm in "AB")
            deltas = [candidate - baseline for baseline, candidate in zip(a, b)]
            summary = {
                "A": distribution(a), "B": distribution(b), "B_minus_A": distribution(deltas),
                "median_delta_by_order": {order: statistics.median(
                    delta for block, delta in zip(pairs, deltas) if block["order"] == order)
                    for order in ("AB", "BA")},
            }
            if all(a) and all(b):
                ratios = [candidate / baseline for baseline, candidate in zip(a, b)]
                summary["median_pair_ratio"] = round(statistics.median(ratios), 6)
                if samples:
                    bootstrap = sorted(statistics.median(ratios[i] for i in sample) for sample in samples)
                    summary["pair_ratio_bootstrap_95"] = [
                        round(bootstrap[math.ceil(p * len(bootstrap)) - 1], 6) for p in (0.025, 0.975)
                    ]
            metrics[endpoint] = summary
    return result


def inputs_match(builds, aa):
    same = builds["A"].sha256 == builds["B"].sha256
    return same == aa and (not aa or builds["A"].revision == builds["B"].revision)


async def compare(baseline, candidate, output, *, blocks=6, seed=808, aa=False):
    builds = {"A": baseline, "B": candidate}
    if not (2 <= blocks <= 30 and blocks % 2 == 0 and 0 <= seed < 2**32 and inputs_match(builds, aa)):
        raise ValueError
    if any(not SHA256.fullmatch(build.sha256) or not REVISION.fullmatch(build.revision)
           for build in builds.values()):
        raise ValueError
    report = {
        "workload": "phase-eight-paired-v1", "mode": "AA" if aa else "AB",
        "status": "running", "complete": False, "seed": seed, "planned_orders": block_orders(blocks, seed),
        "capacity": CAPACITY, "tiers": list(TIERS), "matched_blocks": 0, "blocks": [],
        "builds": {arm: {"declared_source_revision": build.revision, "expected_binary_sha256": build.sha256,
                         "binary_sha256": None} for arm, build in builds.items()},
        "fixture_pages_sha256": {name: [hashlib.sha256(page).hexdigest() for page in pages]
                                 for name, pages in (("mcp", workloads.PAGES), ("engine_check", workloads.DUPLICATES))},
        "desktop_control_sha256": hashlib.sha256(import_workload.RESPONSE).hexdigest(),
        "coverage": {
            "profile_reset": "fresh_disposable_per_probe", "startup": "fresh_hidden_process_to_mcp_inventory",
            "mcp_probe_ms": startup.PROBE_MS, "mcp_idle_ms": 1000, "mcp_resources": "host_only",
            "workspace_switch": "retained_dom", "tab_wake": "unmeasured",
            "restore_attribution": "windows_job" if sys.platform == "win32" else "macos_child_tree_same_group",
            "restore_observer_period_ms": restore_workload.PERIOD_MS,
            "restore_post_exit_ms": restore_workload.GRACE_MS, "import_post_exit_ms": import_workload.GRACE_MS,
            "traffic": "observed_loopback_only",
        },
    }
    writer = workloads.Checkpoint(output)
    block = record = None

    def stop(status, reason):
        report.update(status=status, complete=False, error=reason)
        report.pop("summary", None)
        if block is not None and block["status"] == "running":
            block["status"] = status
        if record is not None and record["status"] == "running":
            record.update(status=status, error=reason)
        writer.write(report)
        return report

    writer.write(report)
    try:
        environment = workloads.manifest(baseline.executable)
        report["builds"]["A"]["binary_sha256"] = environment.pop("binary_sha256")
        report["builds"]["B"]["binary_sha256"] = startup.digest(candidate.executable)
        report["environment"] = environment
        report["harness_sha256"] = harness_hashes()
        for arm, build in builds.items():
            if report["builds"][arm]["binary_sha256"] != build.sha256:
                return stop("failed", f"{arm}_unexpected_binary_sha256")
        for index, order in enumerate(report["planned_orders"], 1):
            block = {"number": index, "order": order, "status": "running", "arms": {}}
            report["blocks"].append(block)
            for arm in order:
                probes = block["arms"][arm] = {}
                build = builds[arm]
                if startup.digest(build.executable) != build.sha256:
                    return stop("failed", f"{arm}_binary_changed")
                for stage, total in PROBES:
                    record = probes[stage] = {"status": "running", "observations": {}}
                    writer.write(report)
                    row = record["observations"]
                    await replay(build.executable, stage, total, row)
                    error = verification_error(row, stage, total)
                    if error:
                        return stop("failed", error)
                    record["status"] = "verified"
                    writer.write(report)
                if startup.digest(build.executable) != build.sha256:
                    return stop("failed", f"{arm}_binary_changed")
            first = builds[order[0]]
            if startup.digest(first.executable) != first.sha256:
                return stop("failed", f"{order[0]}_binary_changed")
            if harness_hashes() != report["harness_sha256"]:
                return stop("failed", "harness_changed")
            block["status"] = "matched"
            report["matched_blocks"] += 1
            writer.write(report)
        report["summary"] = paired_summary(report["blocks"], seed)
        report.update(status="complete", complete=True)
        writer.write(report)
        return report
    except (asyncio.CancelledError, KeyboardInterrupt):
        stop("interrupted", "interrupted")
        raise
    except ERRORS:
        return stop("failed", "measurement_or_verification_failed")


def main(args):
    parser = workloads.Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("baseline", type=Path, help="Reconstructed release 0.6 executable (arm A)")
    parser.add_argument("candidate", type=Path, help="Candidate release executable (arm B)")
    for arm in ("baseline", "candidate"):
        parser.add_argument(f"--{arm}-sha256", required=True, help="Known executable SHA-256")
        parser.add_argument(f"--{arm}-revision", required=True, help="Source commit from the build record")
    parser.add_argument("--blocks", type=int, default=6, help="Even number of matched blocks, 2 to 30")
    parser.add_argument("--seed", type=int, default=808, help="Unsigned 32-bit scheduling and resampling seed")
    parser.add_argument("--aa", action="store_true", help="Calibrate with the same verified release in both arms")
    parser.add_argument("--output", type=Path, required=True, help="New checkpoint file")
    options = parser.parse_args(args)
    if sys.platform not in ("win32", "darwin") or sys.version_info < (3, 11):
        parser.error("Unsupported platform or Python version")
    try:
        baseline = Build(options.baseline.resolve(strict=True), options.baseline_sha256.lower(),
                         options.baseline_revision.lower())
        candidate = Build(options.candidate.resolve(strict=True), options.candidate_sha256.lower(),
                          options.candidate_revision.lower())
        if (not baseline.executable.is_file() or not candidate.executable.is_file()
                or os.path.lexists(options.output)):
            raise OSError
        report = asyncio.run(compare(baseline, candidate, options.output, blocks=options.blocks,
                                     seed=options.seed, aa=options.aa))
        if not report["complete"]:
            print("A comparison check failed. See the checkpoint.", file=sys.stderr)
        return 0 if report["complete"] else 1
    except (asyncio.CancelledError, KeyboardInterrupt):
        print("Comparison interrupted. See the checkpoint.", file=sys.stderr)
        return 130
    except (workloads.CheckpointError, *ERRORS):
        print("Cannot use the selected builds, schedule or report path.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
