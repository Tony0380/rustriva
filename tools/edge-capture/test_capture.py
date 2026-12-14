"""Offline checks for the MIG-02 controller. Never launch Edge or the inspector."""

from copy import deepcopy
from http.client import HTTPMessage
from io import BytesIO
import json
import queue
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import capture


def sample():
    windows = [
        {"id": 13, "tabs": [
            {"id": 20, "title": "Portal", "path": "/Portal", "group": None,
             "pinned": True, "active": False},
            {"id": 21, "title": "Lectures", "path": "/Lectures", "group": 345,
             "pinned": False, "active": True},
            {"id": 22, "title": "Exercises", "path": "/Exercises", "group": 345,
             "pinned": False, "active": False}
        ], "groups": [{"id": 345, "color": "blue", "title": "Databases", "collapsed": False}]},
        {"id": 14, "tabs": [
            {"id": 23, "title": "Portal", "path": "/Portal", "group": None,
             "pinned": False, "active": True}
        ], "groups": []}
    ]
    retry = deepcopy(windows)
    retry[1]["tabs"][0]["id"] = 24
    collapsed = deepcopy(retry)
    collapsed[0]["tabs"][0]["active"] = True
    collapsed[0]["tabs"][1]["active"] = False
    collapsed[0]["groups"][0]["collapsed"] = True
    return {"original": {"generation": 0, "windows": windows},
            "restored": {"generation": 2, "windows": deepcopy(windows)},
            "retry": {"generation": 7, "windows": retry},
            "collapsed": {"generation": 9, "windows": collapsed}}


class MacEligibility(unittest.TestCase):
    @patch.object(capture.subprocess, "run")
    def test_require_both_signatures(self, run):
        for statuses in ([1], [0, 1]):
            run.reset_mock()
            run.side_effect = [SimpleNamespace(returncode=code, stderr=b"invalid signature")
                               for code in statuses]
            with self.assertRaises(capture.Failure):
                capture.mac_preflight("bundle", "executable")
            self.assertEqual(len(statuses), run.call_count)
            for args, _ in run.call_args_list:
                self.assertIn("--strict", args[0])
                self.assertIn("arm64", args[0])
                self.assertIn("-R", args[0])
                self.assertTrue(args[0][args[0].index("-R") + 1].startswith("=anchor apple"))

    @patch.object(capture.subprocess, "run")
    def test_reject_redirection_and_ambiguous_preferences(self, run):
        ok = SimpleNamespace(returncode=0)
        absent = SimpleNamespace(returncode=1, stderr=b"does not exist")
        for blocked in (ok, SimpleNamespace(returncode=1, stderr=b"read failed")):
            run.side_effect = [ok, ok, absent, blocked]
            with self.assertRaises(capture.Failure):
                capture.mac_preflight("bundle", "executable")
        run.side_effect = [ok, ok] + [absent] * 4
        capture.mac_preflight("bundle", "executable")


class CaptureTest(unittest.TestCase):
    def test_exact_projection_and_manual_label_only(self):
        seen = []

        def observe(_, session, labelled):
            seen.append((deepcopy(session), labelled))

        with patch.object(capture, "inspect", side_effect=observe):
            capture.verify(sample(), None)
        expected = json.loads((capture.ROOT / "fixtures/session-v1.json").read_text(encoding="utf-8"))
        self.assertEqual([False, True, False], [labelled for _, labelled in seen])
        self.assertEqual(seen[1][0], expected)
        self.assertTrue(all(window["workspace"] is None for i in [0, 2]
                            for window in seen[i][0]["windows"]))

    def reject(self, result):
        with patch.object(capture, "inspect") as inspector:
            with self.assertRaises(capture.Failure):
                capture.verify(result, None)
            inspector.assert_not_called()

    def test_equal_snapshots_require_generation_change_after_reversal(self):
        result = sample()
        result["restored"]["generation"] = 0
        self.reject(result)

    def test_equal_url_replacement_requires_a_new_id(self):
        for reused in (20, 23):
            with self.subTest(reused=reused):
                result = sample()
                for key in ("retry", "collapsed"):
                    result[key]["windows"][1]["tabs"][0]["id"] = reused
                self.reject(result)

    def test_wrong_order_incomplete_and_duplicate_instances(self):
        for edit in (lambda tabs: tabs.reverse(), lambda tabs: tabs.pop(),
                     lambda tabs: tabs.append(tabs[0])):
            result = sample()
            for key in ("original", "restored", "retry"):
                edit(result[key]["windows"][0]["tabs"])
            self.reject(result)

    def test_unknown_metadata_origin_or_selection_fails_closed(self):
        for update in ({"incognito": True}, {"path": "/Archive"}, {"active": False},
                       {"active": 1}, {"group": 346}, {"pinned": True},
                       {"path": "https://example.net/"}, {"title": "Unexpected"}):
            with self.subTest(fields=update):
                result = sample()
                for key in ("original", "restored", "retry"):
                    result[key]["windows"][0]["tabs"][1].update(update)
                self.reject(result)

    def test_collapse_does_not_replace_or_regroup_tabs(self):
        result = sample()
        result["collapsed"]["windows"][0]["tabs"][1]["id"] = 25
        self.reject(result)
        result = sample()
        result["collapsed"]["windows"][0]["groups"][0]["collapsed"] = False
        self.reject(result)

    def test_reject_additional_permissions_before_creating_extension(self):
        with self.assertRaises(capture.Failure):
            capture.capture(None, None, permissions=("tabs", "tabGroups"))


class FixtureTransportTest(unittest.TestCase):
    def setUp(self):
        self.request = object.__new__(capture.Fixture)
        self.request.server = SimpleNamespace(prefix="/fixture", server_port=4567,
                                              responses=queue.Queue(maxsize=1))
        self.request.path = "/fixture/result"
        self.request.connection = Mock()
        self.request.send_error = Mock()
        self.request.send_response = Mock()
        self.request.end_headers = Mock()

    def send(self, **headers):
        self.request.rfile = BytesIO(b"{}")
        self.request.headers = HTTPMessage()
        required = {"Host": "127.0.0.1:4567", "Origin": "chrome-extension://" + "a" * 32,
                    "Content-Length": "2"}
        for key, value in (required | headers).items():
            if value is not None:
                self.request.headers[key] = value
        self.request.do_POST()

    def test_only_one_complete_report(self):
        self.send()
        self.request.send_response.assert_called_once_with(204)
        self.send()
        self.request.send_error.assert_called_once_with(409)
        self.assertEqual(self.request.server.responses.get_nowait(), b"{}")

    def test_host_origin_frame_length_and_path(self):
        for override in ({"Host": "localhost:4567"}, {"Origin": None},
                         {"Origin": "http://127.0.0.1:4567"}, {"Content-Length": "16385"},
                         {"Content-Length": "3"}, {"Transfer-Encoding": "chunked"}):
            with self.subTest(headers=override):
                self.send(**override)
                self.assertTrue(self.request.server.responses.empty())
        self.request.path = "/other/result"
        self.send()
        self.assertTrue(self.request.server.responses.empty())
