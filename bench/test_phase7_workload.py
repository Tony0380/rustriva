import asyncio
from contextlib import redirect_stderr
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import phase7_workload as perf


class Integrated(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.exe = self.root / "private-path-canary"
        self.exe.write_bytes(b"synthetic executable")
        self.digest = perf.startup.digest(self.exe)
        self.output = self.root / "report.json"
        self.order = []
        self.tab_probe = self.enterContext(patch.object(perf.workloads, "replay", side_effect=self.tabs))
        self.restore_probe = self.enterContext(
            patch.object(perf.restore_workload, "replay", side_effect=self.restore))
        self.import_probe = self.enterContext(
            patch.object(perf.import_workload, "replay", side_effect=self.import_items))

    def snapshot(self):
        data = self.output.read_text(encoding="utf-8")
        self.assertNotIn("private-path-canary", data)
        self.assertNotIn(str(self.root), data)
        return json.loads(data)

    async def tabs(self, exe, total, capacity, *, row, checkpoint):
        self.assertEqual(exe, self.exe)
        block = self.snapshot()["blocks"][-1]
        self.order.append(total)
        if total is None:
            self.assertEqual(block["engine_check"]["phase"], "probe")
            row["launch_to_exit_ns"] = 9_000_000
        else:
            self.assertEqual(block["mcp"][-1]["requested_tabs"], total)
            row.update(
                logical_tabs=total, launch_to_blank_inventory_ns=1_000_000,
                navigation=[{"click_echo_ns": 2_000_000}],
                workspace_switches=[{"retained_dom_ns": 3_000_000}, {"retained_dom_ns": 4_000_000}],
            )
        row.pop("phase")

    async def restore(self, exe):
        self.assertEqual(exe, self.exe)
        self.assertEqual(self.snapshot()["blocks"][-1]["restore"], {"phase": "probe"})
        self.order.append("restore")
        return {"errors": [], "launch_to_exit_ns": 8_000_000,
                "restore_us": 1000, "project_us": 2000, "late_rejected": True}

    async def import_items(self, exe):
        self.assertEqual(exe, self.exe)
        block = self.snapshot()["blocks"][-1]
        self.assertEqual(block["import"], {"phase": "probe"})
        self.assertTrue(block["restore"]["late_rejected"])
        self.order.append("import")
        return {"errors": [], "launch_to_exit_ns": 7_000_000, "apply_us": 1000,
                "reopen_us": 2000, "undo_us": 3000, "active_batches": 0}

    async def run_workload(self, **options):
        return await perf.measure(self.exe, self.digest, self.output, capacity=48, **options)

    async def test_integrates_existing_probes_in_separate_alternating_blocks(self):
        report = await self.run_workload(runs=2, role="baseline", revision="a" * 40)
        self.assertEqual(self.snapshot(), report)
        self.assertEqual(self.order, [1, 10, 48, None, "restore", "import",
                                      48, 10, 1, None, "restore", "import"])
        self.assertEqual(report["status"], "complete")
        self.assertTrue(report["complete"])
        self.assertEqual(report["role"], "baseline")
        self.assertEqual(report["declared_source_revision"], "a" * 40)
        self.assertEqual(report["binary_sha256"], self.digest)
        self.assertEqual(report["harness_sha256"], perf.harness_hashes())
        self.assertEqual(report["excluded_above_capacity"], [50, 100, 128])
        self.assertEqual(report["median_ms"]["mcp"][1]["b_to_a"], 4.0)
        self.assertEqual(report["median_ms"]["engine_check_launch_to_exit"], 9.0)
        self.assertEqual(report["median_ms"]["restore"],
                         {"launch_to_exit": 8.0, "restore": 1.0, "project": 2.0})
        self.assertEqual(report["median_ms"]["import"],
                         {"launch_to_exit": 7.0, "apply": 1.0, "reopen": 2.0, "undo": 3.0})

    async def test_failed_restore_keeps_exit_counts_and_stops_before_import(self):
        self.restore_probe.side_effect = None
        self.restore_probe.return_value = {"errors": ["nonzero_exit"], "exit_code": 19,
                                           "browser_connections": 0, "scratch_cleanup": True}
        report = await self.run_workload(runs=3)
        self.assertEqual(self.snapshot(), report)
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["stage"], "restore")
        self.assertFalse(report["complete"])
        self.assertNotIn("median_ms", report)
        block, = report["blocks"]
        self.assertEqual([row["logical_tabs"] for row in block["mcp"]], [1, 10, 48])
        self.assertEqual(block["restore"]["exit_code"], 19)
        self.assertEqual(block["restore"]["browser_connections"], 0)
        self.assertTrue(block["restore"]["scratch_cleanup"])
        self.assertNotIn("import", block)
        self.restore_probe.assert_awaited_once()
        self.import_probe.assert_not_awaited()

    async def test_cancellation_keeps_completed_probes_and_active_stage(self):
        started = asyncio.Event()
        cleanup = []

        async def hold(_):
            try:
                started.set()
                await asyncio.Future()
            finally:
                cleanup.append(True)

        self.import_probe.side_effect = hold
        task = asyncio.create_task(self.run_workload(runs=2))
        await asyncio.wait_for(started.wait(), 5)
        running = self.snapshot()
        self.assertEqual(running["status"], "running")
        self.assertEqual(running["stage"], "import")
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        stopped = self.snapshot()
        self.assertEqual(stopped, running | {"status": "interrupted"})
        self.assertNotIn("median_ms", stopped)
        self.assertTrue(stopped["blocks"][0]["restore"]["late_rejected"])
        self.assertEqual(stopped["blocks"][0]["import"], {"phase": "probe"})
        self.assertEqual(cleanup, [True])
        self.assertEqual(set(self.root.iterdir()), {self.exe, self.output})

    async def test_wrong_expected_hash_never_launches(self):
        report = await perf.measure(self.exe, "0" * 64, self.output, runs=1)
        self.assertEqual(self.snapshot(), report)
        self.assertEqual(report["error"], "unexpected_binary_sha256")
        self.assertEqual(report["binary_sha256"], self.digest)
        self.assertEqual(report["blocks"], [])
        self.tab_probe.assert_not_awaited()
        self.restore_probe.assert_not_awaited()
        self.import_probe.assert_not_awaited()

    async def test_incomplete_identity_checks_never_emit_medians(self):
        async def edit_binary(exe):
            row = await self.import_items(exe)
            exe.write_bytes(b"changed")
            return row

        self.import_probe.side_effect = edit_binary
        report = await self.run_workload(runs=1)
        self.assertEqual(report["error"], "binary_changed")
        self.assertNotIn("median_ms", self.snapshot())
        self.digest = perf.startup.digest(self.exe)
        self.output = self.root / "another.json"
        self.import_probe.side_effect = self.import_items
        with patch.object(perf, "harness_hashes", side_effect=[{"probe.py": "first"}, {}]):
            report = await self.run_workload(runs=1)
        self.assertEqual(report["error"], "harness_changed")
        self.assertFalse(self.snapshot()["complete"])
        self.assertNotIn("median_ms", report)

    async def test_output_collision_preserves_original_and_avoids_launch(self):
        self.output.write_text("original", encoding="utf-8")
        with self.assertRaises(perf.workloads.CheckpointError):
            await self.run_workload(runs=1)
        self.assertEqual(self.output.read_text(encoding="utf-8"), "original")
        self.assertEqual(set(self.root.iterdir()), {self.exe, self.output})
        self.tab_probe.assert_not_awaited()

    async def test_unexpected_error_persists_fixed_category(self):
        self.tab_probe.side_effect = OSError("private-path-canary")
        with self.assertRaises(OSError):
            await self.run_workload(runs=1)
        report = self.snapshot()
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["error"], "measurement_or_verification_failed")
        self.assertEqual(report["blocks"][0]["mcp"], [{"phase": "probe", "requested_tabs": 1}])
        self.assertNotIn("median_ms", report)


class Command(unittest.TestCase):
    def test_invalid_identity_and_unknown_options_do_not_echo_inputs(self):
        for extra in (["--revision", "private-path-canary"], ["--private-path-canary"]):
            with (redirect_stderr(io.StringIO()) as stderr,
                  patch.object(sys, "platform", "darwin"), self.subTest(extra=extra)):
                with self.assertRaises(SystemExit) as stopped:
                    perf.main(["private-path-canary", "--expect-sha256", "0" * 64,
                               "--output", "private-path-canary.json", *extra])
            self.assertEqual(stopped.exception.code, 2)
            self.assertNotIn("private-path-canary", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
