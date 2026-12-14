"""Synthetic update controls. No installation, signing, browser or network."""

from contextlib import redirect_stderr, redirect_stdout
import importlib
from io import StringIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


update = importlib.import_module("rehearse-update")
WINDOWS = update.WINDOWS
MAC = update.MAC


class Update(unittest.TestCase):
    def test_pins_cover_each_platform_and_generation_and_are_independent(self):
        seen = set()
        for target in (WINDOWS, MAC):
            for generation in (1, 2, 3):
                data = update.package(target, generation)
                update.verify(data, target, generation)
                seen.add(update.digest(data))
                for wrong in (data + b"x", data[:-1], data[:-1] + b"x"):
                    with self.assertRaisesRegex(update.Rejected, "^checksum$"):
                        update.verify(wrong, target, generation)
        self.assertEqual(len(seen), 6)

    def test_provenance_rejects_relabelled_bytes_even_with_a_matching_hash(self):
        for changes in ({"publisher": "other"}, {"platform": MAC}, {"channel": "stable"},
                        {"engine": 1}, {"helper": 3}, {"license": None}, {"writes": 2},
                        {"reads": []}, {"extra": True}, {"floor": 0}):
            with self.subTest(changes=changes):
                wrong = update.package(WINDOWS, 2, **changes)
                with (patch.dict(update.PINS[WINDOWS], {2: update.digest(wrong)}),
                      self.assertRaisesRegex(update.Rejected, "^provenance$")):
                    update.verify(wrong, WINDOWS, 2)

    def test_staged_file_replacement_cannot_change_committed_bytes(self):
        with tempfile.TemporaryDirectory() as work:
            path, staged = Path(work) / "slots.db", Path(work) / "candidate"
            update.seed(path, WINDOWS)
            staged.write_bytes(update.package(WINDOWS, 2))

            def replace(stage):
                if stage == "before_commit":
                    staged.write_bytes(update.package(MAC, 2))

            update.activate(path, staged, WINDOWS, 2, replace)
            update.reopen(path, WINDOWS, (2, 1, 1, 2), update.SEED)
            with self.assertRaisesRegex(update.Rejected, "^sequence$"):
                update.activate(path, staged, WINDOWS, 4)

    def test_rollback_revalidates_older_artifact_and_profile(self):
        for statement, error in (
            ("UPDATE packages SET artifact=x'00' WHERE generation=1", update.Rejected),
            ("DELETE FROM profiles WHERE id=2", RuntimeError),
        ):
            with self.subTest(sql=statement), tempfile.TemporaryDirectory() as work:
                path, staged = Path(work) / "slots.db", Path(work) / "candidate"
                update.seed(path, WINDOWS)
                staged.write_bytes(update.package(WINDOWS, 2))
                update.activate(path, staged, WINDOWS, 2)
                with update.transaction(path) as db:
                    db.execute(statement)
                with self.assertRaises(error):
                    update.rollback(path, WINDOWS, 1)
                with update.transaction(path) as db:
                    self.assertEqual(db.execute("SELECT active FROM state").fetchall(), [(2,)])

    def test_both_real_process_cuts_and_continuous_chain(self):
        report = update.rehearse(WINDOWS)
        self.assertTrue(report["complete"], report)
        self.assertTrue(report["synthetic_only"])
        self.assertFalse(report["release_ready"])
        self.assertEqual(report["stage"], "verified")
        self.assertGreater(report["elapsed_ns"], 0)
        first, second = report["upgrades"]
        for current, row in enumerate((first, second), 1):
            self.assertEqual([row["from"], row["to"]], [current, current + 1])
            self.assertEqual(row["package_sha256"], update.PINS[WINDOWS][current + 1])
            self.assertGreater(row["stage_to_verified_ns"], 0)
            self.assertEqual(row["lost_acknowledgement"], {
                "recovered": current + 1, "replay_rejected": True, "graph_sha256": row["graph_sha256"]})
            self.assertEqual(row["rejected"][:7], [
                "truncated", "corrupt", "other_target", "other_publisher",
                "stale", "database_full", "activation_fault"])
            self.assertEqual([(i["cut"], i["recovered"]) for i in row["interruptions"]],
                             [("before_commit", current), ("after_commit", current + 1)])
            for cut in row["interruptions"]:
                self.assertEqual(cut["graph_sha256"], row["graph_sha256"])
                self.assertGreater(cut["kill_to_verified_ns"], 0)
        self.assertEqual(first["graph_sha256"], report["initial_graph_sha256"])
        self.assertNotEqual(first["edited_graph_sha256"], first["graph_sha256"])
        self.assertEqual(first["edited_graph_sha256"], first["rollback"]["graph_sha256"])
        self.assertEqual(first["edited_graph_sha256"], second["graph_sha256"])
        self.assertEqual(first["rollback"]["active"], 1)
        self.assertEqual(first["rejected"][7:], ["replay_after_rollback"])
        self.assertEqual(second["rejected"][7:], ["security_floor", "profile_schema"])
        self.assertEqual(second["rollback"]["action"], "hold_for_forward_fix")

    def test_failure_retains_sanitized_evidence_and_never_clobbers(self):
        with (tempfile.TemporaryDirectory() as work,
              patch.object(update, "TARGETS", {(update.sys.platform, "fixture"): WINDOWS}),
              patch.object(update.platform, "machine", return_value="fixture"),
              redirect_stdout(StringIO()) as out, redirect_stderr(StringIO()) as err):
            output = Path(work) / "private-canary"
            args = ["--output", str(output)]
            roots = []

            def fail(root, *_):
                roots.append(root)
                raise OSError("private-canary")

            with patch.object(update, "upgrades", side_effect=fail):
                self.assertEqual(update.main(args), 1)
            raw = output.read_bytes()
            report = json.loads(raw)
            self.assertFalse(report["complete"])
            self.assertFalse(report["release_ready"])
            self.assertEqual(report["error"], "storage_or_worker")
            self.assertFalse(roots[0].exists())
            self.assertEqual(update.main(args), 2)
            self.assertEqual(output.read_bytes(), raw)
            self.assertNotIn("private-canary", raw.decode() + out.getvalue() + err.getvalue())
            self.assertEqual(list(Path(work).iterdir()), [output])

    def test_missing_expected_fault_cannot_be_a_pass(self):
        with patch.object(update, "activation_fault", return_value=None):
            report = update.rehearse(MAC)
        self.assertFalse(report["complete"])
        self.assertEqual(report["stage"], "activation_fault")
        self.assertEqual(report["error"], "invalid_observation")
        self.assertFalse(report["upgrades"][0]["interruptions"])

    def test_unsupported_host_refuses_before_creating_output(self):
        with (tempfile.TemporaryDirectory() as work, patch.object(update, "TARGETS", {}),
              redirect_stderr(StringIO())):
            output = Path(work) / "unused"
            self.assertEqual(update.main(["--output", str(output)]), 2)
            self.assertFalse(output.exists())
