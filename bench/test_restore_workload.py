"""Verify the recovery observer using only synthetic children and loopback sockets."""

import asyncio
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import restore_workload as bench


RESULT = {"windows": 2, "tabs": 5, "loaded": 0, "restore_us": 1250, "project_us": 420,
          "cleanup": True, "late_rejected": True}
PASS = "PASS: recovery " + json.dumps(RESULT)
CHILD = """
import os, socket, subprocess, sys, time
assert len(sys.argv) == 3 and sys.argv[1] == "--check-recovery"
assert os.path.samefile(os.environ["HOME"], "home")
assert os.path.samefile(os.environ["TMPDIR"], "tmp")
assert "PRIVATE_CANARY" not in os.environ
address = ("127.0.0.1", int(sys.argv[2]))
print("private-canary", file=sys.stderr)
subprocess.run([sys.executable, "-I", "-B", "-S", "-c", "import time; time.sleep(.12)"], check=True)
"""


class Marker(unittest.TestCase):
    def test_exact_counts_flags_and_positive_timers(self):
        for suffix in ("\n", "\r\n"):
            self.assertEqual(bench.metrics((PASS + suffix).encode(), 1_670_000), RESULT)
        invalid = [b"", b"PASS: recovery []", b"PASS: recovery \xff", (PASS + "\n\n").encode(),
                   (PASS + "\n" + PASS).encode(), (PASS[:-1] + ', "tabs": 5}').encode(),
                   (PASS + " " * 1024).encode(), ("private-canary" + PASS).encode()]
        for key in RESULT:
            missing = RESULT.copy()
            missing.pop(key)
            invalid.append(bench.PREFIX + json.dumps(missing).encode())
            for value in (0, -1, 1, None, False, float(RESULT[key])):
                if type(value) is type(RESULT[key]) and value == RESULT[key]:
                    continue
                if key in bench.TIMERS and type(value) is int and value > 0:
                    continue
                invalid.append(bench.PREFIX + json.dumps({**RESULT, key: value}).encode())
        for extra in ({"private-canary": 0}, {"project_us": 751}, {"restore_us": True}):
            invalid.append(bench.PREFIX + json.dumps({**RESULT, **extra}).encode())
        for raw in invalid:
            with self.subTest(raw=raw[:80]), self.assertRaises(ValueError):
                bench.metrics(raw, 2_000_000)


class Helpers(unittest.TestCase):
    def test_mac_follows_only_verified_children_in_the_test_group(self):
        visited = []

        class Proc:
            def proc_listchildpids(self, parent, ids, size):
                visited.append(parent)
                children = {10: [11, 12, 13], 11: [14], 14: []}[parent]
                ids[:len(children)] = children
                return len(children)

            def proc_pidinfo(self, pid, flavor, arg, pointer, size):
                info = pointer._obj
                info.pid, info.sec, info.usec = pid, 33, 99
                info.parent = {11: 10, 12: 77, 13: 10, 14: 11}[pid]
                info.group = 70 if pid == 13 else 10
                info.name = b"com.apple.WebKit.WebContent" if pid == 14 else b"private-canary"
                return size

        helpers = bench.Helpers()
        with patch.object(bench.c, "CDLL"):
            tracker = bench.MacChildren(10, helpers)
        tracker.proc = Proc()
        self.assertEqual(tracker.snapshot(), {(11, 33, 99): False, (14, 33, 99): True})
        self.assertEqual(visited, [10, 11, 14])
        self.assertEqual(helpers.failures, 2)

    def test_unobserved_webkit_is_explicit_and_unobserved_webview2_fails(self):
        for platform in ("win32", "darwin"):
            row = {"errors": []}
            with patch.object(sys, "platform", platform):
                bench.Helpers().record(row)
            self.assertEqual(row["helpers"]["engine_coverage"], "unobserved")
            self.assertEqual(bool(row["errors"]), platform == "win32")

    def test_helper_counts_use_creation_time_and_record_read_failures(self):
        helpers = bench.Helpers()
        helpers.sample(lambda: {(22, 111): False})
        helpers.sample(lambda: {(22, 111): False, (33, 222): True})
        helpers.sample(lambda: {(22, 333): True})
        helpers.sample(Mock(side_effect=OSError("private-canary")))
        row = {"errors": []}
        helpers.record(row)
        self.assertEqual(row["helpers"], {
            "samples": 3, "read_failures": 1, "distinct_descendants": 3,
            "peak_sampled_descendants": 2, "engine_descendants": 2, "engine_coverage": "partial",
        })


class Trials(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        asyncio.get_running_loop().set_debug(False)

    async def synthetic(self, body="", runs=1):
        command = bench.command
        launches = []

        def substitute(executable, port):
            args = command(executable, port)
            self.assertEqual(args, [sys.executable, "--check-recovery", str(port)])
            self.assertGreater(port, 0)
            launches.append(port)
            code = CHILD + body + f"\nprint({PASS!r})"
            return [args[0], "-I", "-B", "-S", "-c", code, *args[1:]]

        with (patch.dict(os.environ, PRIVATE_CANARY="private-canary"),
              patch.object(bench, "GRACE_MS", 15),
              patch.object(bench, "WEBVIEW2", Path(sys.executable).name.casefold()),
              patch.object(bench, "command", side_effect=substitute)):
            report = await bench.measure(Path(sys.executable), runs)
        self.assertEqual(len(launches), len(report["samples"]))
        for row in report["samples"]:
            self.assertTrue(row["scratch_cleanup"])
        encoded = json.dumps(report)
        for token in ("private-canary", "127.0.0.1", "rustriva-perf-", "PASS: recovery",
                      Path(sys.executable).name, '"pid"', '"port"'):
            self.assertNotIn(token, encoded)
        return report

    async def test_controls_fresh_launches_helpers_and_medians(self):
        report = await self.synthetic(runs=3)
        self.assertTrue(report["complete"], report)
        self.assertEqual(report["binary_sha256"], bench.startup.digest(Path(sys.executable)))
        self.assertEqual(len(report["samples"]), 3)
        for row in report["samples"]:
            self.assertEqual(row["errors"], [])
            self.assertEqual(row["exit_code"], 0)
            self.assertEqual(row["control_requests"], 2)
            self.assertEqual((row["browser_connections"], row["browser_requests"]), (0, 0))
            self.assertEqual({key: row[key] for key in RESULT}, RESULT)
            helpers = row["helpers"]
            if sys.platform in ("win32", "darwin"):
                self.assertGreaterEqual(helpers["distinct_descendants"], 1)
            if sys.platform == "win32":
                self.assertGreaterEqual(helpers["engine_descendants"], 1)
                self.assertGreaterEqual(helpers["job_descendants"], helpers["distinct_descendants"])
                self.assertEqual(helpers["engine_coverage"], "partial")
                self.assertGreaterEqual(helpers["job_cpu_ns"], 0)
                self.assertGreater(helpers["job_peak_commit_bytes"], 0)
                self.assertEqual(helpers["active_after_grace"], 0)
        wall = sorted(row["launch_to_exit_ns"] for row in report["samples"])[1]
        self.assertEqual(report["median_ms"], {"restore": 1.25, "project": 0.42,
                                              "launch_to_exit": round(wall / 1e6, 3)})

    async def test_every_extra_connection_fails_even_with_a_passing_marker(self):
        for request in (b"", b"GET /control HTTP/1.0\r\n\r\n", b"POST /private-canary HTTP/1.0\r\n\r\n",
                        b"GET /favicon.ico HTTP/1.0\r\n\r\n", b"partial"):
            with self.subTest(request=request):
                report = await self.synthetic(f"""
with socket.create_connection(address, timeout=2) as client:
    if {request!r}:
        client.sendall({request!r})
        assert client.recv(128).startswith(b"HTTP/1.0 204")
""", runs=2)
                row, = report["samples"]
                self.assertFalse(report["complete"])
                self.assertNotIn("median_ms", report)
                self.assertEqual(row["exit_code"], 0)
                self.assertEqual(row["control_requests"], 2)
                self.assertEqual(row["browser_connections"], 1)
                self.assertEqual(row["browser_requests"], int(bool(request)))
                self.assertIn("fixture_traffic", row["errors"])

    async def test_failed_controls_are_never_reported_as_silence(self):
        with (patch.object(bench.shared.Fixture, "control", side_effect=OSError("private-canary")),
              patch.object(bench, "launch") as launch):
            row = await bench.replay("private-canary")
        launch.assert_not_called()
        self.assertTrue(row["scratch_cleanup"])
        self.assertIn("fixture_failed", row["errors"])
        self.assertNotIn("browser_requests", row)
        self.assertNotIn("private-canary", json.dumps(row))

    async def test_failed_post_control_and_launch_leave_no_success_counts(self):
        control = bench.shared.Fixture.control

        async def fail_second(fixture, port):
            if fixture.controls:
                raise OSError("private-canary")
            await control(fixture, port)

        with (patch.object(bench.shared.Fixture, "control", fail_second),
              patch.object(bench, "GRACE_MS", 1),
              patch.object(bench, "launch", side_effect=OSError("private-canary"))):
            row = await bench.replay("private-canary")
        self.assertTrue(row["scratch_cleanup"])
        self.assertEqual(row["control_requests"], 1)
        self.assertIn("fixture_failed", row["errors"])
        self.assertIn("process_failed", row["errors"])
        self.assertNotIn("browser_requests", row)
        self.assertNotIn("private-canary", json.dumps(row))

    async def test_delayed_request_after_exit(self):
        tasks = []

        async def late(port):
            await asyncio.sleep(.01)
            reader, writer = await asyncio.open_connection(bench.shared.LOOPBACK, port)
            try:
                writer.write(b"GET /late HTTP/1.0\r\n\r\n")
                await writer.drain()
                await reader.read()
            finally:
                writer.close()

        async def launch(executable, root, port, row, job):
            tasks.append(asyncio.create_task(late(port)))

        with patch.object(bench, "launch", side_effect=launch):
            row = await bench.replay("browser")
        await asyncio.gather(*tasks)
        self.assertEqual(row["browser_requests"], 1)
        self.assertIn("fixture_traffic", row["errors"])

    async def test_residue_noise_and_nonzero_exit(self):
        for body, error in [
                ("os.mkdir('tmp/rustriva-recovery-private-canary')", "profile_residue"),
                ("os.mkdir(os.path.join(os.environ['LOCALAPPDATA'], 'Rustriva'))", "profile_residue"),
                ("print('private-canary')", "invalid_result"),
                ("print('x' * 200000)", "invalid_result"),
                (f"print({PASS!r}); sys.exit(7)", "nonzero_exit")]:
            with self.subTest(body=body):
                report = await self.synthetic(body, runs=3)
                row, = report["samples"]
                self.assertEqual(row["errors"], [error])
                self.assertFalse(report["complete"])
                self.assertNotIn("median_ms", report)

    async def test_timeout_stops_parent_and_pipe_holding_helper(self):
        with patch.object(bench, "TIMEOUT", .6):
            report = await self.synthetic("""
subprocess.run([sys.executable, "-I", "-B", "-S", "-c", "import time; time.sleep(20)"])
""")
        row, = report["samples"]
        self.assertIn("timeout", row["errors"])
        self.assertNotEqual(row["exit_code"], 0)
        self.assertLess(row["launch_to_exit_ns"], 6_000_000_000)
        self.assertNotIn("median_ms", report)

    async def test_binary_change_invalidates_a_successful_series(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "browser"
            binary.write_bytes(b"first")

            async def replace(path):
                path.write_bytes(b"second")
                return {"errors": []}

            with patch.object(bench, "replay", side_effect=replace):
                report = await bench.measure(binary, 1)
        self.assertFalse(report["complete"])
        self.assertEqual(report["error"], "binary_changed")
        self.assertNotIn("median_ms", report)


class Command(unittest.TestCase):
    def test_output_is_new_and_private(self):
        out, err = StringIO(), StringIO()
        with (tempfile.TemporaryDirectory() as directory, redirect_stdout(out), redirect_stderr(err),
              patch.object(sys, "platform", "darwin"),
              patch.object(bench, "measure", return_value={"complete": False}) as measure):
            target = Path(directory) / "private-canary.json"
            args = [sys.executable, "--output", str(target)]
            self.assertEqual(bench.main(args), 1)
            self.assertEqual(json.loads(target.read_text()), {"complete": False})
            measure.return_value = {"complete": True}
            self.assertEqual(bench.main(args), 2)
            self.assertEqual(json.loads(target.read_text()), {"complete": False})
            for count in ("0", "31"):
                self.assertEqual(bench.main([sys.executable, "--runs", count]), 2)
            with self.assertRaises(SystemExit):
                bench.main(["--private-canary"])
            measure.assert_awaited_once_with(Path(sys.executable).resolve(), 3)
            self.assertEqual(bench.main([sys.executable, "--runs", "1"]), 0)
        self.assertEqual(json.loads(out.getvalue()), {"complete": True})
        self.assertNotIn("private-canary", err.getvalue())
        self.assertNotIn(directory, err.getvalue())
