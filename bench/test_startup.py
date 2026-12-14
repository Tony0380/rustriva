"""Offline tests. No native browser, network listener or process inventory."""

import asyncio
from contextlib import nullcontext, redirect_stderr, redirect_stdout
import hashlib
from io import StringIO
import json
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, Mock, call, patch

import startup


ORIGIN = "http://127.0.0.1:12345"
URL = ORIGIN + "/probe"
BLANK = (7, {7: {"address": None}})
OPEN = (7, {7: {"address": URL}})


def snapshot(label, index=8):
    return {
        "ok": True, "title": "PERF 42", "text": label,
        "controls": [{"role": "button", "name": label, "index": index}],
    }


class StartupTests(unittest.IsolatedAsyncioTestCase):
    async def test_only_a_changed_document_counts_as_the_echo(self):
        client = AsyncMock()
        client.inventory.side_effect = [BLANK, OPEN]
        client.call.side_effect = [
            {"active": 7}, startup.Rejected("snapshot"), snapshot("Start 42", 19),
            {"ok": True}, snapshot("Start 42"), snapshot("Done 42"),
        ]
        markers = []
        with patch.object(asyncio, "sleep", new_callable=AsyncMock) as sleep:
            await startup.exercise(client, URL, markers.append)
        self.assertEqual(sleep.await_count, 2)
        self.assertEqual(markers, [
            "mcp_discovered", "first_command", "navigate_request", "navigate_ack",
            "document_seen", "click_ack", "dom_echo",
        ])
        self.assertEqual(client.call.await_args_list, [
            call("navigate", url=URL), call("snapshot"), call("snapshot"),
            call("click", index=19), call("snapshot"), call("snapshot"),
        ])

    async def test_wrong_tab_or_unverified_control_fails(self):
        for inventory, responses in (
            ([OPEN], []),
            ([BLANK], [{"active": 9}]),
            ([BLANK], [{"active": 7}, {**snapshot("Start 42"), "controls": [
                {"role": "link", "name": "Start 42", "index": 1},
            ]}]),
            ([BLANK, (9, {9: {"address": URL}})],
             [{"active": 7}, snapshot("Start 42"), {"ok": True}, snapshot("Done 42")]),
        ):
            client = AsyncMock()
            client.inventory.side_effect = inventory
            client.call.side_effect = responses
            with self.assertRaises(RuntimeError):
                await startup.exercise(client, URL, Mock())

    async def test_timeout_and_forced_exit_are_failures_and_scratch_is_removed(self):
        child = Mock(returncode=None)
        child.wait = AsyncMock(side_effect=[TimeoutError(), 1])
        client = AsyncMock()
        client.inventory.return_value = BLANK
        client.call.side_effect = [{"active": 7}, snapshot("Start 42"), {"ok": True}, TimeoutError()]
        server = SimpleNamespace(authority="127.0.0.1:12345", served=1, failed=False)
        with (patch.object(startup, "fixture", return_value=nullcontext(server)),
              patch.object(startup, "Client", return_value=client),
              patch.object(asyncio, "create_subprocess_exec", return_value=child) as spawn):
            row = await startup.replay("synthetic-browser")
        self.assertEqual(spawn.call_args.args,
                         ("synthetic-browser", "--hidden", "--mcp", "--allow-origin", ORIGIN))
        kwargs = spawn.call_args.kwargs
        for key in ("TEMP", "TMP", "TMPDIR"):
            self.assertEqual(kwargs["env"][key], kwargs["cwd"])
        self.assertFalse(Path(kwargs["cwd"]).exists())
        self.assertNotIn("dom_echo", row["markers_ns"])
        self.assertIn("exited", row["markers_ns"])
        self.assertEqual(row["errors"], ["interaction_timeout", "exit_timeout", "nonzero_exit"])
        child.stdin.close.assert_called_once()
        child.kill.assert_called_once()
        self.assertEqual(child.wait.await_count, 2)

    async def test_duplicate_requests_abort_series_without_percentiles(self):
        server = SimpleNamespace(authority="127.0.0.1:12345", served=2, failed=False)
        with (patch.object(startup, "fixture", return_value=nullcontext(server)),
              patch.object(startup, "launch") as launch):
            report = await startup.measure(Path(__file__))
        launch.assert_awaited_once()
        self.assertEqual(report["warmup"]["errors"], ["fixture_failed"])
        self.assertEqual(report["samples"], [])
        self.assertNotIn("summary_ms", report)

    async def test_distribution_excludes_warmup_and_uses_nearest_rank(self):
        names = ("launched", "mcp_discovered", "first_command", "document_seen", "dom_echo")
        rows = [{"markers_ns": dict.fromkeys(names, i * 1_000_000), "errors": []}
                for i in [900, *range(30, 0, -1)]]
        with patch.object(startup, "replay", side_effect=rows):
            report = await startup.measure(Path(__file__))
        self.assertEqual(report["samples"], rows[1:])
        self.assertEqual(report["summary_ms"]["dom_echo"],
                         {"median": 15.5, "p95": 29, "iqr": 14.5})
        self.assertEqual(report["browser_comparison"], "blocked")

    async def test_changed_binary_invalidates_series(self):
        with (patch.object(startup, "replay", return_value={"errors": []}),
              patch.object(startup, "digest", side_effect=["before", "after"])):
            report = await startup.measure(Path(__file__))
        self.assertEqual(report["error"], "binary_changed")
        self.assertNotIn("summary_ms", report)


class DiagnosticsTests(unittest.TestCase):
    def test_windows_checkpoint_is_reproducible_from_ordered_markers(self):
        source = Path(__file__).with_name("windows-startup.json")
        report = json.loads(source.read_text(encoding="utf-8"))
        self.assertEqual(report["fixture_sha256"], hashlib.sha256(startup.PAGE).hexdigest())
        self.assertEqual(len(report["samples"]), report["requested"])
        self.assertEqual(startup.summary(report["samples"]), report["summary_ms"])
        for row in [report["warmup"], *report["samples"]]:
            self.assertEqual(row["errors"], [])
            self.assertEqual(row["documents"], 1)
            markers = row["markers_ns"]
            self.assertEqual(list(markers), [
                "launch_request", "launched", "mcp_discovered", "first_command",
                "navigate_request", "navigate_ack", "document_seen", "click_ack",
                "dom_echo", "exited",
            ])
            self.assertEqual(markers["launch_request"], 0)
            self.assertEqual(list(markers.values()), sorted(markers.values()))

    def test_failed_launch_does_not_log_untrusted_details(self):
        out, err = StringIO(), StringIO()
        server = SimpleNamespace(authority="127.0.0.1:12345")
        with (redirect_stdout(out), redirect_stderr(err),
              patch.object(startup.sys, "platform", "darwin"),
              patch.object(startup, "fixture", return_value=nullcontext(server)),
              patch.object(asyncio, "create_subprocess_exec", side_effect=OSError("private-canary"))):
            self.assertEqual(startup.main([__file__]), 1)
        self.assertNotIn("private-canary", out.getvalue() + err.getvalue())
        self.assertNotIn(__file__, out.getvalue() + err.getvalue())
        self.assertTrue(json.loads(out.getvalue())["warmup"]["errors"])
