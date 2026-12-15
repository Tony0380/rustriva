"""Test the browser comparison harness offline."""

import asyncio
import copy
from contextlib import ExitStack, closing
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, patch
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import phase10_compare as compare
import phase10_fixture as fixture
import phase10_native as native


def memory_row(tabs=1, scope="windows_job"):
    return {"projection": {"observed_loaded_tabs": tabs},
            "viewport": {"width": 1000, "height": 700, "scale": 1},
            "memory": {"scope": scope, "read_errors": [], "points": [
                {"working_set_bytes": 100 + point, "private_commit_bytes": 50 + point,
                 "engine_processes": 1, "engine_versions": ["159.0.4402.55"]}
                for point in range(compare.RAM_POINTS)]}}


def arm_row():
    return {"status": "verified", "startup": memory_row(), "reopens": [memory_row()]}


def pe_image(dll=False):
    header = bytearray(128)
    header[:2] = b"MZ"
    header[60:64] = (64).to_bytes(4, "little")
    header[64:70] = b"PE\0\0\x64\x86"
    header[87] = 0x20 if dll else 0
    header[88:90] = b"\x0b\x02"
    return header


class CompareTests(unittest.TestCase):
    def test_ten_initial_pairs_alternate(self):
        for seed in range(10):
            starts = compare.orders(seed)
            self.assertEqual(len(starts), 10)
            self.assertEqual(starts.count("AB"), 5)
            self.assertTrue(all(left[::-1] == right for left, right in zip(starts, starts[1:])))

    def test_candidate_launch_does_not_inherit_extra_flags(self):
        binary, root = Path("rustriva.exe"), Path("owned-root")
        self.assertEqual(compare.command(binary, "B", root, False),
                         compare.command(binary, "B", root, True))
        edge = compare.command(Path("msedge.exe"), "A", root, True)
        self.assertIn(f"--user-data-dir={root / 'edge-data'}", edge)
        self.assertIn("--restore-last-session", edge)
        self.assertFalse(any("sandbox" in arg or "security" in arg for arg in edge[1:]))

    def test_validate_selected_blank_and_loaded_states(self):
        result, matches = compare.operator_shape("1 50 50 49 ?", 50)
        self.assertTrue(matches)
        self.assertIsNone(result["observed_loaded_tabs"])
        self.assertFalse(compare.operator_shape("1 50 1 49 1", 50)[1])
        self.assertFalse(compare.operator_shape("1 50 50 48 1", 50)[1])
        for invalid in ("1 50 50 49 51", "1 50 50 49 -1", "1 50 50 49 false", "1 50 50 49"):
            with self.subTest(invalid=invalid), self.assertRaises(native.ObservationError):
                compare.operator_shape(invalid, 50)

    def test_noncomparable_partial_memory_or_loaded_mismatch(self):
        arms = {"A": arm_row(), "B": arm_row()}
        self.assertEqual(compare.pair_status(arms), ("matched", []))
        arms["B"]["reopens"][0] = memory_row(tabs=2, scope="macos_same_group_descendants_partial")
        status, reasons = compare.pair_status(arms)
        self.assertEqual(status, "noncomparable")
        self.assertEqual(reasons, ["reopen_loaded_tabs_unmatched", "reopen_process_attribution_partial"])
        arms["B"]["status"] = "incomplete"
        self.assertEqual(compare.pair_status(arms), ("incomplete", ["arm_not_verified"]))

    def test_summary_requires_all_original_matched_pairs(self):
        blocks = [{"order": order, "status": "matched", "arms": {"A": arm_row(), "B": arm_row()}}
                  for order in compare.orders(11)]
        self.assertIsNone(compare.paired_memory(blocks[:9]))
        value = compare.paired_memory(blocks)["reopen"]["working_set_bytes"]["B_minus_A"]
        self.assertEqual(value, {"median": 0.0, "p95": 0, "iqr": 0.0})
        blocks[3]["status"] = "noncomparable"
        self.assertIsNone(compare.paired_memory(blocks))
        blocks[3]["status"] = "matched"
        blocks[3]["order"] = blocks[2]["order"]
        self.assertIsNone(compare.paired_memory(blocks))

    def test_candidate_graph_exact_and_read_only(self):
        schema = (native.ROOT / "crates/store/src/desktop/schema.sql").read_text(encoding="utf-8")
        identity = b"\x12" * 16
        owner = (1).to_bytes(16, "big")
        url = "http://127.0.0.1:1234/restore"
        with tempfile.TemporaryDirectory() as work:
            path = Path(work).resolve() / "profile.sqlite"
            with closing(sqlite3.connect(path)) as db, db:
                db.executescript(schema)
                db.execute("INSERT INTO profile VALUES(1,?,?,1,1,1,zeroblob(32))", (owner, identity))
                db.execute("INSERT INTO windows VALUES(?,1,0,51,'en',0,1)", (owner,))
                db.execute("INSERT INTO workspaces VALUES(?,1,1,0,'Personal',51)", (owner,))
                db.executemany("INSERT INTO tabs VALUES(?,1,1,?,?,?,0,NULL)",
                               [(owner, position + 2, position, url if position == 49 else None)
                                for position in range(50)])
            original = path.read_bytes()
            self.assertEqual(compare.graph_snapshot(path, url)[0], identity)
            self.assertEqual(path.read_bytes(), original)
            with self.assertRaisesRegex(native.ObservationError, "selection_or_order"):
                compare.graph_snapshot(path, url + "-incorrect")
            with closing(sqlite3.connect(path)) as db, db:
                db.execute("UPDATE workspaces SET selected=2")
            with self.assertRaisesRegex(native.ObservationError, "selection_or_order"):
                compare.graph_snapshot(path, url)

    def test_series_preserves_incomplete_pair_and_does_not_replace_it(self):
        async def mock_arm(_exe, _files, arm, _server, _target, row, checkpoint, _ask, reopens):
            self.assertEqual(reopens, 1)
            row.update(arm_row(), scratch_cleanup=True)
            if arm == "B" and mock_runner.await_count == 2:
                row["status"] = "incomplete"
            checkpoint()

        updates = []
        dest = {"planned_orders": ["AB", "BA"] * 5, "pairs": []}
        options = SimpleNamespace(mode="paired", port=0, edge=Path("unused"), candidate=Path("unused"))
        with patch.object(compare, "run_arm", new_callable=AsyncMock) as mock_runner, patch("builtins.print"):
            mock_runner.side_effect = mock_arm
            asyncio.run(compare.series(options, native.WINDOWS, {"A": {}, "B": {}}, dest,
                                       lambda: updates.append(copy.deepcopy(dest))))
        self.assertEqual(mock_runner.await_count, 20)
        self.assertEqual(dest["pairs"][0]["status"], "incomplete")
        self.assertEqual(dest["pairs"][-1]["status"], "matched")
        self.assertEqual(dest["candidate_verified_reopens"], 9)
        self.assertNotIn("paired_memory_descriptive", dest)
        self.assertEqual(updates[-1]["pairs"][0]["arms"]["B"]["status"], "incomplete")

    def test_candidate_only_reuses_one_owned_home_for_three_reopens(self):
        steps = []
        seen_graphs = []

        async def mock_visible(_exe, arm, root, env, server, _target, row, checkpoint, _ask, *, reopen=False):
            self.assertEqual(arm, "B")
            self.assertTrue(root.exists())
            steps.append((root, env["HOME"], server.origin, reopen))
            row["status"] = "verified"
            checkpoint()

        def mock_graph(path, address):
            seen_graphs.append((path, address))
            return ("same_synthetic_graph",)

        report = {}
        options = SimpleNamespace(mode="recovery", port=0, candidate=Path("unused"))
        with (
            patch.object(compare, "visible", side_effect=mock_visible),
            patch.object(compare, "graph_snapshot", side_effect=mock_graph),
        ):
            asyncio.run(compare.series(options, native.WINDOWS, {"B": {}}, report, lambda: None))
        self.assertEqual([step[3] for step in steps], [False, True, True, True])
        self.assertEqual(len(set(step[:3] for step in steps)), 1)
        self.assertEqual(len(seen_graphs), 4)
        self.assertEqual(len(set(seen_graphs)), 1)
        self.assertEqual(report["candidate_verified_reopens"], 3)
        self.assertEqual(report["status"], "verified")
        self.assertTrue(report["candidate"]["scratch_cleanup"])
        self.assertFalse(steps[0][0].exists())


class FixtureTests(unittest.TestCase):
    def test_loopback_ready_click_generation_and_cookie_failure(self):
        opener = build_opener(ProxyHandler({}))
        with fixture.listen() as server:
            with opener.open(server.origin + "/launch", timeout=2) as reply:
                self.assertEqual(reply.headers["Cache-Control"], "no-store")
                self.assertIn(b"Verified launch", reply.read())
            identity = server.record()["events"][0]["id"]

            def post(kind, token, visible=True):
                event = dict(kind=kind, id=token, visible=visible, width=900, height=800, scale=1)
                request = Request(server.origin + "/event", json.dumps(event).encode(),
                                  headers={"Origin": server.origin})
                return opener.open(request, timeout=2)

            for kind in ("ready", "click"):
                with post(kind, identity) as reply:
                    self.assertEqual(reply.status, 204)
            self.assertTrue(compare.fixture_verified(server.record(), ("launch",)))
            server.begin()
            with self.assertRaises(HTTPError) as rejected:
                post("click", identity).close()
            rejected.exception.close()
            bad = Request(server.origin + "/launch", headers={"Cookie": "owned=fixture"})
            with self.assertRaises(HTTPError) as rejected:
                opener.open(bad, timeout=2).close()
            rejected.exception.close()
            self.assertEqual(server.record(), {"events": [], "rejected": 2})

    def test_empty_or_wrong_order_cannot_verify(self):
        self.assertFalse(compare.fixture_verified({"events": [], "rejected": 0}, ("restore",)))
        events = [{"page": "restore", "kind": kind, "id": identity}
                  for kind, identity in (("ready", 1), ("get", 1), ("click", 1))]
        self.assertFalse(compare.fixture_verified({"events": events, "rejected": 0}, ("restore",)))
        events[0], events[1] = events[1], events[0]
        events[2]["id"] = 2
        self.assertFalse(compare.fixture_verified({"events": events, "rejected": 0}, ("restore",)))


class NativeTests(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "win32", "Windows job smoke")
    def test_owned_windows_job_includes_child_and_drains(self):
        import _winapi

        async def smoke(root):
            env = compare.import_workload.environment(root)
            program = ("import subprocess, sys, time; "
                       "subprocess.Popen([sys.executable, '-I', '-B', '-S', '-c', sys.argv[1]]); "
                       "time.sleep(20)")
            command = [sys.executable, "-I", "-B", "-S", "-c", program, "import time; time.sleep(20)"]
            with ExitStack() as stack:
                async with native.launch(command, root, env, native.WINDOWS) as (owned, _):
                    async with asyncio.timeout(4):
                        while len(owned.pids()) != 2:
                            await asyncio.sleep(0.05)
                    handles = []
                    for pid in owned.pids():
                        handle = _winapi.OpenProcess(0x00100000, False, pid)  # SYNCHRONIZE
                        handles.append(handle)
                        stack.callback(_winapi.CloseHandle, handle)
                    measurement = owned.memory()
                    self.assertEqual(measurement["processes"], 2)
                    self.assertGreater(measurement["private_commit_bytes"], 0)
                    self.assertFalse(owned.window_ready())
                for handle in handles:
                    self.assertEqual(_winapi.WaitForSingleObject(handle, 2000), _winapi.WAIT_OBJECT_0)

        with compare.startup.temporary_profile() as directory:
            root = Path(directory).resolve()
            asyncio.run(smoke(root))
        self.assertFalse(root.exists())

    def test_tree_sum_rejects_missing_process_or_counter(self):
        keys = ("working_set_bytes",)
        observed = {12: {"working_set_bytes": 20}, 13: {"working_set_bytes": 30}}
        self.assertEqual(native.memory_totals({12, 13}, observed, {12, 13}, keys, 12),
                         {"working_set_bytes": 50, "processes": 2})
        for before, after in (({12}, {12, 13}), ({12, 13}, {12}), ({13}, {13})):
            with self.subTest(before=before, after=after), self.assertRaises(native.ObservationError):
                native.memory_totals(before, observed, after, keys, 12)
        observed[12]["working_set_bytes"] = True
        with self.assertRaisesRegex(native.ObservationError, "counters_invalid"):
            native.memory_totals({12, 13}, observed, {12, 13}, keys, 12)

    def test_preflight_validates_archive_member_and_manifest_pins(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            binary, archive, manifest = (root / name for name in ("rustriva.exe", "build.zip", "build.json"))
            binary.write_bytes(pe_image())
            revision = "f" * 40
            build = {"format": "rustriva-preview-v1", "role": "release", "platform": native.WINDOWS,
                     "version": "0.8.1", "revision": revision, "binaries": {binary.name: native.digest(binary)}}
            with zipfile.ZipFile(archive, "w") as package:
                package.write(binary, binary.name)
                package.writestr("BUILD.json", json.dumps(build))
            sha = native.digest(binary)
            data = {**build, "archive_sha256": native.digest(archive), "binary_sha256": sha}
            manifest.write_text(json.dumps(data), encoding="utf-8")
            files, pins = native.verify_candidate(binary, archive, manifest, revision, native.WINDOWS)
            self.assertEqual(files, {binary: sha})
            self.assertEqual(pins["architecture"], "x64")
            self.assertEqual(pins["binary_sha256"], sha)
            binary.write_bytes(pe_image(dll=True))
            with self.assertRaisesRegex(native.ObservationError, "binary_hash_mismatch"):
                native.verify_candidate(binary, archive, manifest, revision, native.WINDOWS)

    def test_microsoft_signature_required_for_each_pe(self):
        with tempfile.TemporaryDirectory() as work:
            version = "159.0.4402.55"
            root = Path(work) / version
            root.mkdir()
            pins = {}
            for index, name in enumerate(native.WINDOWS_EDGE):
                path = root / name
                path.write_bytes(pe_image(dll=index != 0))
                pins[name] = native.digest(path)
            binary = root / native.WINDOWS_EDGE[0]
            trusted = json.dumps({"Version": version, "Status": "Valid", "Publisher": "Microsoft Corporation"})
            with patch.object(native, "native_tool", return_value=trusted) as check:
                _, receipt = native.verify_edge(binary, version, pins, native.WINDOWS)
                self.assertEqual(check.call_count, 3)
                self.assertEqual(receipt["signature"], "microsoft_authenticode")
            with patch.object(native, "native_tool", return_value=trusted.replace("Valid", "UnknownError")):
                with self.assertRaisesRegex(native.ObservationError, "signature_or_version_mismatch"):
                    native.verify_edge(binary, version, pins, native.WINDOWS)
            with self.assertRaisesRegex(native.ObservationError, "edge_hash_mismatch"):
                native.verify_edge(binary, version, {**pins, binary.name: "a" * 64}, native.WINDOWS)


if __name__ == "__main__":
    unittest.main()
