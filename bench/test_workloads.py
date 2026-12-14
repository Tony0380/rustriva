"""Deterministic workload checks. No browser, subprocess, socket or OS inventory."""

import asyncio
from contextlib import nullcontext, redirect_stderr, redirect_stdout
import ctypes
from io import StringIO
import itertools
import json
from pathlib import Path
import struct
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, patch

import host_metrics
import startup
import workloads as bench


class Model(startup.Client):
    """The real client's inventory and denial checks over a bounded fake host."""

    def __init__(self, limit):
        self.ids = itertools.count(101)
        self.space = 7
        self.tabs = {7: [42]}
        self.selected = {7: 42}
        self.documents = {}
        self.done = set()
        self.limit = limit
        self.denials = 0

    async def initialize(self):
        pass

    async def call(self, tool, **args):
        tab = self.selected[self.space]
        if tool == "list_workspaces":
            return {"active": self.space, "workspaces": [{"id": x} for x in self.tabs]}
        if tool == "list_tabs":
            tabs = [{"id": x, "address": self.documents[x][0] if x in self.documents else None}
                    for x in self.tabs[self.space]]
            return {"active": tab, "tabs": tabs}
        if tool == "create_workspace":
            self.space = next(self.ids)
            self.selected[self.space] = next(self.ids)
            self.tabs[self.space] = [self.selected[self.space]]
        elif tool == "new_tab":
            if sum(map(len, self.tabs.values())) == self.limit:
                self.denials += 1
                raise startup.Rejected(tool)
            self.selected[self.space] = next(self.ids)
            self.tabs[self.space].append(self.selected[self.space])
        elif tool == "select_workspace":
            self.space = args["id"]
        elif tool == "select_tab":
            self.selected[self.space] = args["id"]
        elif tool == "navigate":
            self.documents[tab] = args["url"], 42 + len(self.documents)
        elif tool == "snapshot":
            marker = self.documents[tab][1]
            label = ("Done " if tab in self.done else "Start ") + str(marker)
            return {"ok": True, "title": f"PERF {marker}", "text": label,
                    "controls": [{"role": "button", "name": label, "index": tab}]}
        elif tool == "click" and args["index"] == tab:
            self.done.add(tab)
            return {"ok": True}
        else:
            raise AssertionError(tool)
        return {"active": self.selected[self.space], "workspace": self.space}


class Workloads(unittest.IsolatedAsyncioTestCase):
    async def run_model(self, model, total, capacity):
        row = {"requested_tabs": total}
        with (patch.object(startup, "Client", return_value=model),
              patch.object(host_metrics, "Host") as host,
              patch.object(asyncio, "sleep", new_callable=AsyncMock) as sleep):
            host.return_value.sample.side_effect = [
                {"cpu_ns": n, "elapsed_ns": 10*n} for n in range(1, 5)]
            await bench.exercise(None, "http://127.0.0.1:12345", row, bench.now(), capacity)
            sleep.assert_awaited_once_with(1)
        return row

    async def test_real_logical_counts_and_bounded_documents(self):
        for total, split in [(1, [1]), (10, [4, 3, 3]), (48, [16, 16, 16]), (50, [17, 17, 16]),
                             (100, [34, 33, 33]), (128, [43, 43, 42])]:
            for limit in ((48, 128) if total == 48 else (128,)):
                with self.subTest(total=total, limit=limit):
                    model = Model(limit)
                    row = await self.run_model(model, total, limit)
                    self.assertEqual(row["workspace_sizes"], split)
                    self.assertEqual(list(map(len, model.tabs.values())), split)
                    self.assertEqual(model.denials, int(total == limit))
                    self.assertEqual(len(model.documents), len(split))
                    self.assertEqual(set(model.documents), model.done)
                    self.assertEqual(row["loaded_tabs"], len(split))
                    self.assertEqual(row["blank_tabs"], total - len(split))
                    self.assertEqual([s["to"] for s in row["workspace_switches"]],
                                     ["B", "A"] if total > 1 else [])
                    self.assertEqual(model.space, 7)
                    self.assertEqual(row["host"]["idle"]["cpu_seconds_per_wall_second"], 0.1)

    async def test_capacity_is_verified_and_never_silently_truncated(self):
        with self.assertRaises(startup.Rejected):
            await self.run_model(Model(48), 50, 128)
        with self.assertRaises(RuntimeError):
            await self.run_model(Model(128), 48, 48)

    async def test_inventory_rejects_reordering_wrong_selection_and_extra_loaded_tabs(self):
        client = AsyncMock()
        empty = {"address": None}
        for inventory in ((2, {1: empty, 2: empty}), (1, {2: empty, 1: empty}),
                          (1, {1: empty, 2: {"address": "private-canary"}})):
            client.inventory.return_value = inventory
            with self.assertRaises(RuntimeError):
                await bench.check_tabs(client, [1, 2])

    async def test_duplicate_address_requires_original_click_and_document(self):
        client = AsyncMock()
        client.call.return_value = {"active": 20, "workspace": 2}
        with patch.object(startup, "button", side_effect=TimeoutError) as probe:
            with self.assertRaises(TimeoutError):
                await bench.switch(client, {1: [10], 2: [20]}, 1, "same")
            probe.assert_awaited_once_with(client, "Done 43", "PERF 43")

    async def test_timeout_reaps_only_launched_process_and_drops_diagnostics(self):
        child = Mock(returncode=None)
        child.wait = AsyncMock(side_effect=[TimeoutError(), 1])
        server = SimpleNamespace(authority="127.0.0.1:56789")
        with (patch.object(startup, "temporary_profile", return_value=nullcontext("scratch")),
              patch.object(startup, "fixture", return_value=nullcontext(server)),
              patch.object(asyncio, "create_subprocess_exec", return_value=child) as spawn,
              patch.object(bench, "exercise", side_effect=RuntimeError("private-canary"))):
            result = await bench.replay("private-canary", 1, 128)
        self.assertEqual(result["error"], "timeout")
        self.assertNotIn("private-canary", json.dumps(result))
        self.assertEqual(spawn.call_args.args[1:],
                         ("--hidden", "--mcp", "--allow-origin", "http://" + server.authority))
        options = spawn.call_args.kwargs
        self.assertEqual(options["cwd"], "scratch")
        for key in ("TEMP", "TMP", "TMPDIR"):
            self.assertEqual(options["env"][key], "scratch")
        self.assertLessEqual(set(options["env"]), {"TEMP", "TMP", "TMPDIR", "SystemRoot", "WINDIR"})
        child.kill.assert_called_once()
        child.stdin.close.assert_called_once()
        self.assertEqual(child.wait.await_count, 2)

    async def test_native_restore_requires_exact_pass_two_requests_and_success(self):
        marker = (b"PASS: two live views, duplicate URL, delayed title rejected, "
                  b"SQLite identities and lazy restore\r\n")
        for replies, output, status in ((1, marker, 0), (3, marker, 0), (2, marker, 1),
                                        (2, b"private-canary", 0), (2, marker, 0)):
            server = SimpleNamespace(server_port=43210, served=replies, failed=False)
            with (patch.object(startup, "temporary_profile", return_value=nullcontext("scratch")),
                  patch.object(startup, "fixture", return_value=nullcontext(server)),
                  patch.object(bench.subprocess, "run",
                               return_value=Mock(stdout=output, returncode=status)) as run):
                row = await bench.replay("browser", None, 128)
            self.assertEqual(run.call_args.args[0], ["browser", "--check-engine", "43210"])
            self.assertNotIn("private-canary", json.dumps(row))
            self.assertEqual("error" not in row, (replies, output, status) == (2, marker, 0))

    async def test_failed_rows_stop_series_and_prevent_summary(self):
        with patch.object(bench, "replay", return_value={"error": "timeout"}) as replay:
            report = await bench.measure(Path(__file__), 2, 128)
        self.assertFalse(report["complete"])
        self.assertNotIn("median_ms", report)
        self.assertEqual(report["blocks"][0]["mcp"], [{"error": "timeout"}])
        replay.assert_awaited_once()

    async def test_legacy_exclusions_alternation_and_binary_guard(self):
        async def sample(exe, total, capacity):
            if total is None:
                return {"launch_to_exit_ns": 7000000}
            return {"logical_tabs": total, "launch_to_blank_inventory_ns": 1000000,
                    "navigation": [{"click_echo_ns": 2000000}],
                    "workspace_switches": [{"retained_dom_ns": 3000000}] * 2}

        with patch.object(bench, "replay", side_effect=sample):
            result = await bench.measure(Path(__file__), 2, 48)
            with patch.object(bench, "manifest", return_value={"binary_sha256": "wrong"}):
                changed = await bench.measure(Path(__file__), 1, 128)
        self.assertTrue(result["complete"])
        self.assertEqual(result["excluded_above_capacity"], [50, 100, 128])
        self.assertEqual([[s["logical_tabs"] for s in b["mcp"]] for b in result["blocks"]],
                         [[1, 10, 48], [48, 10, 1]])
        self.assertEqual(result["median_ms"]["mcp"][1]["a_to_b"], 3)
        self.assertEqual(result["median_ms"]["engine_check_launch_to_exit"], 7)
        self.assertEqual(changed["error"], "binary_changed")
        self.assertNotIn("median_ms", changed)


class Telemetry(unittest.TestCase):
    def test_previous_windows_report_reproduces_from_ordered_samples(self):
        source = Path(__file__).with_name("windows-phase2.json")
        report = json.loads(source.read_text(encoding="utf-8"))
        self.assertTrue(report["complete"])
        self.assertEqual(report["tiers"], [1, 10, 48])
        self.assertEqual(report["excluded_above_capacity"], [50, 100, 128])
        self.assertEqual(report["browser_comparison"], "blocked")
        self.assertEqual(report["resource_scope"], "rustriva_host_only_no_helpers")
        self.assertEqual(len(report["blocks"]), 3)
        self.assertEqual(report["median_ms"], bench.medians(report["blocks"], report["tiers"]))
        for index, block in enumerate(report["blocks"]):
            self.assertEqual(block["engine_check"]["responses"], 2)
            self.assertEqual(block["engine_check"]["loaded_after"], 0)
            order = report["tiers"][::-1] if index % 2 else report["tiers"]
            self.assertEqual([s["logical_tabs"] for s in block["mcp"]], order)
            for sample in block["mcp"]:
                total = sample["logical_tabs"]
                self.assertEqual(sample["workspace_sizes"], bench.split_tabs(total))
                self.assertEqual(sample["loaded_tabs"] + sample["blank_tabs"], total)
                self.assertEqual(sample["responses"], 1 if total == 1 else 3)
                self.assertEqual(sample["checked_limit"], total == 48)
                host = sample["host"]
                self.assertEqual(host["idle"], host_metrics.idle_delta(host["loaded"], host["after_idle"]))

    def test_windows_commit_and_working_set_are_distinct_from_peaks(self):
        def memory(handle, pointer, size):
            # Two DWORDs then nine SIZE_T fields, including working set and private usage.
            data = struct.pack("@II9N", size, 1, 200, 150, 0, 0, 0, 0, 0, 0, 100)
            self.assertEqual(len(data), size)
            ctypes.memmove(pointer, data, size)
            return 1

        def times(handle, *pointers):
            for pointer, value in zip(pointers, (99, 0, 2, 4)):
                pointer._obj.value = value
            return 1

        kernel = Mock()
        kernel.OpenProcess.return_value = 10
        kernel.GetProcessTimes.side_effect = times
        kernel.K32GetProcessMemoryInfo.side_effect = memory
        with patch.object(ctypes, "WinDLL", create=True, return_value=kernel):
            self.assertEqual(host_metrics.windows(22), (
                99, {"cpu_ns": 600, "private_commit_bytes": 100, "working_set_bytes": 150}))
        kernel.CloseHandle.assert_called_once_with(10)

    def test_mac_footprint_resident_and_non_unit_mach_timebase(self):
        def rusage(pid, flavor, pointer):
            self.assertEqual(flavor, 0)
            data = struct.pack("@16s10Q", b"", 3, 6, 0, 0, 0, 0, 500, 300, 123, 0)
            self.assertEqual(len(data), ctypes.sizeof(host_metrics.RusageV0))
            ctypes.memmove(pointer, data, len(data))
            return 0

        def timebase(ratio):
            ratio[:] = (125, 3)
            return 0

        lib = Mock()
        lib.proc_pid_rusage.side_effect = rusage
        lib.mach_timebase_info.side_effect = timebase
        with patch.object(ctypes, "CDLL", return_value=lib):
            self.assertEqual(host_metrics.macos(22), (
                123, {"cpu_ns": 375, "physical_footprint_bytes": 300, "resident_bytes": 500}))

    def test_pid_reuse_unavailable_and_counter_regression_are_not_zero(self):
        host = host_metrics.Host(SimpleNamespace(pid=8, returncode=None), 0)
        host.read = Mock(side_effect=[(1, {}), (2, {}), OSError("private-canary")])
        self.assertNotIn("error", host.sample())
        self.assertEqual(host.sample(), {"error": "host_identity_changed"})
        self.assertEqual(host.sample(), {"error": "host_counters_unavailable"})
        previous = {"cpu_ns": 12, "elapsed_ns": 3}
        for last in ({"error": "unavailable"}, {"cpu_ns": 10, "elapsed_ns": 4}, previous):
            self.assertIn("error", host_metrics.idle_delta(previous, last))

    def test_existing_output_and_unknown_options_do_not_echo_inputs(self):
        out, err = StringIO(), StringIO()
        with (redirect_stdout(out), redirect_stderr(err), patch.object(bench.sys, "platform", "darwin"),
              patch.object(bench, "measure") as measure):
            self.assertEqual(bench.main(["private-canary", "--output", __file__]), 2)
            with self.assertRaises(SystemExit):
                bench.main(["browser", "--private-canary"])
        measure.assert_not_called()
        self.assertNotIn("private-canary", out.getvalue() + err.getvalue())
        self.assertNotIn(__file__, out.getvalue() + err.getvalue())
