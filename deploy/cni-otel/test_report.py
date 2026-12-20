import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

from report import read_spans, report


class WeeklyReport(unittest.TestCase):
    def test_rotation_cutoff_poll_correlation_and_missing_samples(self):
        def span(t, name, kind=None):
            values = {"cni.kind": kind, "cni.queue_ms": 50, "cni.queue_depth": 2,
                      "cni.elapsed_ms": 415} if kind else {}
            return {"name": "cni." + name, "endTimeUnixNano": str(t * 10**9),
                    "attributes": [{"key": k, "value": {
                        "stringValue" if isinstance(v, str) else "intValue": str(v)}}
                                   for k, v in values.items()]}

        with tempfile.TemporaryDirectory() as d:
            for filename, spans in [
                ("cni-old.json", [span(1, "busy"), span(10, "resync"),
                                  span(11, "timeout", "binary"), span(12, "collapse")]),
                ("cni.json", [span(14, "busy"), span(130, "resync"),
                              span(131, "response", "level")]),
            ]:
                data = {"resourceSpans": [{"scopeSpans": [{"spans": spans}]}]}
                (Path(d) / filename).write_text(json.dumps(data) + "\n")
            output = io.StringIO()
            with redirect_stdout(output):
                report(read_spans(Path(d), 10), 132)
            for expected in ["longest gap (s) 120", "disconnect 1 / 2",
                             "binary responses 0 timeouts 1", "p95=415",
                             "'busy': 1", "responses_ge_400ms"]:
                self.assertIn(expected, output.getvalue())


if __name__ == "__main__":
    unittest.main()
