"""Exercise the MIG-04 handoff without launching Edge."""

import unittest

import capture
from phase7_capture import confirmed_session
from test_capture import sample


class PhaseSevenCapture(unittest.TestCase):
    def test_handoff_keeps_the_final_layout_and_approved_label(self):
        session = confirmed_session(sample())
        first, second = session["windows"]
        self.assertEqual(first["workspace"], {"name": "University", "color": "teal"})
        self.assertIsNone(second["workspace"])
        self.assertTrue(first["groups"][0]["collapsed"])
        self.assertTrue(first["tabs"][0]["active"])
        self.assertEqual(first["tabs"][0]["url"], second["tabs"][0]["url"])

    def test_changed_generation_identity_or_content_stops_the_handoff(self):
        stale = sample()
        stale["collapsed"]["generation"] = stale["retry"]["generation"]
        replacement = sample()
        replacement["collapsed"]["windows"][1]["tabs"][0]["id"] += 1
        changed = sample()
        changed["collapsed"]["windows"][0]["tabs"][0]["title"] = "Unexpected fixture content"
        for result in (stale, replacement, changed):
            with self.assertRaises(capture.Failure):
                confirmed_session(result)
