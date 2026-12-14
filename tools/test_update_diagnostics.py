"""Offline checks for bounded, non-sensitive legacy and current MCP diagnostics."""

import asyncio
from contextlib import redirect_stderr, redirect_stdout
import importlib
from io import StringIO
import os
import unittest
from unittest.mock import AsyncMock, Mock, patch


smoke = importlib.import_module("smoke-browser")
BUSY = b"Rustriva: The agent data directory is still in use."
CANARY = "private-canary"


def child(code, *chunks):
    return Mock(stdin=Mock(), stderr=Mock(read=AsyncMock(side_effect=[*chunks, b""])),
                returncode=code, wait=AsyncMock(return_value=code))


class Diagnostics(unittest.IsolatedAsyncioTestCase):
    def test_only_empty_speculative_connections_ignore_resets(self):
        handler = object.__new__(smoke.Fixture)
        handler.rfile = Mock()
        handler.rfile.peek.side_effect = [ConnectionResetError(), b"", b"G"]
        with patch.object(smoke.BaseHTTPRequestHandler, "handle", side_effect=ConnectionResetError):
            handler.handle()
            handler.handle()
            with self.assertRaises(ConnectionResetError):
                handler.handle()

    async def test_complete_match_only_even_across_chunks(self):
        for suffix in (b"", b"\n", b"\r\n"):
            self.assertEqual(smoke.stderr_kind(BUSY + suffix), "agent_directory_busy")
        self.assertEqual(smoke.stderr_kind(b""), "empty")
        for raw in (b"\n", BUSY + b"\n\n", BUSY + b"!", BUSY + b"\nprivate-canary",
                    b"\xff" + BUSY, b"error: " + BUSY, BUSY + b"\0"):
            self.assertEqual(smoke.stderr_kind(raw), "unrecognized")
        reader = child(1, BUSY[:12], BUSY[12:], b"\r", b"\n").stderr
        self.assertEqual(await smoke.drain_stderr(reader), "agent_directory_busy")
        reader = child(1, BUSY, *([b"x" * 8192] * 200)).stderr
        self.assertEqual(await smoke.drain_stderr(reader), "unrecognized")
        self.assertEqual(reader.read.await_count, 202)

    async def test_nonzero_exit_is_fatal_on_both_transports_with_no_retry(self):
        for http, transport in ((False, "stdio"), (True, "http")):
            process = child(1, BUSY)
            cls = smoke.HttpClient if http else smoke.Client
            with (patch.object(asyncio, "create_subprocess_exec", return_value=process) as launch,
                  patch.object(cls, "initialize", new_callable=AsyncMock),
                  patch.object(smoke.secrets, "token_urlsafe", return_value=CANARY),
                  patch.dict(os.environ, {"RUSTRIVA_MCP_TOKEN": "unused", "OTHER": "private"}),
                  self.assertRaises(smoke.BrowserFailure) as error):
                async with smoke.browser(CANARY, CANARY, scratch="fixture", http=http, fresh=True):
                    pass
            self.assertIn(f"transport={transport} session=fresh stage=shutdown exit_code=1 "
                          "stderr=agent_directory_busy", str(error.exception))
            self.assertNotIn(CANARY, str(error.exception))
            launch.assert_awaited_once()
            env = launch.call_args.kwargs["env"]
            self.assertNotIn("OTHER", env)
            self.assertEqual(env.get("RUSTRIVA_MCP_TOKEN"), CANARY if http else None)
            self.assertEqual(launch.call_args.kwargs["stderr"], asyncio.subprocess.PIPE)
            process.stdin.close.assert_called_once()
            process.wait.assert_awaited_once()

    async def test_early_failure_keeps_stage_and_exit_without_arbitrary_output(self):
        process = child(-9, BUSY, CANARY.encode())
        with (patch.object(asyncio, "create_subprocess_exec", return_value=process),
              patch.object(smoke.Client, "request", side_effect=ValueError(CANARY)),
              redirect_stdout(StringIO()) as out, redirect_stderr(StringIO()) as err,
              self.assertRaises(smoke.BrowserFailure) as failure):
            async with smoke.browser(CANARY, CANARY, scratch="fixture"):
                self.fail()
        detail = str(failure.exception)
        self.assertIn("session=main stage=initialize exit_code=-9 stderr=unrecognized", detail)
        self.assertNotIn(CANARY, detail + out.getvalue() + err.getvalue())
        process.wait.assert_awaited_once()

    async def test_http_origin_denial_failure_identifies_the_exact_control(self):
        process = child(0)
        process.returncode = None
        with (patch.object(asyncio, "create_subprocess_exec", return_value=process),
              patch.object(smoke.HttpClient, "post",
                           side_effect=[(401, b""), smoke.HTTPException(CANARY)]) as post,
              self.assertRaises(smoke.BrowserFailure) as failure):
            async with smoke.browser(CANARY, CANARY, scratch="fixture", http=True):
                self.fail()
        self.assertIn("transport=http session=main stage=origin_denial", str(failure.exception))
        self.assertIn("reason=transport", str(failure.exception))
        self.assertNotIn(CANARY, str(failure.exception))
        self.assertEqual(post.call_count, 2)

    async def test_invalid_reply_does_not_pass_when_shutdown_succeeds(self):
        process = child(0)
        with (patch.object(asyncio, "create_subprocess_exec", return_value=process),
              patch.object(smoke.Client, "initialize", new_callable=AsyncMock),
              self.assertRaises(smoke.BrowserFailure) as failure):
            async with smoke.browser(CANARY, CANARY, scratch="fixture"):
                raise RuntimeError(CANARY)
        self.assertIn("stage=exercise exit_code=0 stderr=empty", str(failure.exception))
        self.assertNotIn(CANARY, str(failure.exception))

    async def test_deadline_kills_and_reaps_even_without_a_diagnostic(self):
        process = child(None)
        process.wait.side_effect = [asyncio.TimeoutError(), -9]
        process.kill.side_effect = lambda: setattr(process, "returncode", -9)
        process.stderr.read.side_effect = OSError(CANARY)
        with (patch.object(asyncio, "create_subprocess_exec", return_value=process),
              patch.object(smoke.Client, "initialize", new_callable=AsyncMock),
              self.assertRaises(smoke.BrowserFailure) as failure):
            async with smoke.browser(CANARY, CANARY, scratch="fixture"):
                pass
        self.assertIn("stage=shutdown exit_code=-9 stderr=unavailable", str(failure.exception))
        self.assertNotIn(CANARY, str(failure.exception))
        process.kill.assert_called_once()
        self.assertEqual(process.wait.await_count, 2)

    async def test_cancellation_during_shutdown_preserves_reaping_and_redaction(self):
        process = child(None, CANARY.encode())
        entered = asyncio.Event()
        killed = asyncio.Event()

        async def wait():
            entered.set()
            await killed.wait()
            process.returncode = -9
            return -9

        async def session():
            async with smoke.browser(CANARY, CANARY, scratch="fixture"):
                pass

        process.wait.side_effect = wait
        process.kill.side_effect = killed.set
        with (patch.object(asyncio, "create_subprocess_exec", return_value=process),
              patch.object(smoke.Client, "initialize", new_callable=AsyncMock),
              redirect_stderr(StringIO()) as err):
            task = asyncio.create_task(session())
            await asyncio.wait_for(entered.wait(), 2)
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await asyncio.wait_for(task, 2)
        process.kill.assert_called_once()
        self.assertEqual(process.returncode, -9)
        self.assertIn("stage=shutdown exit_code=-9 stderr=unrecognized", err.getvalue())
        self.assertNotIn(CANARY, err.getvalue())
