"""Offline shutdown tests for the disposable MCP session fixture."""

import asyncio
from contextlib import redirect_stderr
import importlib.util
from io import StringIO
from pathlib import Path
import tempfile
import unittest
from unittest.mock import AsyncMock, Mock, patch


spec = importlib.util.spec_from_file_location("isolation", Path(__file__).with_name("check-isolation.py"))
isolation = importlib.util.module_from_spec(spec)
spec.loader.exec_module(isolation)
CANARY = "private-unstructured-diagnostic"


def child(code):
    return Mock(returncode=code, stdin=Mock(wait_closed=AsyncMock()),
                stdout=Mock(at_eof=Mock(return_value=False)),
                stderr=Mock(read=AsyncMock(return_value=CANARY.encode())),
                wait=AsyncMock(return_value=code))


class ShutdownTests(unittest.IsolatedAsyncioTestCase):
    async def test_process_exit_and_transport_pending_are_distinct(self):
        process = child(0)
        process.wait.side_effect = [asyncio.TimeoutError(), 0]
        drain = asyncio.get_running_loop().create_future()
        with self.assertRaises(isolation.IsolationError) as failure:
            await isolation.close_browser(process, drain, "second")
        self.assertIn("instance=second phase=wait process=zero", str(failure.exception))
        self.assertIn("stdout_eof=0 stderr=pending cleanup=wait-completed", str(failure.exception))
        process.kill.assert_not_called()
        process.stdin.close.assert_called_once()
        self.assertTrue(drain.cancelled())

    async def test_running_child_is_killed_and_reaped_without_accepting_the_case(self):
        process = child(None)
        process.wait.side_effect = [asyncio.TimeoutError(), -9]
        process.kill.side_effect = lambda: setattr(process, "returncode", -9)
        drain = asyncio.create_task(process.stderr.read())
        with self.assertRaises(isolation.IsolationError) as failure:
            await isolation.close_browser(process, drain, "first")
        self.assertIn("instance=first phase=wait process=running", str(failure.exception))
        self.assertNotIn(CANARY, str(failure.exception))
        process.kill.assert_called_once()
        self.assertEqual(process.wait.await_count, 2)

    async def test_stderr_errors_and_nonzero_exits_are_redacted(self):
        process = child(0)
        process.stderr.read.side_effect = OSError(CANARY)
        with self.assertRaises(isolation.IsolationError) as failure:
            await isolation.close_browser(process, asyncio.create_task(process.stderr.read()), "permitted")
        self.assertIn("instance=permitted phase=stderr process=zero", str(failure.exception))
        self.assertNotIn(CANARY, str(failure.exception))
        process.kill.assert_not_called()

        process = child(87)
        with self.assertRaises(isolation.IsolationError) as failure:
            await isolation.close_browser(process, asyncio.create_task(process.stderr.read()), "fresh")
        self.assertIn("instance=fresh phase=exit process=nonzero", str(failure.exception))
        self.assertNotIn(CANARY, str(failure.exception))

    async def test_session_timeout_during_shutdown_reaps_the_owned_child(self):
        process = child(None)
        waiting, killed, input_drained, stderr_drained = (asyncio.Event() for _ in range(4))

        async def wait():
            waiting.set()
            await killed.wait()
            process.returncode = -9
            return -9

        async def wait_closed():
            await killed.wait()
            input_drained.set()

        async def read():
            await killed.wait()
            stderr_drained.set()
            return CANARY.encode()

        process.wait.side_effect = wait
        process.stdin.wait_closed.side_effect = wait_closed
        process.stderr.read.side_effect = read
        process.kill.side_effect = killed.set
        with tempfile.TemporaryDirectory() as root:
            sandbox = isolation.Sandbox(Path(root))

            async def visit():
                async with sandbox.browser("browser", "http://127.0.0.1:8123", instance="second"):
                    pass

            with (patch.object(asyncio, "create_subprocess_exec", return_value=process),
                  patch.object(isolation.Client, "initialize", new_callable=AsyncMock),
                  patch.object(sandbox, "check", side_effect=[set(), {"owned"}, {"owned"}]),
                  redirect_stderr(StringIO()) as output):
                task = asyncio.create_task(visit())
                await asyncio.wait_for(waiting.wait(), 2)
                task.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await asyncio.wait_for(task, 2)
        process.kill.assert_called_once()
        self.assertEqual(process.returncode, -9)
        self.assertTrue(input_drained.is_set() and stderr_drained.is_set())
        self.assertNotIn(CANARY, output.getvalue())


if __name__ == "__main__":
    unittest.main()
