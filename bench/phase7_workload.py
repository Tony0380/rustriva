"""Run the local PERF-02 workload against one pinned native executable."""

import argparse
import asyncio
import hashlib
import os
from pathlib import Path
import re
import statistics
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import import_workload
import restore_workload
import startup
import workloads


def harness_hashes():
    return {
        **workloads.harness_hashes(),
        **{Path(module.__file__).name: startup.digest(Path(module.__file__))
           for module in (import_workload, restore_workload)},
        Path(__file__).name: startup.digest(Path(__file__)),
    }


def desktop_medians(blocks, stage, timers):
    rows = [block[stage] for block in blocks]
    return {
        key.removesuffix("_us"): round(statistics.median(row[key] for row in rows) / 1000, 3)
        for key in timers
    } | {
        "launch_to_exit": round(statistics.median(row["launch_to_exit_ns"] for row in rows) / 1e6, 3)
    }


async def measure(executable, expected_sha256, output, *, runs=3, capacity=128, role="standalone",
                  revision=None):
    tiers = [n for n in workloads.TIERS if n <= capacity]
    report = {
        "workload": "phase-seven-local-v1", "status": "running", "complete": False,
        "stage": "prepare", "role": role, "declared_source_revision": revision,
        "expected_binary_sha256": expected_sha256, "binary_sha256": None, "harness_sha256": {},
        "runs": runs, "capacity": capacity, "tiers": tiers,
        "excluded_above_capacity": [n for n in workloads.TIERS if n > capacity],
        "fixture_pages_sha256": {
            "mcp": [hashlib.sha256(page).hexdigest() for page in workloads.PAGES],
            "engine_check": [hashlib.sha256(page).hexdigest() for page in workloads.DUPLICATES],
        },
        "mcp_probe_period_ms": startup.PROBE_MS, "mcp_idle_requested_ms": 1000,
        "desktop_post_exit_ms": {"restore": restore_workload.GRACE_MS,
                                 "import": import_workload.GRACE_MS},
        "coverage": {
            "profile": "fresh_disposable_per_probe",
            "traffic": "loopback_fixture_observations_only",
            "mcp_resources": "rustriva_host_only_point_samples_and_idle_cpu",
            "restore_helpers": "windows_job" if sys.platform == "win32" else "macos_child_tree_same_group",
            "restore_helper_period_ms": restore_workload.PERIOD_MS,
            "import_resources": "not_measured",
            "workspace_switch": "retained_dom",
            "tab_wake": "not_measured",
            "recovery": "writer_exit_after_commit_then_lazy_projection",
            "import": "same_process_apply_reopen_undo",
        },
        "blocks": [],
    }
    writer = workloads.Checkpoint(output)

    def checkpoint():
        writer.write(report)

    checkpoint()
    try:
        report["harness_sha256"] = harness_hashes()
        report.update(workloads.manifest(executable))
        if report["binary_sha256"] != expected_sha256:
            report.update(status="failed", error="unexpected_binary_sha256")
            checkpoint()
            return report
        checkpoint()

        for index in range(runs):
            block = {"mcp": []}
            report["blocks"].append(block)
            order = tiers if index % 2 == 0 else list(reversed(tiers))
            for stage, total in [*(("mcp", n) for n in order),
                                 ("engine_check", None), ("restore", None), ("import", None)]:
                report["stage"] = stage
                row = {"phase": "probe"}
                if total is None:
                    block[stage] = row
                else:
                    row["requested_tabs"] = total
                    block["mcp"].append(row)
                checkpoint()
                if stage in ("mcp", "engine_check"):
                    await workloads.replay(executable, total, capacity, row=row, checkpoint=checkpoint)
                else:
                    probe = restore_workload.replay if stage == "restore" else import_workload.replay
                    row.update(await probe(executable))
                    if not row["errors"]:
                        row.pop("phase")
                if "error" in row or row.get("errors"):
                    report["status"] = "failed"
                    checkpoint()
                    return report
                checkpoint()

        report["stage"] = "verify"
        checkpoint()
        if startup.digest(executable) != report["binary_sha256"]:
            report.update(status="failed", error="binary_changed")
        elif harness_hashes() != report["harness_sha256"]:
            report.update(status="failed", error="harness_changed")
        else:
            medians = workloads.medians(report["blocks"], tiers)
            medians["restore"] = desktop_medians(report["blocks"], "restore", restore_workload.TIMERS)
            medians["import"] = desktop_medians(report["blocks"], "import", import_workload.TIMERS)
            report.update(status="complete", stage="complete", complete=True, median_ms=medians)
    except (asyncio.CancelledError, KeyboardInterrupt):
        report["status"] = "interrupted"
        checkpoint()
        raise
    except (OSError, RuntimeError, LookupError, TypeError, ValueError, AttributeError):
        report.update(status="failed", error="measurement_or_verification_failed")
        checkpoint()
        raise
    checkpoint()
    return report


def main(args):
    parser = workloads.Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("executable", type=Path)
    parser.add_argument("--expect-sha256", required=True, help="Known SHA-256 of the trusted executable")
    parser.add_argument("--revision", help="Source commit declared by the operator")
    parser.add_argument("--role", choices=("standalone", "baseline", "candidate"), default="standalone")
    parser.add_argument("--runs", type=int, default=3, help="Independent blocks (1 to 30)")
    parser.add_argument("--capacity", type=int, choices=(48, 128), default=128)
    parser.add_argument("--output", type=Path, required=True, help="New checkpoint file")
    options = parser.parse_args(args)
    if (sys.platform not in ("win32", "darwin") or sys.version_info < (3, 11)
            or not 1 <= options.runs <= 30
            or not re.fullmatch(r"[a-fA-F0-9]{64}", options.expect_sha256)
            or (options.revision is not None
                and not re.fullmatch(r"[a-fA-F0-9]{40}(?:[a-fA-F0-9]{24})?", options.revision))):
        parser.error("Invalid host, run count or build identity")
    try:
        executable = options.executable.resolve(strict=True)
        if not executable.is_file() or os.path.lexists(options.output):
            raise OSError
        report = asyncio.run(measure(
            executable, options.expect_sha256.lower(), options.output,
            runs=options.runs, capacity=options.capacity, role=options.role,
            revision=options.revision.lower() if options.revision else None,
        ))
        return 0 if report["complete"] else 1
    except (KeyboardInterrupt, asyncio.CancelledError):
        print("Workload interrupted.", file=sys.stderr)
        return 130
    except (workloads.CheckpointError, OSError, RuntimeError, LookupError, TypeError, ValueError,
            AttributeError):
        print("Cannot verify executable, run workload or write new report.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
