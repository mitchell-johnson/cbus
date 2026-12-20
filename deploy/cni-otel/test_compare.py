import unittest
import io
from contextlib import redirect_stdout
from compare import compare


class PacingReport(unittest.TestCase):
    def test_excludes_legacy_and_startup_and_separates_delivery_from_status(self):
        base = {"cni.sweep_gap_ms": "0"}
        trial = {"cni.sweep_gap_ms": "250"}
        rows = [(1, "resync", {}), (2, "start", base), (3, "collapse", base),
                (4, "resync", base), (5, "timeout", dict(base, **{"cni.kind": "binary"})),
                (64, "resync", trial),
                (65, "switch", dict(trial, **{"cni.delivery": "confirmed", "cni.elapsed_ms": "233"})),
                (71, "switch", dict(trial, **{"cni.delivery": "uncertain"}))]
        stream = io.StringIO()
        with redirect_stdout(stream):
            compare(rows)
        control, trial_text = stream.getvalue().split("gap_ms 250")
        self.assertIn("binary_timeout/100 polls 100.00", control)
        self.assertIn("collapse/100 polls 0.00", control)
        self.assertNotIn("switch_", control)
        self.assertIn("switch_during_poll ms n 1 p50=233", trial_text)
        self.assertIn("'switch_uncertain': 1", trial_text)
        self.assertIn("binary_timeout/100 polls 0.00", trial_text)
