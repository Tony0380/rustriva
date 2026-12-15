"""Supervised launch, memory and restore comparison for two native browsers."""

import argparse
import asyncio
from contextlib import closing
import ctypes
import json
import math
import os
from pathlib import Path
import platform
import random
import sqlite3
import statistics
import subprocess
import sys
import time
import zipfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import import_workload
import phase10_fixture
import phase10_native as native
import startup
from workloads import Checkpoint, CheckpointError

PAIRS = 10
REOPENS = 3
TABS = 50
PROBE_SECONDS = 60
RAM_SETTLE_SECONDS = 2
RAM_INTERVAL_SECONDS = 0.25
RAM_POINTS = 3
QUIET_SECONDS = 0.5
HOST_OVERRIDES = ("RUSTRIVA_MANAGED_POLICY", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                  "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", "WEBVIEW2_USER_DATA_FOLDER")
ERRORS = (OSError, ValueError, RuntimeError, TypeError, LookupError, sqlite3.Error,
          ctypes.ArgumentError, subprocess.SubprocessError, zipfile.BadZipFile)


def orders(seed):
    first = random.Random(seed).choice(("AB", "BA"))
    return [first if index % 2 == 0 else first[::-1] for index in range(PAIRS)]


def operator_shape(text, total):
    fields = text.split()
    native.require(len(fields) == 5 and all(field.isascii() and len(field) <= 3 for field in fields)
                   and all(field.isdecimal() for field in fields[:4])
                   and (fields[4] == "?" or fields[4].isdecimal()), "invalid_operator_readback")
    windows, logical, selected, blanks = map(int, fields[:4])
    loaded = None if fields[4] == "?" else int(fields[4])
    native.require(blanks <= logical and (loaded is None or loaded <= logical), "invalid_tab_counts")
    result = {"windows": windows, "logical_tabs": logical, "selected_ordinal": selected,
              "observed_blank_tabs": blanks, "observed_loaded_tabs": loaded}
    return result, (windows, logical, selected, blanks) == (1, total, total, total - 1)


def events_of(record, page, kind):
    return [event for event in record["events"] if event["page"] == page and event["kind"] == kind]


def fixture_verified(record, pages):
    if record["rejected"] or len(record["events"]) != 3 * len(pages):
        return False
    expected = [(page, kind) for page in pages for kind in ("get", "ready", "click")]
    actual = [(event["page"], event["kind"]) for event in record["events"]]
    return (actual == expected and all(len({event["id"] for event in record["events"]
                                            if event["page"] == page}) == 1 for page in pages))


def compare_shapes(a, b):
    if (a["scale"] != b["scale"]
            or any(abs(a[key] - b[key]) > max(32, min(a[key], b[key]) * 0.05)
                   for key in ("width", "height"))):
        return False
    return True


def observed_engine(row):
    points = row["memory"]["points"]
    versions = {version for point in points for version in point["engine_versions"]}
    if len(versions) == 1 and all(point["engine_processes"] and len(point["engine_versions"]) == 1
                                  for point in points):
        return versions.pop()
    return None


def pair_status(arms):
    if set(arms) != {"A", "B"} or any(row["status"] != "verified" for row in arms.values()):
        return "incomplete", ["arm_not_verified"]
    a, b = arms["A"], arms["B"]
    reasons = []
    for label, x, y in (("startup", a["startup"], b["startup"]),
                        ("reopen", a["reopens"][0], b["reopens"][0])):
        if any(row["projection"]["observed_loaded_tabs"] != 1 for row in (x, y)):
            reasons.append(f"{label}_loaded_tabs_unmatched")
        if not compare_shapes(x["viewport"], y["viewport"]):
            reasons.append(f"{label}_viewport_unmatched")
        if any(row["memory"]["scope"] != "windows_job" for row in (x, y)):
            reasons.append(f"{label}_process_attribution_partial")
        elif any(observed_engine(row) is None for row in (x, y)):
            reasons.append(f"{label}_engine_membership_unverified")
        if any(len(row["memory"]["points"]) != RAM_POINTS or row["memory"]["read_errors"]
               for row in (x, y)):
            reasons.append(f"{label}_memory_unavailable")
    if not reasons and any(observed_engine(arm["startup"]) != observed_engine(arm["reopens"][0])
                           for arm in (a, b)):
        reasons.append("engine_version_changed_within_pair")
    return ("noncomparable" if reasons else "matched"), reasons


def distribution(values):
    low, _, high = statistics.quantiles(values, n=4, method="inclusive")
    return {"median": statistics.median(values), "p95": sorted(values)[math.ceil(len(values) * 0.95) - 1],
            "iqr": high - low}


def paired_memory(blocks):
    planned = [block["order"] for block in blocks]
    if (len(blocks) != PAIRS or planned[0] not in ("AB", "BA")
            or any(left[::-1] != right for left, right in zip(planned, planned[1:]))
            or any(block["status"] != "matched" for block in blocks)):
        return None
    output = {}
    for point in ("startup", "reopen"):
        output[point] = {}
        for key in native.OwnedWindows.keys:
            samples = {"A": [], "B": []}
            for block in blocks:
                for arm, values in samples.items():
                    row = block["arms"][arm]
                    measurement = row["startup"] if point == "startup" else row["reopens"][0]
                    values.append(statistics.median(sample[key] for sample in measurement["memory"]["points"]))
            a, b = samples["A"], samples["B"]
            output[point][key] = {
                "A": distribution(a), "B": distribution(b),
                "B_minus_A": distribution([candidate - reference for reference, candidate in zip(a, b)]),
            }
    return output


def graph_snapshot(path, address):
    """Validate the stopped, owned candidate profile independently of the visible shell."""
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=1)) as db:
        native.require(db.execute("PRAGMA quick_check").fetchall() == [("ok",)]
                       and not db.execute("PRAGMA foreign_key_check").fetchall(),
                       "candidate_profile_integrity_failed")
        profile = db.execute("SELECT id, identity, active FROM profile").fetchall()
        windows = db.execute("SELECT id, position, active FROM windows").fetchall()
        workspaces = db.execute("SELECT window_id, id, position, selected FROM workspaces").fetchall()
        tabs = db.execute("SELECT window_id, workspace, id, position, address, pinned, group_id "
                          "FROM tabs ORDER BY position").fetchall()
    native.require(len(profile) == len(windows) == len(workspaces) == 1 and len(tabs) == TABS,
                   "candidate_profile_shape_changed")
    owner, identity, active_window = profile[0]
    window, _, active_space = windows[0]
    parent, workspace, _, selected = workspaces[0]
    native.require(owner == (1).to_bytes(16, "big") and active_window == window == parent
                   and active_space == workspace and selected == tabs[-1][2]
                   and all(row[:2] == (window, workspace) and row[3:] == (
                       index, address if index == TABS - 1 else None, 0, None)
                       for index, row in enumerate(tabs)), "candidate_profile_selection_or_order_changed")
    return identity, windows[0], workspaces[0], tuple(tabs)


def command(executable, arm, root, reopening):
    if arm == "B":
        return [str(executable), "--profile", "1"]
    flags = ["--restore-last-session"] if reopening else ["about:blank"]
    return [str(executable), f"--user-data-dir={root / 'edge-data'}", "--no-first-run",
            "--no-default-browser-check", *flags]


async def wait_click(fixture, page, owned=None, before=None):
    window_at = None
    async with asyncio.timeout(PROBE_SECONDS):
        while True:
            if window_at is None and owned is not None and owned.window_ready():
                window_at = time.perf_counter_ns()
            click = events_of(fixture.record(), page, "click")
            if click and (owned is None or window_at is not None):
                native.require(before is None or click[0]["ns"] >= before,
                               "fixture_click_preceded_selection_readback")
                return click[0], window_at
            await asyncio.sleep(0.02)


async def memory(owned, started):
    result = {"scope": owned.scope, "points": [], "read_errors": []}
    await asyncio.sleep(RAM_SETTLE_SECONDS)
    for point in range(RAM_POINTS):
        before = time.perf_counter_ns()
        try:
            if owned.scope == "windows_job":
                native.require(owned.foreground(), "owned_window_lost_foreground")
            result["points"].append({"elapsed_ns": before - started, **owned.memory(),
                                     "read_ns": time.perf_counter_ns() - before})
        except native.ObservationError as error:
            result["read_errors"].append({"point": point + 1, "reason": str(error)})
        except (OSError, ctypes.ArgumentError):
            result["read_errors"].append({"point": point + 1, "reason": "process_counters_unavailable"})
        if point + 1 < RAM_POINTS:
            await asyncio.sleep(RAM_INTERVAL_SECONDS)
    return result


def read_projection(row, total, message, ask):
    projection, matches = operator_shape(
        ask(message + " Enter windows tabs selected blanks loaded (? if loaded is unknown): "), total)
    row["projection"] = projection
    native.require(matches, "native_projection_mismatch")


async def close_natively(owned, ask):
    ask("Quit the owned browser normally, then press Enter here. ")
    async with asyncio.timeout(12):
        code = await owned.wait()
        native.require(code == 0, "native_clean_exit_failed")
        await native.wait_drained(owned)
    return code


def relative_requests(record, started):
    return {**record, "events": [{**event, "ns": event["ns"] - started}
                                 for event in record["events"]]}


async def visible(executable, arm, root, env, fixture, target, row, checkpoint, ask, *, reopen=False):
    fixture.begin()
    page = "restore" if reopen else "launch"
    message = "reopen the seeded profile" if reopen else "start a fresh regular profile"
    ask(f"Press Enter to {message} in {'Edge Standalone' if arm == 'A' else 'Rustriva'}. ")
    row.update(status="running", errors=[])
    checkpoint()
    started = time.perf_counter_ns()
    try:
        async with native.launch(command(executable, arm, root, reopen), root, env, target) as (owned, started):
            readback_at = None
            if reopen:
                row["before_activation"] = {}
                read_projection(row["before_activation"], TABS,
                                "Before selecting or loading any tab, inspect the restored layout.", ask)
                readback_at = time.perf_counter_ns()
                row["selection_observed_ns"] = readback_at - started
                passive = events_of(fixture.record(), page, "get")
                row["requests_before_activation"] = len(passive)
                if arm == "B":
                    native.require(not passive, "candidate_loaded_without_explicit_activation")
                print("Return to the selected tab. Use its saved address to activate the placeholder if "
                      "needed, then click Confirm fixture. Keep that window in front until prompted.", flush=True)
            else:
                print(f"Use the visible address bar keyboard shortcut to enter {fixture.origin}/launch. "
                      "Click Confirm fixture and keep the window in front until prompted.", flush=True)
            click, window_at = await wait_click(
                fixture, page, owned if not reopen and target == native.WINDOWS else None, readback_at)
            row["viewport"] = {key: click[key] for key in ("width", "height", "scale")}
            row["fixture_click_from_launch_ns"] = click["ns"] - started
            if window_at is not None:
                row["native_window_responded_from_launch_ns"] = window_at - started
            if not reopen:
                request = events_of(fixture.record(), page, "get")[0]["ns"]
                native.require(request >= started, "fixture_request_preceded_launch")
                row["launch_to_observed_address_acceptance_ns"] = request - started
                row["address_request_to_document_ready_ns"] = (
                    events_of(fixture.record(), page, "ready")[0]["ns"] - request)
            row["memory"] = await memory(owned, started)
            if reopen:
                read_projection(row, TABS, "Report the restored layout and loaded tabs at capture.", ask)
            else:
                read_projection(row, 1, "Report the startup layout and loaded tabs at capture.", ask)
                ask(f"Prepare 49 empty tabs followed by {fixture.origin}/restore in tab 50. "
                    "Remove the launch fixture tab, select tab 50, click Confirm fixture, "
                    "then press Enter here. ")
                await wait_click(fixture, "restore")
                row["seed"] = {}
                read_projection(row["seed"], TABS, "Report the seeded layout.", ask)
            checkpoint()
            row["exit_code"] = await close_natively(owned, ask)
            await asyncio.sleep(QUIET_SECONDS)
        expected = ("restore",) if reopen else ("launch", "restore")
        native.require(fixture_verified(fixture.record(), expected), "fixture_request_or_identity_mismatch")
        row["status"] = "verified"
    except native.ObservationError as error:
        row["errors"].append(str(error))
    except TimeoutError:
        row["errors"].append("probe_or_exit_timeout")
    except ERRORS:
        row["errors"].append("native_probe_failed")
    finally:
        row["fixture"] = relative_requests(fixture.record(), started)
        if row["status"] == "running":
            row["status"] = "incomplete"
        checkpoint()


async def run_arm(executable, files, arm, fixture, target, row, checkpoint, ask, reopens):
    row.update(status="running", startup={}, reopens=[], scratch_cleanup=False)
    checkpoint()
    directory = None
    try:
        native.unchanged(files)
        with startup.temporary_profile() as directory:
            root = Path(directory).resolve()
            env = import_workload.environment(root)
            # Keep the effective isolation identical throughout the same-profile reopens.
            env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1,localhost"
            profile_root = Path(env["LOCALAPPDATA"]) if target == native.WINDOWS else (
                Path(env["HOME"]) / "Library/Application Support")
            graph = profile_root / "Rustriva/Preview-0.2/Desktop-0.4/profile.sqlite"
            address = fixture.origin + "/restore"
            await visible(executable, arm, root, env, fixture, target, row["startup"], checkpoint, ask)
            if row["startup"]["status"] != "verified":
                return
            if arm == "A":
                native.require((root / "edge-data/Local State").is_file(), "edge_owned_profile_not_written")
            seeded = graph_snapshot(graph, address) if arm == "B" else None
            for _ in range(reopens):
                native.unchanged(files)
                reopening = {}
                row["reopens"].append(reopening)
                await visible(executable, arm, root, env, fixture, target, reopening, checkpoint, ask, reopen=True)
                if reopening["status"] != "verified":
                    return
                if arm == "B":
                    reopening["candidate_graph_matches_seed"] = graph_snapshot(graph, address) == seeded
                    native.require(reopening["candidate_graph_matches_seed"], "candidate_profile_identity_changed")
                reopening["same_profile_verified"] = True
                checkpoint()
            native.unchanged(files)
            row["status"] = "verified"
    except native.ObservationError as error:
        row["error"] = str(error)
    except ERRORS:
        row["error"] = "arm_setup_or_profile_readback_failed"
    finally:
        row["scratch_cleanup"] = directory is not None and not os.path.lexists(directory)
        if directory is not None and not row["scratch_cleanup"]:
            row["residual_scratch"] = directory
            row["error"] = "owned_scratch_cleanup_failed"
        if row["status"] == "running" or not row["scratch_cleanup"]:
            row["status"] = "incomplete"
        checkpoint()


async def series(options, target, target_files, report, checkpoint, ask=input):
    with phase10_fixture.listen(options.port) as fixture:
        report["fixture_origin"] = fixture.origin
        checkpoint()
        if options.mode == "recovery":
            row = report["candidate"] = {}
            await run_arm(options.candidate, target_files["B"], "B", fixture, target,
                          row, checkpoint, ask, REOPENS)
            report["candidate_verified_reopens"] = sum(
                item.get("same_profile_verified", False) for item in row["reopens"])
            report["status"] = row["status"]
        else:
            for index, order in enumerate(report["planned_orders"], 1):
                block = {"number": index, "order": order, "status": "running", "arms": {}}
                report["pairs"].append(block)
                print(f"Pair {index}/{PAIRS}, order {order}.", flush=True)
                for arm in order:
                    row = block["arms"][arm] = {}
                    await run_arm(options.edge if arm == "A" else options.candidate, target_files[arm],
                                  arm, fixture, target, row, checkpoint, ask, 1)
                    if not row["scratch_cleanup"] or row.get("error") == "artifact_changed":
                        block.update(status="incomplete", reasons=["clean_series_could_not_continue"])
                        report["status"] = "incomplete"
                        return
                block["status"], block["reasons"] = pair_status(block["arms"])
                checkpoint()
            report["candidate_verified_reopens"] = sum(
                arm["status"] == "verified" for block in report["pairs"] for key, arm in block["arms"].items()
                if key == "B")
            statuses = {block["status"] for block in report["pairs"]}
            report["status"] = ("incomplete" if "incomplete" in statuses
                                else "noncomparable" if "noncomparable" in statuses else "matched")
            if report["status"] == "matched" and any(len(set(
                    observed_engine(block["arms"][arm]["startup"]) for block in report["pairs"])) != 1
                    for arm in ("A", "B")):
                report.update(status="noncomparable", series_reasons=["engine_version_changed_across_pairs"])
            if report["status"] == "matched" and (summary := paired_memory(report["pairs"])) is not None:
                report["paired_memory_descriptive"] = summary


def harness_hashes():
    paths = [Path(__file__), Path(phase10_fixture.__file__), Path(native.__file__),
             HERE / "host_metrics.py", HERE / "import_workload.py", HERE / "restore_workload.py",
             HERE / "startup.py", HERE / "workloads.py", native.ROOT / "tools/check-package-launch.py",
             native.ROOT / "tools/check-phase10-recovery.py"]
    return {path.name: native.digest(path) for path in paths}


def edge_pins(entries):
    entries = [item.split("=", 1) for item in entries]
    native.require(all(len(item) == 2 and native.SHA.fullmatch(item[1]) for item in entries),
                   "invalid_edge_sha256")
    pins = dict(entries)
    native.require(len(pins) == len(entries), "duplicate_edge_pin")
    return pins


def main(argv=None, *, default_mode=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    if default_mode is None:
        parser.add_argument("mode", choices=("paired", "recovery"))
    else:
        parser.set_defaults(mode=default_mode)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--edge", type=Path)
    parser.add_argument("--edge-version")
    parser.add_argument("--edge-sha256", action="append", default=[], metavar="NAME=SHA256")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--port", type=int, default=0, help="Local loopback port, or 0 for automatic allocation")
    parser.add_argument("--seed", type=int, default=10033)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--preflight", action="store_true", help="Verify pins without launching a browser")
    modes.add_argument("--coordinator-window", action="store_true", help="Run visible, supervised native probes")
    options = parser.parse_args(argv)
    edge_inputs = (options.edge, options.edge_version, options.edge_sha256)
    if (sys.version_info < (3, 11) or not 0 <= options.seed < 2**32 or not 0 <= options.port < 65536
            or not (all(edge_inputs) if options.mode == "paired" else not any(edge_inputs))
            or (options.coordinator_window and not sys.stdin.isatty())):
        parser.error("Use Python 3.11+, native paths and pins, a valid seed and port, "
                     "and an interactive terminal for visible runs.")
    writer = Checkpoint(options.output)
    report = {"workload": "browser-launch-memory-recovery", "mode": options.mode, "status": "preflight",
              "artifacts": {}, "fixture_template_sha256": phase10_fixture.fixture_digest(),
              "harness_sha256": harness_hashes(),
              "host": {"os": sys.platform, "os_build": platform.version(), "machine": platform.machine()},
              "scope": {"fixture": "one_loopback_origin_one_authored_document_per_checkpoint",
                        "regular_profiles": "fresh_owned_profile_per_arm",
                        "edge_first_launch_flags": ["--user-data-dir=<owned>", "--no-first-run",
                                                    "--no-default-browser-check", "about:blank"],
                        "edge_reopen_adds": "--restore-last-session",
                        "startup_observation": "visible_operator_address_input_to_fixture_get_includes_operator_time",
                        "macos_memory": "same_group_descendants_only_excludes_unattributed_launchd_services",
                        "ram_points": RAM_POINTS, "ram_settle_seconds": RAM_SETTLE_SECONDS,
                        "ram_interval_seconds": RAM_INTERVAL_SECONDS, "process_shutdown_grace_seconds": QUIET_SECONDS,
                        "inference": "descriptive_only"}}
    report.update(candidate_required_reopens=REOPENS, candidate_verified_reopens=0)
    if options.mode == "paired":
        report.update(seed=options.seed, planned_orders=orders(options.seed), pairs=[])

    def checkpoint():
        writer.write(report)

    try:
        checkpoint()
        target = native.native_platform()
        if options.coordinator_window:
            native.require(not any(key in os.environ for key in HOST_OVERRIDES),
                           "host_environment_overrides_present")
        options.candidate = options.candidate.resolve(strict=True)
        files_b, candidate = native.verify_candidate(options.candidate, options.archive, options.manifest,
                                                     options.revision, target)
        report["artifacts"]["B"] = candidate
        target_files = {"B": files_b}
        checkpoint()
        if options.mode == "paired":
            options.edge = options.edge.resolve(strict=True)
            native.verify_edge_profile_scope(target)
            target_files["A"], report["artifacts"]["A"] = native.verify_edge(
                options.edge, options.edge_version, edge_pins(options.edge_sha256), target)
        report["status"] = "preflight_verified" if options.preflight else "running"
        checkpoint()
        if not options.preflight:
            asyncio.run(series(options, target, target_files, report, checkpoint))
    except CheckpointError:
        print("Cannot write the requested fresh report.", file=sys.stderr)
        return 2
    except (KeyboardInterrupt, EOFError):
        report.update(status="incomplete", error="operator_interrupted")
        for block in report.get("pairs", ()):
            if block["status"] == "running":
                block.update(status="incomplete", reasons=["operator_interrupted"])
    except native.ObservationError as error:
        report.update(status="blocked", error=str(error))
    except ERRORS:
        report.update(status="blocked", error="preflight_or_series_failed")
    try:
        checkpoint()
    except CheckpointError:
        print("Cannot finalize the requested report.", file=sys.stderr)
        return 2
    print(f"Browser comparison {options.mode}: {report['status']}")
    return 0 if report["status"] in ("matched", "verified", "preflight_verified") else 1


if __name__ == "__main__":
    sys.exit(main())
