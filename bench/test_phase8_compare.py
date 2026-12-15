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
import phase8_compare as perf


def native_observations(stage, total, time):
    row = perf.expected_observations(stage, total) | {"launch_to_exit_ns": time}
    if total is not None:
        navigation = {"ack_ns": time, "document_ns": time, "click_echo_ns": time}
        host = {"cpu_ns": time, "private_commit_bytes": time, "working_set_bytes": time,
                "physical_footprint_bytes": time, "resident_bytes": time}
        row.update(launch_to_blank_inventory_ns=time, launch_to_first_get_ns=time, shutdown_ns=time,
                   navigation=[navigation] * row["loaded_tabs"], workspace_switches=[],
                   host={name: host for name in ("blank_layout", "loaded", "after_idle", "verified")})
        row["host"]["idle"] = {"wall_ns": time, "cpu_ns": 0}
        if total > 1:
            row["workspace_switches"] = [{"to": to, "ack_ns": time, "retained_dom_ns": time}
                                         for to in ("B", "A")]
    if stage == "restore":
        row.update(restore_us=time, project_us=time, helpers={"active_after_grace": 0,
                   "job_cpu_ns": time, "job_peak_commit_bytes": time})
    if stage == "import":
        row.update(apply_us=time, reopen_us=time, undo_us=time)
    return row


class Comparison(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.baseline, self.candidate = [self.build(arm) for arm in "AB"]
        self.output = self.root / "paired.json"
        self.calls = []
        self.probe = self.enterContext(patch.object(perf, "replay", side_effect=self.probe_sample))

    def build(self, arm):
        path = self.root / f"private-path-{arm}"
        path.write_text(arm, encoding="ascii")
        return perf.Build(path, perf.startup.digest(path), arm.lower() * 40)

    def checkpoint(self):
        data = self.output.read_text(encoding="utf-8")
        self.assertNotIn("private-path", data)
        self.assertNotIn(str(self.root), data)
        return json.loads(data)

    async def probe_sample(self, exe, stage, total, row):
        arm = "A" if exe == self.baseline.executable else "B"
        sample = self.checkpoint()["blocks"][-1]["arms"][arm][stage]
        self.assertEqual(sample, {"status": "running", "observations": {}})
        self.calls.append((arm, stage, total))
        row.update(native_observations(stage, total, 100 if arm == "A" else 90))

    async def run_comparison(self, blocks=2):
        return await perf.compare(self.baseline, self.candidate, self.output, blocks=blocks)

    async def test_orders_work_identically_and_summarizes_paired_deltas(self):
        report = await self.run_comparison(blocks=4)
        self.assertEqual(report["status"], "complete")
        orders = perf.block_orders(4, 808)
        self.assertEqual(report["planned_orders"], orders)
        self.assertEqual(self.calls, [(arm, stage, total) for order in orders for arm in order
                                      for stage, total in perf.PROBES])
        self.assertEqual(self.checkpoint()["matched_blocks"], 4)
        self.assertEqual(report["builds"]["A"]["binary_sha256"], self.baseline.sha256)
        self.assertEqual(report["builds"]["B"]["binary_sha256"], self.candidate.sha256)
        primary = report["summary"]["tabs_50"]["a_to_b_retained_dom_ns"]
        self.assertEqual(primary, {"A": {"median": 100, "p95": 100, "iqr": 0},
                                   "B": {"median": 90, "p95": 90, "iqr": 0},
                                   "B_minus_A": {"median": -10, "p95": -10, "iqr": 0},
                                   "median_delta_by_order": {"AB": -10, "BA": -10},
                                   "median_pair_ratio": 0.9})
        self.assertNotIn("median_pair_ratio", report["summary"]["tabs_50"]["host_idle_cpu_ns"])

    async def test_mismatch_keeps_failed_probe_and_earlier_matched_block(self):
        arm_samples = 2 * len(perf.PROBES)

        async def change_count(exe, stage, total, row):
            await self.probe_sample(exe, stage, total, row)
            if len(self.calls) == arm_samples + 2:
                row["loaded_tabs"] += 1

        self.probe.side_effect = change_count
        report = await self.run_comparison(blocks=4)
        self.assertEqual(self.checkpoint()["matched_blocks"], 1)
        self.assertEqual(len(self.calls), arm_samples + 2)
        matched, failed = report["blocks"]
        self.assertEqual(matched["status"], "matched")
        self.assertEqual(failed["status"], "failed")
        arm, = failed["arms"].values()
        self.assertEqual(arm["tabs_1"]["status"], "verified")
        self.assertEqual(arm["tabs_10"]["observations"]["loaded_tabs"], 4)
        self.assertEqual(arm["tabs_10"]["error"], "verification_mismatch")
        self.assertNotIn("summary", report)

    async def test_interruption_preserves_active_probe_and_partial_observations(self):
        started = asyncio.Event()

        async def wait_on_restore(exe, stage, total, row):
            await self.probe_sample(exe, stage, total, row)
            if stage == "restore":
                row.clear()
                row["launch_to_exit_ns"] = 17
                started.set()
                await asyncio.Future()

        self.probe.side_effect = wait_on_restore
        task = asyncio.create_task(self.run_comparison())
        await asyncio.wait_for(started.wait(), 5)
        active = self.checkpoint()
        self.assertEqual(active["status"], "running")
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        report = self.checkpoint()
        self.assertEqual(report["status"], "interrupted")
        block, = report["blocks"]
        arm, = block["arms"].values()
        self.assertEqual(arm["engine_check"]["status"], "verified")
        self.assertEqual(arm["restore"], {"status": "interrupted", "error": "interrupted",
                                          "observations": {"launch_to_exit_ns": 17}})
        self.assertNotIn("import", arm)
        self.assertNotIn("summary", report)
        self.assertEqual(set(self.root.iterdir()), {self.baseline.executable, self.candidate.executable, self.output})

    async def test_bad_identity_and_collision_prevent_launch(self):
        bad = perf.Build(self.baseline.executable, "0" * 64, self.baseline.revision)
        report = await perf.compare(bad, self.candidate, self.output, blocks=2)
        self.assertEqual(report["error"], "A_unexpected_binary_sha256")
        self.assertEqual(self.checkpoint()["blocks"], [])
        original = self.output.read_bytes()
        with self.assertRaises(perf.workloads.CheckpointError):
            await self.run_comparison()
        self.assertEqual(self.output.read_bytes(), original)
        self.probe.assert_not_awaited()

    async def test_single_identity_aa_blocked_unless_requested(self):
        with self.assertRaises(ValueError):
            await perf.compare(self.baseline, self.baseline, self.output, blocks=2)
        with self.assertRaises(ValueError):
            await perf.compare(self.baseline, self.candidate, self.output, blocks=2, aa=True)
        self.probe.assert_not_awaited()
        wrong_revision = perf.Build(self.baseline.executable, self.baseline.sha256, self.candidate.revision)
        with self.assertRaises(ValueError):
            await perf.compare(self.baseline, wrong_revision, self.output, blocks=2, aa=True)

        async def sample(exe, stage, total, row):
            self.assertEqual(exe, self.baseline.executable)
            row.update(native_observations(stage, total, 100))

        self.probe.side_effect = sample
        report = await perf.compare(self.baseline, self.baseline, self.output, blocks=2, aa=True)
        self.assertEqual(report["mode"], "AA")
        self.assertEqual(report["matched_blocks"], 2)
        self.assertEqual(report["summary"]["restore"]["launch_to_exit_ns"]["median_pair_ratio"], 1)

    async def test_mid_arm_binary_change_prevents_a_match(self):
        async def mutate(exe, stage, total, row):
            await self.probe_sample(exe, stage, total, row)
            if stage == "import":
                exe.write_text("changed", encoding="ascii")

        self.probe.side_effect = mutate
        report = await self.run_comparison()
        first = report["planned_orders"][0][0]
        self.assertEqual(report["error"], f"{first}_binary_changed")
        self.assertEqual(report["matched_blocks"], 0)
        self.assertEqual(len(self.calls), len(perf.PROBES))
        self.assertNotIn("summary", report)

    async def test_unexpected_error_is_sanitized_and_not_retried(self):
        self.probe.side_effect = OSError("private-path-secret")
        report = await self.run_comparison()
        self.assertEqual(report["error"], "measurement_or_verification_failed")
        self.assertEqual(self.checkpoint()["status"], "failed")
        self.probe.assert_awaited_once()

    async def test_harness_change_leaves_completed_rows_but_rejects_pair(self):
        with patch.object(perf, "harness_hashes", side_effect=[{"workload.py": "old"}, {}]):
            report = await self.run_comparison()
        self.assertEqual(report["error"], "harness_changed")
        self.assertEqual(report["matched_blocks"], 0)
        self.assertNotIn("summary", report)
        block, = report["blocks"]
        self.assertEqual(block["status"], "failed")
        self.assertTrue(all(row["status"] == "verified" for arm in block["arms"].values() for row in arm.values()))


class Statistics(unittest.TestCase):
    def test_seeded_alternation_has_equal_arms_in_each_position(self):
        orders = perf.block_orders(30, 808)
        self.assertEqual(orders, perf.block_orders(30, 808))
        self.assertEqual(orders.count("AB"), 15)
        self.assertEqual(orders.count("BA"), 15)
        self.assertTrue(all(a != b for a, b in zip(orders, orders[1:])))
        self.assertEqual({perf.block_orders(2, seed)[0] for seed in range(10)}, {"AB", "BA"})

    def test_distribution_uses_inclusive_iqr_and_nearest_rank_p95(self):
        self.assertEqual(perf.distribution([9, 3, 7, 1]), {"median": 5, "p95": 9, "iqr": 5})

    def test_intervals_use_whole_pairs_and_exclude_partial_series(self):
        a = {"engine_check": {"observations": {"launch_to_exit_ns": 100}}}
        b = {"engine_check": {"observations": {"launch_to_exit_ns": 120}}}
        blocks = [{"order": order, "status": "matched", "arms": {"A": a, "B": b}}
                  for order in perf.block_orders(30, 808)]
        with patch.object(perf, "PROBES", (("engine_check", None),)):
            result = perf.paired_summary(blocks, 808)["engine_check"]["launch_to_exit_ns"]
            self.assertEqual(result["pair_ratio_bootstrap_95"], [1.2, 1.2])
            blocks[-1]["status"] = "interrupted"
            with self.assertRaises(ValueError):
                perf.paired_summary(blocks, 808)

    def test_invalid_cli_does_not_echo_private_inputs(self):
        with redirect_stderr(io.StringIO()) as stderr, self.assertRaises(SystemExit) as stopped:
            perf.main(["private-path-canary", "--private-input"])
        self.assertEqual(stopped.exception.code, 2)
        self.assertNotIn("private-", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
