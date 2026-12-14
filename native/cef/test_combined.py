"""Offline ENG-03 contract checks. No SDK, browser or network required."""

from collections import Counter
from dataclasses import replace
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import probe


RECEIPT = b"\n".join([
    probe.VERSION.encode(), b"created 4", b"entry", b"restricted", b"created 7", b"entry",
    b"restricted", b"closed 4", b"page", b"installed", b"armed", b"veto 7",
    b"retained A", b"sample 1", b"created 12", b"page", b"restricted", b"sample 2",
    b"reorder 7", b"sample 3", b"sample 4", b"sample 5", b"created 5", b"page",
    b"restricted", b"sample 6", b"sample 7", b"sample 8", b"closed 12", b"sample 9",
    b"created 14", b"page", b"restricted", b"sample 10", b"page", b"sample 11",
    b"closed 5", b"closed 7", b"closed 14",
])
HELPERS = Counter(["gpu-process", "utility", "renderer"])
LAUNCH = "a" * 32
WORKER = "b" * 32
PROFILE = "c" * 32
REQUEST = {"phase": "duplicate", "status": "challenge", "proof": {"worker": WORKER}}


def completed(tabs=(7, 12, 5, 14)):
    session = probe.Challenges(None, LAUNCH, PROFILE)
    bridge = probe.Bridge(None, session)
    bridge.original, bridge.copy, anchor, current = (
        probe.Binding(PROFILE, LAUNCH, native, tab, 1, f"{tab:032X}")
        for native, tab in zip((7, 12, 5, 14), tabs)
    )
    session.round = len(probe.PHASES)
    session.live = {b.tab: b for b in (bridge.original, anchor, current)}
    session.retired = {bridge.copy}
    return bridge


def observation(rows, claims=None):
    return {"phase": "duplicate", "status": "inventory",
            "proof": {"rows": rows, "worker": WORKER, "claims": claims}}


def sample(session, *rows, scope=None):
    if not session.pending:
        session.request()
    path = session.directory / (session.pending + ".native")
    header = scope or f"{session.profile} {session.pending}"
    path.write_text("\n".join([header, *rows]), encoding="ascii", newline="\n")


class CombinedTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory(prefix="rustriva-binding-test-")
        self.addCleanup(work.cleanup)
        self.session = probe.Challenges(Path(work.name), LAUNCH, PROFILE)

    def test_equal_ids_in_opposite_namespaces_never_determine_the_pair(self):
        session = self.session
        sample(session, "91 1 1 " + "1" * 32, "23 2 1 " + "2" * 32)
        claims = [[91, "A"*32, "2"*32], [23, "B"*32, "1"*32]]
        session.verify(claims, {23: 3, 91: 3})
        self.assertEqual((session.live[91].native, session.live[23].native), (23, 91))
        with self.assertRaisesRegex(ValueError, "unsolicited"):
            session.verify(claims, {23: 3, 91: 3})
        # A fresh round can arrive in either order. The exact document pairs survive.
        sample(session, "23 2 1 " + "3" * 32, "91 1 1 " + "4" * 32)
        session.verify([[23, "B"*32, "4"*32], [91, "A"*32, "3"*32]], {91: 3, 23: 3})
        sample(session, "23 2 1 " + "5" * 32, "91 1 1 " + "6" * 32)
        with self.assertRaisesRegex(ValueError, "rebound"):
            session.verify([[23, "B"*32, "5"*32], [91, "A"*32, "6"*32]], {91: 3, 23: 3})
        self.assertEqual(session.round, 2)

    def test_reject_duplicate_missing_malformed_and_ambiguous_evidence(self):
        first, second = [3, "A"*32, "1"*32], [6, "B"*32, "2"*32]
        a = "42 1 1 " + "1" * 32
        b = "73 1 1 " + "2" * 32
        same = {3: 7, 6: 7}
        cases = [
            ([a], [first, second], same), ([a, b], [first], same),
            ([a, b], [first, first], same), ([a, b], [first, [6, "A"*32, "2"*32]], same),
            ([a, b], [first, [6, "B"*32, "1"*32]], same),
            ([a, b], [first, [6, "B"*32, "3"*32]], same),
            ([a, b], [first, [True, "B"*32, "2"*32]], same),
            ([a, b], [first, [6, "canary", "2"*32]], same),
            ([a, b], [first, second], {3: 7, 6: 8}),
            ([a, "73 1 2 " + "2"*32], [first, second], same),
            ([a, "42 1 1 " + "2"*32], [first, second], same),
            ([a, "73 1 1 " + "1"*32], [first, second], same),
            ([a, "73 1 1 canary"], [first, second], same),
            ([a, "2147483648 1 1 " + "2"*32], [first, second], same),
        ]
        for index, (native, claims, windows) in enumerate(cases):
            with self.subTest(case=index):
                session = probe.Challenges(self.session.directory, f"{index:032x}", PROFILE)
                sample(session, *native)
                with self.assertRaises(ValueError) as failure:
                    session.verify(claims, windows)
                self.assertNotIn("canary", str(failure.exception))
                self.assertEqual((session.live, session.round, session.pending), ({}, 0, None))

    def test_replay_wrong_root_and_changed_window_fail_closed(self):
        for index, (scope, root, nonce) in enumerate([
            (f"{'f'*32} {LAUNCH}-2", 1, "2"*32),
            (f"{PROFILE} {'e'*32}-2", 1, "2"*32),
            (f"{PROFILE} {LAUNCH}-1", 1, "2"*32),
            (None, 2, "2"*32),
            (None, 1, "1"*32),
        ]):
            with self.subTest(case=index):
                directory = self.session.directory / str(index)
                directory.mkdir()
                session = probe.Challenges(directory, LAUNCH, PROFILE)
                sample(session, "9 1 1 " + "1"*32)
                session.verify([[23, "B"*32, "1"*32]], {23: 8})
                previous = session.live.copy()
                sample(session, f"9 1 {root} {nonce}", scope=scope)
                with self.assertRaises(ValueError):
                    session.verify([[23, "B"*32, nonce]], {23: 8})
                self.assertEqual(session.live, previous)

    def test_delayed_close_cannot_target_replacement_or_foreign_session(self):
        session = self.session
        sample(session, "3 1 1 " + "1"*32, "5 1 1 " + "2"*32)
        session.verify([[91, "A"*32, "1"*32], [92, "B"*32, "2"*32]], {91: 1, 92: 1})
        old = session.live[92]
        sample(session, "3 1 1 " + "3"*32, "7 1 1 " + "4"*32)
        session.verify([[91, "A"*32, "3"*32], [93, "C"*32, "4"*32]], {91: 1, 93: 1}, close=old)
        current = session.live[93]
        for rejected in (old, replace(old, tab=93), replace(current, profile="f"*32),
                         replace(current, launch="e"*32)):
            with self.assertRaisesRegex(ValueError, "stale close"):
                session.admit_close(rejected)
        self.assertEqual(session.live[93], current)
        sample(session, "3 1 1 " + "5"*32, "7 2 1 " + "6"*32)
        session.verify([[91, "A"*32, "5"*32], [93, "D"*32, "6"*32]], {91: 1, 93: 1}, reload=93)
        with self.assertRaisesRegex(ValueError, "stale close"):
            session.admit_close(current)
        sample(session, "3 1 1 " + "7"*32, "7 3 1 " + "8"*32)
        with self.assertRaisesRegex(ValueError, "stale replacement"):
            session.verify([[91, "A"*32, "7"*32], [93, "B"*32, "8"*32]], {91: 1, 93: 1}, reload=93)

    def test_worker_epoch_is_stable_until_restart_and_must_then_change(self):
        bridge = probe.Bridge(None, self.session)
        bridge.worker = WORKER
        changed = dict(REQUEST, proof={"worker": "d"*32})
        with self.assertRaisesRegex(ValueError, "wrong worker"):
            bridge.observe(changed)
        bridge.count = 7
        with self.assertRaisesRegex(ValueError, "did not restart"):
            bridge.observe(dict(changed, phase="restart"))
        bridge.observe({"status": "waiting", "phase": "sleep", "proof": {}})
        with self.assertRaisesRegex(ValueError, "did not restart"):
            bridge.observe(dict(REQUEST, phase="restart"))
        bridge.observe(dict(changed, phase="restart"))
        with self.assertRaisesRegex(ValueError, "invalid inventory"):
            bridge.observe(dict(observation([]), phase="restart"))
        self.assertEqual(bridge.worker, "d"*32)

    def test_native_trace_and_window_topology(self):
        self.assertEqual(probe.check_combined(0, RECEIPT, HELPERS, completed()), 4)
        fields = RECEIPT.split(b"\n")
        for i in range(len(fields)):
            with self.subTest(i=i), self.assertRaises(ValueError):
                probe.check_combined(0, b"\n".join(fields[:i] + fields[i + 1:]), HELPERS, completed())
        for receipt in [RECEIPT.replace(b"sample 8\nclosed 12", b"closed 12\nsample 8"),
                        RECEIPT.replace(b"sample 9", b"sample 6"), RECEIPT + b"\nextra"]:
            with self.assertRaises(ValueError):
                probe.check_combined(0, receipt, HELPERS, completed())
        with self.assertRaises(ValueError):
            probe.check_combined(1, RECEIPT, HELPERS, completed())
        with self.assertRaises(ValueError):
            probe.check_combined(0, RECEIPT, Counter(["renderer"]), completed())

    def test_compare_independent_bindings_and_reject_wrong_native_targets(self):
        for tabs, count in [([17, 18, 19, 20], 0), ([7, 5, 12, 8], 1), ([7, 12, 6, 9], 2)]:
            self.assertEqual(probe.check_combined(0, RECEIPT, HELPERS, completed(tabs)), count)
        for label in (b"veto 7", b"reorder 7", b"created 12", b"closed 12"):
            with self.assertRaises(ValueError):
                bad = RECEIPT.replace(label, label.split()[0] + b" 5")
                probe.check_combined(0, bad, HELPERS, completed())

    def test_profile_uses_exactly_one_restricted_browser(self):
        receipt = probe.VERSION.encode() + b"\ncreated 42\nentry\nrestricted\nsample 1\nclosed 42"
        self.assertTrue(probe.check_profile(receipt, 42, 42))
        self.assertFalse(probe.check_profile(receipt, 43, 42))
        with self.assertRaises(ValueError):
            probe.check_profile(receipt, 43, 43)
        for bad in (b"0", b"042", b"-1", b"2147483648", b"text", b"42\nrestricted"):
            with self.assertRaises(ValueError):
                probe.check_profile(receipt.replace(b"42", bad), 42, 42)
        with self.assertRaises(ValueError):
            probe.check_profile(receipt.replace(b"closed 42", b"closed 43"), 42, 42)

    def test_no_untyped_messages_or_partial_proofs(self):
        bridge = probe.Bridge(None, self.session)
        bridge.observe(REQUEST)
        with patch("probe.subprocess.run") as invocation:
            for bad in [None, [], {}, observation([]), observation([[False, 1, 1, 0, -1]]),
                        observation([[10, 4, 1, 0, 2**31]]), observation([["secret"] * 5]),
                        observation([[1] * 5] * 4), dict(observation([[1] * 5]), phase="restart"),
                        dict(observation([[1] * 5]), url="secret"),
                        dict(observation([]), status="pass"), dict(observation([]), status="waiting")]:
                with self.assertRaises(ValueError):
                    bridge.observe(bad)
            invocation.assert_not_called()
        self.assertEqual((bridge.count, bridge.history), (0, b""))

    def test_rejection_does_not_advance_the_binding(self):
        bridge = probe.Bridge(None, self.session)
        with patch("probe.subprocess.run") as invocation:
            invocation.return_value = subprocess.CompletedProcess([], 0, stdout=b"1\n")
            bridge.observe(REQUEST)
            sample(self.session, "42 1 1 " + "1" * 32)
            self.assertTrue(bridge.observe(observation([[3, 10, 1, 0, -1]], [[10, "A"*32, "1"*32]])))
            bridge.observe(REQUEST)
            with self.assertRaises(ValueError):
                bridge.observe(observation([[3, 10, 1, 0, -1], [3, 11, 0, 0, -1]]))
        self.assertEqual((bridge.count, bridge.history), (1, b"3 10 1 0 -1\n"))
        self.assertEqual(self.session.live[10].native, 42)

    def test_rust_verifier(self):
        source = Path(__file__).with_name("bridge.rs")
        with tempfile.TemporaryDirectory(prefix="rustriva-bridge-test-") as work:
            exe = Path(work) / ("check.exe" if sys.platform == "win32" else "check")
            subprocess.run(["rustc", "--edition=2021", "-Dwarnings", "--test", source,
                            "-o", exe], check=True, timeout=90)
            subprocess.run([exe], check=True, timeout=15, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    unittest.main()
