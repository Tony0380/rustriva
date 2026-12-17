"""Portable negative controls for the AppKit picker test contract."""

import importlib.util
from email.message import Message
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from urllib.request import ProxyHandler, Request, build_opener


SPEC = importlib.util.spec_from_file_location("macos_pickers", Path(__file__).with_name("check-macos-pickers.py"))
pickers = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pickers)


def process(code, out, error=""):
    return subprocess.CompletedProcess([], code, out + "\n", error)


class CapabilityTests(unittest.TestCase):
    def test_only_exact_live_outcomes_are_accepted(self):
        self.assertEqual(pickers.capability(process(0, "ready")), "ready")
        for label in pickers.BLOCKED:
            with self.subTest(label=label):
                self.assertEqual(pickers.capability(process(77, label)), label)
                with self.assertRaises(pickers.Failure):
                    pickers.capability(process(0, label))
        for outcome in (process(1, "ready"), process(77, "ready"), process(77, "other"),
                        process(0, "ready\nother"), process(0, "ready", "unexpected")):
            with self.assertRaises(pickers.Failure):
                pickers.capability(outcome)

    def test_revoked_access_cannot_start_a_control(self):
        with tempfile.TemporaryDirectory() as root:
            artifact = Path(root) / "artifact"
            artifact.write_bytes(b"synthetic executable")
            with patch.object(pickers, "preflight", return_value="accessibility-unavailable"), \
                    patch.object(pickers, "controller_action") as action:
                with self.assertRaisesRegex(pickers.Failure, "capability-changed"):
                    pickers.exercise(artifact, artifact, artifact.parent)
                action.assert_not_called()

    def test_appkit_failure_cannot_start_regular_browser(self):
        with tempfile.TemporaryDirectory() as root:
            artifact = Path(root) / "artifact"
            artifact.write_bytes(b"synthetic executable")
            with patch.object(pickers, "preflight", return_value="ready"), \
                    patch.object(pickers, "controller_action", side_effect=pickers.Failure("sheet")) as action, \
                    patch.object(pickers, "observe_import") as imported, \
                    patch.object(pickers, "observe_save") as saved:
                with self.assertRaisesRegex(pickers.Failure, "sheet"):
                    pickers.exercise(artifact, artifact, artifact.parent)
                self.assertEqual(action.call_args.args[1:3], ("appkit-control-complete", "control"))
                imported.assert_not_called()
                saved.assert_not_called()
            self.assertEqual(list(artifact.parent.iterdir()), [artifact])

    def test_regular_cancellation_is_exercised_before_independent_location_failure(self):
        with tempfile.TemporaryDirectory() as root:
            artifact = Path(root) / "artifact"
            artifact.write_bytes(b"synthetic executable")
            def appkit(_controller, _work, suite):
                if suite == "select":
                    raise pickers.Failure("appkit-open-move-folder-no-transition")
            with (patch.object(pickers, "preflight", return_value="ready"),
                  patch.object(pickers, "exercise_appkit", side_effect=appkit) as controls,
                  patch.object(pickers, "observe_import") as imported,
                  patch.object(pickers, "observe_save") as saved,
                  patch("builtins.print")):
                with self.assertRaisesRegex(pickers.Failure, "^appkit-open-move-folder-no-transition$"):
                    pickers.exercise(artifact, artifact, artifact.parent)
            self.assertEqual([call.args[-1] for call in controls.call_args_list], ["cancel", "select"])
            self.assertEqual([(call.args[2], call.args[3], call.args[4]) for call in imported.call_args_list],
                             [("en", "setup", "cancel"), ("en", "settings", "cancel"),
                              ("it", "setup", "cancel"), ("it", "settings", "cancel")])
            self.assertEqual([(call.args[2], call.args[3]) for call in saved.call_args_list],
                             [("en", "cancel"), ("it", "cancel")])

    def test_controller_reports_only_fixed_subcases_after_preflight(self):
        labels = ("appkit-open-accept-initial-activation", "appkit-open-cancel-initial-foreground",
                  "appkit-save-accept-process-exited", "appkit-save-cancel-native-creation-changed",
                  "appkit-save-accept-foreground-lost", "appkit-open-accept-fixture-signal",
                  "appkit-open-cancel-native-executable-mismatch",
                  "appkit-open-accept-app-not-registered", "appkit-open-accept-app-executable-unavailable",
                  "appkit-open-accept-app-launch-date-changed", "appkit-open-accept-app-launch-date-lost",
                  "appkit-save-accept-unexpected-fixture-file", "appkit-save-accept-unexpected-fixture-cancel",
                  "appkit-open-cancel-unexpected-fixture-accept", "appkit-save-cancel-aqua-unavailable")
        for label in labels:
            with self.subTest(label=label), patch.object(pickers, "command", return_value=process(1, label)):
                with self.assertRaisesRegex(pickers.Failure, f"^{label}$"):
                    pickers.controller_action("compiled", "appkit-control-complete", "control")
        for outcome in (process(1, "appkit-open-accept-title:/any"), process(77, "aqua-unavailable"),
                        process(1, "appkit-open-accept-window\nfixture-stage=/private"),
                        process(1, "appkit-open-unplanned-initial-activation")):
            with patch.object(pickers, "command", return_value=outcome):
                with self.assertRaisesRegex(pickers.Failure, "^controller-process$"):
                    pickers.controller_action("compiled", "appkit-control-complete", "control")

    def test_owned_fixture_stage_survives_exit_and_identity_failures(self):
        labels = ("appkit-open-accept-fixture-signal", "appkit-save-accept-process-exited",
                  "appkit-open-accept-native-executable-mismatch")
        for label in labels:
            with self.subTest(label=label), patch.object(
                    pickers, "command", return_value=process(1, label + "\nfixture-stage=panel-requested")):
                with self.assertRaisesRegex(pickers.Failure, f"^{label} fixture-stage=panel-requested$"):
                    pickers.controller_action("compiled", "appkit-control-complete", "control")

    def test_activation_key_window_and_panel_failures_are_distinct(self):
        cases = {
            "initial-activation": "window-ready",
            "initial-foreground": "window-ready",
            "initial-key-window": "window-ready",
            "panel-authorization": "key-window-ready",
            "panel-foreground-lost": "panel-requested",
            "foreground-lost": "panel-visible",
        }
        for reason, stage in cases.items():
            label = f"appkit-open-accept-{reason} fixture-stage={stage}"
            result = process(1, label.replace(" fixture-stage", "\nfixture-stage"))
            with (self.subTest(stage=stage, reason=reason),
                  patch.object(pickers, "command", return_value=result)):
                with self.assertRaisesRegex(pickers.Failure, f"^{label}$"):
                    pickers.controller_action("compiled", "appkit-control-complete", "control")

    def test_requires_all_appkit_cases_in_order_including_changed_folder(self):
        complete = "appkit-control-complete"
        progress = list(pickers.APPKIT_PROGRESS)
        with patch.object(pickers, "command", return_value=process(0, "\n".join([*progress, complete]))):
            pickers.controller_action("compiled", complete, "control")
        for attempted in ([], progress[:2], progress[:4], progress[1:], progress[::-1]):
            with patch.object(pickers, "command", return_value=process(0, "\n".join([*attempted, complete]))):
                with self.assertRaisesRegex(pickers.Failure, "^controller-process$"):
                    pickers.controller_action("compiled", complete, "control")

    def test_folder_transition_reports_separate_bounded_failures(self):
        complete = "appkit-control-complete"
        progress = pickers.APPKIT_PROGRESS[:4]
        stage = "fixture-stage=panel-visible"
        cases = {
            "folder-no-transition": "tree=same focus=same fields=0 overlays=0 recipient=owned",
            "folder-focus-unchanged": "tree=changed focus=same fields=1 overlays=1 recipient=owned",
            "folder-outside-scope": "tree=changed focus=outside fields=0 overlays=0 recipient=other",
        }
        for reason, evidence in cases.items():
            lines = [*progress, f"appkit-open-move-{reason}", stage,
                     f"picker-stage=folder-selector role=list scope=owned count=1 {evidence}"
                     " entries=0 entry-action=absent"]
            with (self.subTest(reason=reason),
                  patch.object(pickers, "command", return_value=process(1, "\n".join(lines)))):
                with self.assertRaisesRegex(pickers.Failure, f"^appkit-open-move-{reason} "):
                    pickers.controller_action("compiled", complete, "control")
        for unsafe in ("fields=3", "recipient=123456", "recipient=/tmp", "pid=1"):
            lines = [*progress, "appkit-open-move-folder-outside-scope", stage,
                     "picker-stage=folder-selector role=list scope=owned count=1 tree=changed focus=outside "
                     f"fields=0 overlays=0 recipient=other entries=0 entry-action=absent {unsafe}"]
            with patch.object(pickers, "command", return_value=process(1, "\n".join(lines))):
                with self.assertRaisesRegex(pickers.Failure, "^controller-process$"):
                    pickers.controller_action("compiled", complete, "control")

    def test_picker_diagnostic_uses_only_closed_stages_roles_scopes_and_counts(self):
        failure = "appkit-open-accept-control"
        stage = "fixture-stage=panel-visible"
        completed = list(pickers.APPKIT_PROGRESS[:2])
        diagnosis = "picker-stage=folder-selector role=combo-box scope=owned count=1"
        with patch.object(pickers, "command", return_value=process(
                1, "\n".join([*completed, failure, stage, diagnosis]))):
            with self.assertRaisesRegex(pickers.Failure, "^" + " ".join(
                    [failure, stage, diagnosis, *completed]) + "$"):
                pickers.controller_action("compiled", "appkit-control-complete", "control")
        for unsafe in (
                diagnosis + " filename=opaque", diagnosis.replace("count=1", "count=17"),
                diagnosis.replace("combo-box", "unexpected-role"), diagnosis.replace("owned", "/private"),
                diagnosis.replace("folder-selector", "arbitrary-label"), diagnosis + "\n" + diagnosis):
            with patch.object(pickers, "command", return_value=process(
                    1, "\n".join([*completed, failure, stage, unsafe]))):
                with self.assertRaisesRegex(pickers.Failure, "^controller-process$"):
                    pickers.controller_action("compiled", "appkit-control-complete", "control")

    def test_close_distinguishes_ax_failure_and_exit_after_acknowledgement(self):
        complete = "appkit-control-complete"
        for reason, stage, ax in (
                ("action", "panel-responded", "unavailable"),
                ("fixture-close-handshake", "window-closed", "success"),
                ("unexpected-fixture-accept", "window-closed", "success")):
            label = f"appkit-open-cancel-{reason}"
            observation = f"picker-stage=close-window role=button scope=owned count=1 ax={ax}"
            output = f"{label}\nfixture-stage={stage}\n{observation}"
            with self.subTest(reason=reason), patch.object(pickers, "command", return_value=process(1, output)):
                with self.assertRaisesRegex(pickers.Failure, "^" + output.replace("\n", " ") + "$"):
                    pickers.controller_action("compiled", complete, "control")
        for invalid in ("picker-stage=final-button role=button scope=owned count=1 ax=unavailable",
                        "picker-stage=close-window role=button scope=owned count=1 ax=some-raw-error"):
            output = "appkit-open-cancel-action\nfixture-stage=panel-responded\n" + invalid
            with patch.object(pickers, "command", return_value=process(1, output)):
                with self.assertRaisesRegex(pickers.Failure, "^controller-process$"):
                    pickers.controller_action("compiled", complete, "control")


class TrafficTests(unittest.TestCase):
    def test_anonymous_worker_and_wrong_traffic(self):
        headers = Message()
        headers["Host"] = "127.0.0.1:1234"
        host = headers["Host"]
        self.assertEqual(pickers.request_category("GET", "/text", headers, host), "page")
        headers["Accept"] = "text/plain"
        self.assertEqual(pickers.request_category("GET", "/text", headers, host), "unexpected")
        headers["Accept-Encoding"] = "identity"
        self.assertEqual(pickers.request_category("GET", "/text", headers, host), "worker")
        for method, path, authority in (("POST", "/text", host), ("GET", "/text?x", host),
                                         ("GET", "/text", "127.0.0.1:4321")):
            self.assertEqual(pickers.request_category(method, path, headers, authority), "unexpected")
        for field in ("Cookie", "Authorization", "Referer", "Range", "Content-Length"):
            headers[field] = "synthetic"
            self.assertEqual(pickers.request_category("GET", "/text", headers, host), "unexpected")
            del headers[field]
        headers["Host"] = host
        self.assertEqual(pickers.request_category("GET", "/text", headers, host), "unexpected")

    def test_closed_listener_reports_empty_and_completed_exchanges(self):
        opener = build_opener(ProxyHandler({}))
        with pickers.traffic() as server:
            address = server.origin + "/text"
            with opener.open(address, timeout=3) as reply:
                self.assertEqual(reply.read(), pickers.BODY)
            worker = Request(address, headers={"Accept": "text/plain", "Accept-Encoding": "identity"})
            with opener.open(worker, timeout=3) as reply:
                self.assertEqual(reply.read(), pickers.BODY)
            with socket.create_connection(server.server_address, timeout=3):
                pass
            self.assertTrue(server.wait_for(3))
        self.assertEqual(server.events, ["page", "worker", "incomplete"])

    def test_shutdown_drains_work_queued_before_accept(self):
        with pickers.Traffic() as server:
            host = f"127.0.0.1:{server.server_port}"
            # There is no serve_forever thread. Both connections stay in the listen backlog.
            with socket.create_connection(server.server_address, timeout=3):
                pass
            with socket.create_connection(server.server_address, timeout=3) as client:
                client.sendall(f"GET /wrong HTTP/1.1\r\nHost: {host}\r\n\r\n".encode())
                client.shutdown(socket.SHUT_WR)
                self.assertEqual(server.events, [])
                server.drain_pending()
                self.assertTrue(server.wait_for(2))
        self.assertCountEqual(server.events, ["incomplete", "unexpected"])


class ReadbackTests(unittest.TestCase):
    def test_closed_destination_rejects_replaced_first_object_and_hot_journal(self):
        with tempfile.TemporaryDirectory() as root:
            home = Path(root)
            store = home / pickers.IMPORT_RELATIVE
            store.mkdir(parents=True)
            (store / "imports.lock").touch()
            first = ("Native picker bookmark one", "http://127.0.0.1:1234/never-load-one")
            payload = '{"title":"Native picker bookmark one","url":"http://127.0.0.1:1234/never-load-one"}'
            with sqlite3.connect(store / "imports.sqlite") as db:
                db.executescript("""
                    PRAGMA application_id = 0x5256494d;
                    PRAGMA user_version = 1;
                    CREATE TABLE destination (profile BLOB, revision INTEGER);
                    CREATE TABLE batches (batch INTEGER, revision INTEGER, undone INTEGER);
                    CREATE TABLE objects (batch INTEGER, kind INTEGER, position INTEGER, id BLOB, payload TEXT);
                    INSERT INTO destination VALUES (x'00000000000000000000000000000001', 1);
                    INSERT INTO batches VALUES (10, 1, NULL);
                """)
                db.execute("INSERT INTO objects VALUES (10, 0, 0, ?, ?)", (b"1" * 16, payload))
            db.close()
            self.assertEqual(pickers.imported(home, 1, [first]), [(*first, b"1" * 16)])
            with self.assertRaisesRegex(pickers.Failure, "import-contents"):
                pickers.imported(home, 1, [("Wrong", first[1])])
            (store / "imports.sqlite-journal").touch()
            with self.assertRaisesRegex(pickers.Failure, "import-files"):
                pickers.imported(home, 1, [first])

    def test_save_requires_exact_bytes_and_quarantine(self):
        with tempfile.TemporaryDirectory() as root:
            output = Path(root) / "output.txt"
            pickers.saved(output, "cancel")
            output.write_bytes(pickers.BODY)
            with self.assertRaisesRegex(pickers.Failure, "cancel-created-output"):
                pickers.saved(output, "cancel")
            with patch.object(pickers, "command", return_value=process(0, "0081;ff;Rustriva;")):
                pickers.saved(output, "accept")
            with patch.object(pickers, "command", return_value=process(1, "")):
                with self.assertRaisesRegex(pickers.Failure, "save-quarantine"):
                    pickers.saved(output, "accept")
            with self.assertRaisesRegex(pickers.Failure, "collision-changed-output"):
                pickers.saved(output, "collision")
            output.write_bytes(pickers.SENTINEL)
            with patch.object(pickers, "command", return_value=process(0, "com.apple.quarantine")):
                with self.assertRaisesRegex(pickers.Failure, "collision-changed-metadata"):
                    pickers.saved(output, "collision")
            with patch.object(pickers, "command", return_value=process(0, "")):
                pickers.saved(output, "collision")

    def test_hosted_fixture_does_not_accept_a_self_hosted_runner(self):
        with patch.dict(pickers.os.environ, {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "self-hosted"}):
            with self.assertRaisesRegex(pickers.Failure, "requires-github-hosted-aqua"):
                pickers.ci_workspace()


if __name__ == "__main__":
    unittest.main()
