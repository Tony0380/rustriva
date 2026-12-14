import unittest

import probe


class MacRoles(unittest.TestCase):
    def test_only_direct_children_and_exact_role_arguments(self):
        sample = """
           42 /tmp/cefsimple Helper (Renderer) --type=renderer
           42 /tmp/cefsimple Helper --type=utility
           42 /tmp/cefsimple Helper (GPU) --type=gpu-process
          142 /tmp/cefsimple Helper --type=renderer
           42 /tmp/cefsimple Helper --type=utility-other
           42 /tmp/unrelated --type=utility
        """
        self.assertEqual(probe.mac_roles(sample, 42),
                         {"renderer": 1, "gpu-process": 1, "utility": 1})

    def test_sandbox_override_fails_closed(self):
        for switch in ("--no-sandbox", "--disable-gpu-sandbox", "--single-process"):
            with self.assertRaises(ValueError):
                probe.mac_roles(f"42 /tmp/cefsimple Helper --type=renderer {switch}", 42)
