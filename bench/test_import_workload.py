"""Exercise the import observer with real loopback sockets and synthetic children."""

import asyncio
from contextlib import nullcontext, redirect_stderr, redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import import_workload as bench


RESULT = {"folders": 3, "favorites": 4, "skipped_links": 1, "layouts": 2, "tabs": 4,
          "apply_us": 1200, "reopen_us": 400, "undo_us": 60, "active_batches": 0}
PASS = "PASS: import " + json.dumps(RESULT)
CHILD = """
import os, socket, sys, time
assert sys.argv[1] == "--check-import" and len(sys.argv) == 3
assert os.path.samefile(os.environ["HOME"], "home")
assert os.path.samefile(os.environ["TMPDIR"], "tmp")
assert "PRIVATE_CANARY" not in os.environ
address = ("127.0.0.1", int(sys.argv[2]))
print("private-canary", file=sys.stderr)
"""


class Marker(unittest.TestCase):
    def test_strict_single_line_counts_and_timers(self):
        for suffix in ("\n", "\r\n"):
            self.assertEqual(bench.metrics((PASS + suffix).encode(), 2_000_000), RESULT)
        invalid = [b"", b"\xff", (PASS + "\n" + PASS).encode(), (PASS + "\n\n").encode(),
                   (PASS + "\nprivate-canary").encode(), b"PASS: import []",
                   (PASS[:-1] + ', "tabs": 4}').encode(), b"PASS: import " + b"[" * 1500,
                   ("PASS: import " + json.dumps(RESULT, indent=2)).encode()]
        for key in RESULT:
            missing = RESULT.copy()
            missing.pop(key)
            invalid.append(("PASS: import " + json.dumps(missing)).encode())
            wrong = -1 if key.endswith("_us") else RESULT[key] + 1
            invalid.append(("PASS: import " + json.dumps({**RESULT, key: wrong})).encode())
        for extra in ({"tabs": 4.0}, {"skipped_links": True}, {"active_batches": False},
                      {"apply_us": None}, {"undo_us": 5000}, {"private-canary": 0}):
            invalid.append(("PASS: import " + json.dumps({**RESULT, **extra})).encode())
        for raw in invalid:
            with self.subTest(raw=raw[:64]), self.assertRaises(ValueError):
                bench.metrics(raw, 2_000_000)


class Trials(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        # Match the CLI event loop. Debug slow-callback logs include local paths.
        asyncio.get_running_loop().set_debug(False)

    async def synthetic(self, body="", runs=1):
        spawn = asyncio.create_subprocess_exec
        roots = []

        async def substitute(executable, flag, port, **kwargs):
            self.assertEqual(executable, sys.executable)
            self.assertEqual(flag, "--check-import")
            self.assertGreater(int(port), 0)
            self.assertNotIn(kwargs["cwd"], roots)
            roots.append(kwargs["cwd"])
            return await spawn(executable, "-I", "-B", "-S", "-c",
                               CHILD + body + f"\nprint({PASS!r})", flag, port, **kwargs)

        with (patch.dict(os.environ, PRIVATE_CANARY="private-canary"),
              patch.object(bench, "GRACE_MS", 20),
              patch.object(asyncio, "create_subprocess_exec", side_effect=substitute)):
            report = await bench.measure(Path(sys.executable), runs)
        self.assertEqual(len(roots), len(report["samples"]))
        self.assertTrue(all(not root.exists() for root in roots))
        encoded = json.dumps(report)
        for token in ("private-canary", "127.0.0.1", "rustriva-perf-", "PASS: import",
                      Path(sys.executable).name):
            self.assertNotIn(token, encoded)
        return report

    async def test_fresh_processes_controls_medians_and_cleanup(self):
        report = await self.synthetic(runs=3)
        self.assertTrue(report["complete"], report)
        self.assertEqual(report["binary_sha256"], bench.startup.digest(Path(sys.executable)))
        self.assertEqual(len(report["samples"]), 3)
        for row in report["samples"]:
            self.assertEqual(row["errors"], [])
            self.assertTrue(row["cleanup"])
            self.assertEqual(row["exit_code"], 0)
            self.assertEqual(row["control_requests"], 2)
            self.assertEqual(row["browser_connections"], 0)
            self.assertEqual(row["browser_requests"], 0)
            self.assertEqual({key: row[key] for key in RESULT}, RESULT)
        launch = sorted(row["launch_to_exit_ns"] for row in report["samples"])[1]
        self.assertEqual(report["median_ms"], {"apply": 1.2, "reopen": 0.4, "undo": 0.06,
                                              "launch_to_exit": round(launch / 1e6, 3)})

    async def test_connection_alone_and_every_request_fail_even_with_valid_marker(self):
        for data in (b"", b"GET /favicon.ico HTTP/1.1\r\n\r\n", b"GET /control HTTP/1.0\r\n\r\n",
                     b"HEAD /page HTTP/1.0\r\n\r\n", b"POST /private-canary HTTP/1.0\r\n\r\n",
                     b"partial"):
            with self.subTest(data=data):
                report = await self.synthetic(f"""
with socket.create_connection(address, timeout=2) as client:
    if {data!r}:
        client.sendall({data!r})
        assert client.recv(128).startswith(b"HTTP/1.0 204")
""", runs=2)
                self.assertFalse(report["complete"])
                self.assertNotIn("median_ms", report)
                row, = report["samples"]
                self.assertEqual(row["exit_code"], 0)
                self.assertEqual(row["control_requests"], 2)
                self.assertEqual(row["browser_connections"], 1)
                self.assertEqual(row["browser_requests"], int(bool(data)))
                self.assertIn("fixture_traffic", row["errors"])

    async def test_failed_controls_are_never_reported_as_silence(self):
        with (patch.object(bench.Fixture, "control", side_effect=OSError("private-canary")),
              patch.object(bench, "launch") as launch):
            row = await bench.replay("private-canary")
        launch.assert_not_called()
        self.assertTrue(row["cleanup"])
        self.assertIn("fixture_failed", row["errors"])
        self.assertNotIn("browser_requests", row)
        self.assertNotIn("private-canary", json.dumps(row))

    async def test_post_exit_window_catches_late_traffic(self):
        requests = []

        async def late(port):
            reader, writer = await asyncio.open_connection("127.0.0.1", port)
            try:
                writer.write(b"GET /delayed HTTP/1.0\r\n\r\n")
                await writer.drain()
                await reader.read()
            finally:
                writer.close()

        async def finish(executable, root, port, row):
            row["exit_code"] = 0
            requests.append(asyncio.create_task(late(port)))

        with patch.object(bench, "launch", side_effect=finish):
            row = await bench.replay("browser")
        await asyncio.gather(*requests)
        self.assertEqual(row["browser_requests"], 1)
        self.assertIn("fixture_traffic", row["errors"])

    async def test_failed_launch_still_checks_server_and_scratch_cleanup(self):
        with (tempfile.TemporaryDirectory() as root,
              patch.object(bench.startup, "temporary_profile", return_value=nullcontext(root)),
              patch.object(bench, "launch", side_effect=OSError("private-canary"))):
            row = await bench.replay("private-canary")
            self.assertFalse(row["cleanup"])
            self.assertEqual(row["errors"], ["process_failed", "cleanup_failed"])
            self.assertEqual(row["control_requests"], 2)
            self.assertNotIn("private-canary", json.dumps(row))

    async def test_rejects_residue_noise_and_failed_exit(self):
        for body, error in [
            ("os.mkdir('tmp/rustriva-agent-private-canary')", "profile_residue"),
            ("os.mkdir(os.path.join(os.environ['LOCALAPPDATA'], 'Rustriva'))", "profile_residue"),
            ("print('private-canary')", "invalid_result"),
            ("print('x' * 200000)", "invalid_result"),
            (f"print({PASS!r}); sys.exit(7)", "nonzero_exit"),
        ]:
            with self.subTest(body=body):
                report = await self.synthetic(body, runs=3)
                row, = report["samples"]
                self.assertEqual(row["errors"], [error])
                self.assertTrue(row["cleanup"])
                self.assertFalse(report["complete"])
                self.assertNotIn("median_ms", report)

    async def test_timeout_kills_and_reaps_launched_child(self):
        with patch.object(bench, "TIMEOUT", 0.1):
            report = await self.synthetic(f"print({PASS!r}, flush=True); time.sleep(20)")
        row, = report["samples"]
        self.assertIn("timeout", row["errors"])
        self.assertNotEqual(row["exit_code"], 0)
        self.assertTrue(row["cleanup"])
        self.assertNotIn("median_ms", report)

    async def test_changed_binary_invalidates_otherwise_complete_series(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / "browser"
            executable.write_bytes(b"first")

            async def replace(path):
                path.write_bytes(b"second")
                return {"errors": []}

            with patch.object(bench, "replay", side_effect=replace):
                report = await bench.measure(executable, 1)
        self.assertFalse(report["complete"])
        self.assertEqual(report["error"], "binary_changed")
        self.assertNotIn("median_ms", report)


class Command(unittest.TestCase):
    def test_new_reports_only_and_private_errors(self):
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
