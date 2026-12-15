"""Verify the observer counts a connection even when no HTTP request is sent."""

from contextlib import ExitStack, redirect_stdout
from io import StringIO
from pathlib import Path
import runpy
import socket
from subprocess import CompletedProcess
import sys
import unittest
from unittest.mock import patch


check = runpy.run_path(str(Path(__file__).with_name("check-desktop.py")))
listener = check["Listener"]


class DailyModesObserver(unittest.TestCase):
    def invoke(self, *, extra=False):
        output = StringIO()
        with ExitStack() as stack:
            def child(args, **_):
                if extra:
                    # Keep this guest connection open through server_close.
                    # The accepted socket's timeout must let its handler finish.
                    stack.enter_context(socket.create_connection(("127.0.0.1", int(args[-1]))))
                return CompletedProcess(args, 0, b"PASS: managed and private daily modes in EN and IT\n", b"")

            stack.enter_context(patch.object(sys, "argv", ["check-desktop", sys.executable, "--daily-modes"]))
            stack.enter_context(patch.object(check["subprocess"], "run", side_effect=child))
            stack.enter_context(patch.dict(check["main"].__globals__, {
                "Listener": lambda **_: listener(socket_timeout=0.1),
            }))
            stack.enter_context(redirect_stdout(output))
            if extra:
                with self.assertRaisesRegex(SystemExit, "unexpected connection to the daily modes listener"):
                    check["main"]()
            else:
                check["main"]()
        return output.getvalue()

    def test_listener_accepts_only_the_two_controls(self):
        self.assertIn("zero browser TCP connections to the fixture listener", self.invoke())

    def test_idle_socket_counts_before_success_is_reported(self):
        self.assertEqual(self.invoke(extra=True), "")
