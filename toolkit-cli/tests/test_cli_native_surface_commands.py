"""Typed CLI workflows for the remaining Toolkit command families (#162).

Each command sends Toolkit's own recovered command text and classifies replies
exactly as far as `research/toolkit-client/inventory.json` records them;
unrecorded replies fail closed and the command is never retried.
"""

import json
import subprocess
import sys
import unittest

from tests.test_cgate import peer


class ToolkitCommandFamilyTests(unittest.TestCase):
    def cli(self, host, port, *arguments, status=0):
        process = subprocess.run(
            [sys.executable, "-m", "cbus_toolkit", "cgate",
             "--host", host, "--port", str(port), *map(str, arguments)],
            capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(process.returncode, status, process.stderr + process.stdout)
        return json.loads(process.stdout if process.stdout else process.stderr)

    def cli_failure(self, host, port, *arguments):
        process = subprocess.run(
            [sys.executable, "-m", "cbus_toolkit", "cgate",
             "--host", host, "--port", str(port), *map(str, arguments)],
            capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(process.returncode, 1, process.stderr + process.stdout)
        return json.loads(process.stderr)

    def cli_argparse_failure(self, *arguments):
        process = subprocess.run(
            [sys.executable, "-m", "cbus_toolkit", "cgate",
             "--host", "127.0.0.1", "--port", "1", *map(str, arguments)],
            capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(process.returncode, 2, process.stderr + process.stdout)
        self.assertIn("error:", process.stderr)
        return process.stderr


class ToolkitFamilyWireTests(ToolkitCommandFamilyTests):
    """Every recovered-surface wire/failure case (single copy, no subclasses)."""

    # -- project start ----------------------------------------------------------

    def test_project_start_sends_recovered_text_and_accepts_200(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "project", "start", "TOOLKIT")
        self.assertEqual(sent, [b"[1] PROJECT START TOOLKIT\r\n"])
        self.assertEqual(result["status"], 200)
        self.assertEqual(result["final"], "200 OK.")
        self.assertEqual(result["lines"], ["200 OK."])

    def test_project_start_refuses_408_and_never_replays(self):
        with peer([[b"[1] 408 project not closed\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "project", "start", "TOOLKIT")
        self.assertEqual(sent, [b"[1] PROJECT START TOOLKIT\r\n"])
        self.assertEqual(failure["type"], "CGateError")

    def test_project_start_rejects_invalid_names_before_sending(self):
        self.cli_argparse_failure("project", "start")

    def test_project_start_unrecorded_completion_fails_closed(self):
        for wire in (b"[1] 200 Maybe\r\n", b"[1] 300 Pending\r\n"):
            with self.subTest(wire=wire), peer([[wire]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "project", "start", "TOOLKIT")
            self.assertEqual(sent, [b"[1] PROJECT START TOOLKIT\r\n"])
            self.assertEqual(failure["type"], "RuntimeError")
            self.assertIn("unmodeled", failure["error"])

    # -- ramp group / trigger event reply checks --------------------------------

    def test_ramp_group_accepts_200_and_records_command(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "ramp", "//TEST/254/56/1", "127", "--seconds", "4")
        self.assertEqual(sent, [b"[1] RAMP //TEST/254/56/1 127 4\r\n"])
        self.assertEqual(result["status"], 200)
        self.assertEqual(result["final"], "200 OK.")

    def test_ramp_group_classifies_the_recorded_refusal_text(self):
        with peer([[b"[1] 408 Group light level cannot be changed\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "ramp", "//TEST/254/56/1", "127")
        self.assertEqual(sent, [b"[1] RAMP //TEST/254/56/1 127 0\r\n"])
        self.assertEqual(failure["reply_classification"], "recorded")

    def test_ramp_group_unrecorded_finish_fails_closed(self):
        with peer([[b"[1] 201 Created\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "ramp", "//TEST/254/56/1", "127")
        self.assertEqual(sent, [b"[1] RAMP //TEST/254/56/1 127 0\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_trigger_event_requires_recorded_200_ok_text(self):
        with peer([[b"[1] 200 Maybe\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "trigger", "event", "//TEST/254/202/1", "1")
        self.assertEqual(sent, [b"[1] TRIGGER EVENT //TEST/254/202/1 1\r\n"])
        self.assertIn("did not complete", failure["error"])

    # -- config obget / obset ---------------------------------------------------

    def test_config_get_streams_rows_and_finishes_on_303(self):
        with peer([[b"[1] 303 sync-time=yes\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "config", "get", "sync-time")
        self.assertEqual(sent, [b"[1] config get sync-time\r\n"])
        self.assertEqual(result["operation"], "config-get")
        self.assertTrue(result["cgate_accepted"])
        self.assertEqual(result["response"], "303 sync-time=yes")

    def test_config_get_classifies_recorded_errors_and_rejects_unmodeled(self):
        for reply in (b"[1] 400 Syntax Error\r\n", b"[1] 401 Bad object or device ID\r\n"):
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "config", "get", "sync-time")
            self.assertEqual(sent, [b"[1] config get sync-time\r\n"])
            self.assertEqual(failure["reply_classification"], "recorded")
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "config", "get", "sync-time")
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_config_obget_streams_rows_and_finishes_on_303(self):
        with peer([[b"[1] 300-x=toolkit.hello\r\n[1] 303 test\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "config", "obget", "//TEST/254", "project.default")
        self.assertEqual(sent, [b"[1] config obget //TEST/254 project.default\r\n"])
        self.assertEqual(result["operation"], "config-obget")
        self.assertEqual(result["rows"], ["300-x=toolkit.hello", "303 test"])
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["durable_override_intended"])

    def test_config_obget_refuses_recovered_errors_text(self):
        for reply in (b"[1] 401 Bad object or device ID\r\n",
                      b"[1] 400 Syntax Error.\r\n"):
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "config", "obget", "//TEST/254", "key")
            self.assertEqual(sent, [b"[1] config obget //TEST/254 key\r\n"])
            self.assertEqual(failure["reply_classification"], "recorded")

    def test_config_obget_other_finish_fails_closed_as_unmodeled(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "config", "obget", "//TEST/254", "key")
        self.assertEqual(sent, [b"[1] config obget //TEST/254 key\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_config_obset_sends_optional_value_and_records_durable_override(self):
        cases = (
            ("FOO", b"[1] config obset //TEST/254 favorite FOO\r\n"),
            (None, b"[1] config obset //TEST/254 favorite\r\n"),
        )
        for value, wire in cases:
            with self.subTest(value=value), peer([[b"[1] 303 test\r\n"]]) as ((host, port), sent):
                arguments = ("config", "obset", "//TEST/254", "favorite")
                if value is not None:
                    arguments = arguments + (value,)
                result = self.cli(host, port, *arguments)
            self.assertEqual(sent, [wire])
            self.assertEqual(result["operation"], "config-obset")
            self.assertTrue(result["cgate_accepted"])
            self.assertTrue(result["durable_override_intended"])

    def test_config_obset_accepts_native_200_ok_completion(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "config", "obset", "cgate", "event-millis", "250")
        self.assertEqual(sent, [b"[1] config obset cgate event-millis 250\r\n"])
        self.assertTrue(result["cgate_accepted"])
        self.assertTrue(result["durable_override_intended"])
        self.assertEqual(result["response"], "200 OK.")

    def test_config_obset_single_token_value_is_enforced(self):
        process = subprocess.run(
            [sys.executable, "-m", "cbus_toolkit", "cgate",
             "--host", "127.0.0.1", "--port", "1",
             "config", "obset", "//TEST/254", "favorite", "TWO WORDS",
             "--host", "127.0.0.1"],
            capture_output=True, text=True, timeout=30)
        self.assertIn("error:", process.stderr)

    # -- label kfiget -----------------------------------------------------------

    def test_label_kfiget_reads_recovered_kfi_rows(self):
        rows = [b"[1] 300-kfi1 light 56\r\n", b"[1] 300 kfi8\r\n"]
        with peer([tuple(rows)]) as ((host, port), sent):
            result = self.cli(host, port, "label", "kfiget", "//TEST/254/56", 8)
        self.assertEqual(sent, [b"[1] label kfiget //TEST/254/56 8\r\n"])
        self.assertEqual(result["operation"], "label-kfiget")
        self.assertEqual(result["rows"], ["300-kfi1 light 56", "300 kfi8"])
        self.assertTrue(result["cgate_accepted"])
        self.assertEqual(result["argument_layout_confidence"], "low")

    def test_label_kfiget_rejects_invalid_group_before_connect(self):
        self.cli_argparse_failure("label", "kfiget", "//TEST/254/56", 300)

    def test_label_kfiget_non_kfi_rows_fail_closed(self):
        with peer([[b"[1] 300 hello world\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "label", "kfiget", "//TEST/254/56", 8)
        self.assertEqual(sent, [b"[1] label kfiget //TEST/254/56 8\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    # -- label kfiset -----------------------------------------------------------

    def test_label_kfiset_writes_eight_values_and_accepts_200_ok(self):
        with peer([[b"[1] 200 OK\r\n"]]) as ((host, port), sent):
            result = self.cli(
                host, port, "label", "kfiset", "//TEST/254/56", "5",
                "0", "1", "2", "3", "4", "5", "6", "7",
            )
        self.assertEqual(sent, [b"[1] label kfiset //TEST/254/56 5 0 1 2 3 4 5 6 7\r\n"])
        self.assertEqual(result["operation"], "label-kfiset")
        self.assertTrue(result["cgate_accepted"])
        self.assertEqual(result["response"], "200 OK")

    def test_label_kfiset_rejects_invalid_unit_or_values_before_connect(self):
        for arguments in (
            ("//TEST/254/56", "256", *["0"] * 8),
            ("//TEST/254/56", "5", "16", *["0"] * 7),
            ("//TEST/254/56", "5", *["0"] * 7),
        ):
            with self.subTest(arguments=arguments):
                self.cli_argparse_failure("label", "kfiset", *arguments)

    def test_label_kfiset_unrecorded_completion_fails_closed(self):
        with peer([[b"[1] 201 Created\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(
                host, port, "label", "kfiset", "//TEST/254/56", "5",
                "0", "1", "2", "3", "4", "5", "6", "7",
            )
        self.assertEqual(sent, [b"[1] label kfiset //TEST/254/56 5 0 1 2 3 4 5 6 7\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    # -- port probe / cniscan ---------------------------------------------------

    def test_port_probe_sends_recovered_text_and_accepts_230_ok(self):
        with peer([[b"[1] 230 ok\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "probe", "COM1")
        self.assertEqual(sent, [b"[1] port probe COM1\r\n"])
        self.assertEqual(result["operation"], "port-probe")
        self.assertTrue(result["cgate_accepted"])

    def test_port_probe_classifies_recorded_errors(self):
        cases = (
            ((b"[1] 431 port not stopped\r\n",), "recorded"),
            ((b"[1] 432 Port would not open\r\n",), "recorded"),
            ((b"[1] 408 No Catalog Available\r\n",), "recorded"),
            ((b"[1] 409 PC interface not detected\r\n",), "recorded"),
            ((b"[1] 200 ok\r\n",), "unmodeled"),
        )
        for reply_rows, classification in cases:
            with self.subTest(reply=reply_rows), peer([reply_rows]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "port", "probe", "COM1")
            self.assertEqual(sent, [b"[1] port probe COM1\r\n"])
            self.assertEqual(failure["cgate_accepted"], False)
            self.assertEqual(failure["reply_classification"], classification)

    def test_port_probe_accepts_native_probe_succeeded_text(self):
        for text in (
            b"230 Probe succeeded: C-Bus network detected (PCIserial=12345678 1234 )",
            b"230 Probe succeeded: C-Bus network detected (PCIserial=)",
        ):
            with self.subTest(text=text), peer([[b"[1] " + text + b"\r\n"]]) as ((host, port), sent):
                result = self.cli(host, port, "port", "probe", "socket", "127.0.0.1:10001")
            self.assertEqual(sent, [b"[1] port probe socket 127.0.0.1:10001\r\n"])
            self.assertTrue(result["cgate_accepted"])
            self.assertEqual(result["response"], "230 " + text[4:].decode())

    def test_port_probe_accepts_native_two_token_form(self):
        cases = (
            ("serial", "COM1"),
            ("socket", "127.0.0.1:10001"),
            ("cni", "127.0.0.1:10001"),
            ("wiser", "127.0.0.1:10001"),
            ("etherlite", "127.0.0.1:0"),
        )
        for port_type, address in cases:
            wire = f"[1] port probe {port_type} {address}\r\n".encode()
            with self.subTest(port_type=port_type), peer(
                    [[b"[1] 230 ok\r\n"]]) as ((host, port), sent):
                result = self.cli(host, port, "port", "probe", port_type, address)
            self.assertEqual(sent, [wire])
            self.assertEqual(result["operation"], "port-probe")
            self.assertEqual(result["command"], f"port probe {port_type} {address}")
            self.assertTrue(result["cgate_accepted"])

    def test_port_probe_native_two_token_form_classifies_recorded_errors(self):
        for code in (b"431 port not stopped", b"432 Port would not open",
                     b"408 No Catalog Available", b"409 PC interface not detected"):
            reply = (f"[1] {code.decode()}\r\n".encode(),)
            with self.subTest(reply=code), peer([reply]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "port", "probe", "socket", "127.0.0.1:1")
            self.assertEqual(sent, [b"[1] port probe socket 127.0.0.1:1\r\n"])
            self.assertEqual(failure["cgate_accepted"], False)
            self.assertEqual(failure["reply_classification"], "recorded")

    def test_port_probe_rejects_more_than_two_tokens(self):
        self.cli_argparse_failure("port", "probe", "socket", "127.0.0.1:1", "extra")

    def test_port_cniscan_streams_129_rows_and_finishes_on_130(self):
        row = b"[1] 129-ip-address=10.176.60.34 status=available port=0 type=CNIAC\r\n"
        with peer([[row, b"[1] 130 complete\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "cniscan", "COM2")
        self.assertEqual(sent, [b"[1] port cniscan COM2\r\n"])
        self.assertEqual(result["operation"], "port-cniscan")
        self.assertEqual(result["rows"], [
            "129-ip-address=10.176.60.34 status=available port=0 type=CNIAC",
            "130 complete",
        ])
        self.assertTrue(result["cgate_accepted"])

    def test_port_cniscan_appends_the_recovered_fast_variant(self):
        with peer([[b"[1] 130 complete\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "cniscan", "COM2", "--fast")
        self.assertEqual(sent, [b"[1] port cniscan COM2 fast\r\n"])
        self.assertTrue(result["cgate_accepted"])

    def test_port_cniscan_other_finish_fails_closed(self):
        with peer([[b"[1] 200 ok\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "port", "cniscan", "COM2")
        self.assertEqual(sent, [b"[1] port cniscan COM2\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_port_cniscan_unrecorded_rows_fail_closed(self):
        for row in (b"[1] 129-10\r\n", b"[1] 300-10 status=available port=0 type=CNI\r\n"):
            with self.subTest(row=row), peer([[row, b"[1] 130 complete\r\n"]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "port", "cniscan", "COM2")
            self.assertEqual(sent, [b"[1] port cniscan COM2\r\n"])
            self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_port_cniscan_without_range_uses_native_optional_argument(self):
        with peer([[b"[1] 130 no CNIs found\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "cniscan")
        self.assertEqual(sent, [b"[1] port cniscan\r\n"])
        self.assertEqual(result["operation"], "port-cniscan")
        self.assertTrue(result["cgate_accepted"])

    def test_port_cniscan2_streams_rows_and_appends_fast(self):
        with peer([[b"[1] 129-ip-address=192.0.2.10 status=available port=10001 type=CNI2\r\n",
                    b"[1] 130 no CNIs found\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "cniscan2",
                              "192.0.2.1", "192.0.2.255", "--fast")
        self.assertEqual(sent, [b"[1] port cniscan2 192.0.2.1 192.0.2.255 fast\r\n"])
        self.assertEqual(result["operation"], "port-cniscan2")
        self.assertTrue(result["cgate_accepted"])
        self.assertTrue(any(row.startswith("129-") for row in result["rows"]))

    def test_port_cniscan2_other_finish_fails_closed(self):
        with peer([[b"[1] 200 ok\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "port", "cniscan2", "192.0.2.1")
        self.assertEqual(sent, [b"[1] port cniscan2 192.0.2.1\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_port_cniscan2_unrecorded_rows_fail_closed(self):
        row = b"[1] 129-ip-address=192.0.2.10 status=available\r\n"
        with peer([[row, b"[1] 130 complete\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "port", "cniscan2", "192.0.2.1")
        self.assertEqual(sent, [b"[1] port cniscan2 192.0.2.1\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_port_iflist_streams_127_rows_and_final_payload(self):
        with peer([[b"[1] 127-address=10.0.0.2 interface=eth0\r\n",
                    b"[1] 127 address=10.0.0.3 interface=eth1\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "iflist")
        self.assertEqual(sent, [b"[1] port iflist\r\n"])
        self.assertEqual(result["operation"], "port-iflist")
        self.assertEqual(result["rows"], [
            "127-address=10.0.0.2 interface=eth0",
            "127 address=10.0.0.3 interface=eth1",
        ])
        self.assertFalse(result["no_interfaces"])
        self.assertTrue(result["cgate_accepted"])

    def test_port_iflist_no_interfaces_is_recorded_completion(self):
        with peer([[b"[1] 128 no interfaces found\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "iflist")
        self.assertEqual(sent, [b"[1] port iflist\r\n"])
        self.assertEqual(result["rows"], [])
        self.assertTrue(result["no_interfaces"])
        self.assertTrue(result["cgate_accepted"])

    def test_port_iflist_unmodeled_finish_fails_closed(self):
        with peer([[b"[1] 200 ok\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "port", "iflist")
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_port_refresh_classifies_native_not_applicable_reply(self):
        reply = b"[1] 408 Operation failed: This command is not applicable.  The list of ports is automatically updated.\r\n"
        with peer([[reply]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "port", "refresh")
        self.assertEqual(sent, [b"[1] port refresh\r\n"])
        self.assertFalse(failure["cgate_accepted"])
        self.assertEqual(failure["reply_classification"], "recorded")
        self.assertIn("automatically updated", failure["response"])

    def test_port_refresh_unmodeled_reply_fails_closed(self):
        with peer([[b"[1] 200 ok\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "port", "refresh")
        self.assertEqual(sent, [b"[1] port refresh\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    # -- send literal -----------------------------------------------------------

    def test_send_cal_identify_completes_on_response_row(self):
        with peer([[b"[1] 524-//TEST/254: Command send error\r\n",
                    b"[1] 300 Response=\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "send", "254", "0021")
        self.assertEqual(sent, [b"[1] send 254 0021\r\n"])
        self.assertEqual(result["operation"], "send-cal-identify")
        self.assertTrue(result["cgate_accepted"])
        self.assertEqual(result["response"], "300 Response=")
        self.assertTrue(any(row.startswith("524-") for row in result["rows"]))

    def test_send_cal_identify_unmodeled_reply_fails_closed(self):
        with peer([[b"[1] 200 ok\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "send", "254", "0021")
        self.assertEqual(sent, [b"[1] send 254 0021\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_send_cal_identify_requires_exact_two_tokens(self):
        self.cli_argparse_failure("send", "254")

    # -- unit get-parameter -----------------------------------------------------

    def test_unit_get_parameter_reads_recovered_parameters(self):
        cases = (("NetVoltage", b"300 NetVoltage=235"),)
        for parameter, body in cases:
            with self.subTest(parameter=parameter), peer(
                    [[b"[1] " + body + b"\r\n"]]) as ((host, port), sent):
                result = self.cli(host, port, "unit-get", "//TEST/254/p/22", parameter)
            self.assertEqual(sent, [b"[1] GET //TEST/254/p/22 " + parameter.encode() + b"\r\n"])
            self.assertEqual(result["operation"], "unit-get")
            self.assertEqual(result["parameter"], parameter)
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["value_readback_verified"])

    def test_unit_get_parameter_dcpversion_requires_recovered_fragment(self):
        reply_rows = {
            b"[1] 300 dcpversion=2.3.45\r\n": None,
            b"[1] 300 mixed=1.0\r\n": "unmodeled",
        }
        for body, classification in reply_rows.items():
            with self.subTest(body=body), peer([[body]]) as ((host, port), sent):
                if classification is None:
                    self.cli(host, port, "unit-get", "//TEST/254/p/22", "DCPVersion")
                else:
                    failure = self.cli_failure(host, port, "unit-get",
                                               "//TEST/254/p/22", "DCPVersion")
                    self.assertEqual(failure["reply_classification"], classification)

    def test_unit_get_parameter_reads_the_full_recovered_family(self):
        for parameter in ("DSIChannelStatus", "DSIUnitStatus", "Current", "OpStats",
                          "ChannelMode", "ControlMode", "ErrorState",
                          "DCPPanic1InputActive", "DCPPanic2InputActive",
                          "DCPPanic3InputActive", "DCPBackupGenActive",
                          "DCPHalogenCleanupActive", "RawValue"):
            with self.subTest(parameter=parameter), peer(
                    [[b"[1] 300 x=y\r\n"]]) as ((host, port), sent):
                self.cli(host, port, "unit-get", "//TEST/254/p/22", parameter)
            self.assertEqual(sent, [b"[1] GET //TEST/254/p/22 " + parameter.encode() + b"\r\n"])

    def test_unit_get_parameter_unknown_parameter_is_argparse_error(self):
        self.cli_argparse_failure("unit-get", "//TEST/254/p/22", "Voltage")

    def test_unit_get_parameter_requires_recorded_value_assignment(self):
        for parameter in ("DSIChannelStatus", "DSIUnitStatus", "Current", "OpStats",
                          "ChannelMode", "ControlMode", "ErrorState", "RawValue"):
            with self.subTest(parameter=parameter), peer(
                    [[b"[1] 300 just-text\r\n"]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "unit-get",
                                           "//TEST/254/p/22", parameter)
            self.assertEqual(sent, [b"[1] GET //TEST/254/p/22 " + parameter.encode() + b"\r\n"])
            self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_unit_get_parameter_text_errors_classify(self):
        with peer([[b"[1] 420 Parameter RawValue not found\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "unit-get",
                                       "//TEST/254/p/22", "RawValue")
        self.assertEqual(sent, [b"[1] GET //TEST/254/p/22 RawValue\r\n"])
        self.assertEqual(failure["reply_classification"], "recorded")

    # -- unit do ----------------------------------------------------------------

    def test_unit_do_readrawvalues_accepts_202_done(self):
        with peer([[b"[1] 202 Done\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "unit-do", "//TEST/254/p/22", "readrawvalues")
        self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 readrawvalues\r\n"])
        self.assertEqual(result["operation"], "unit-do-readrawvalues")
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["automatic_replay"])

    def test_unit_do_readrawvalues_accepts_native_done_object_text(self):
        with peer([[b"[1] 202 Done: //TEST/254/p/22\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "unit-do", "//TEST/254/p/22", "readrawvalues")
        self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 readrawvalues\r\n"])
        self.assertTrue(result["cgate_accepted"])
        self.assertEqual(result["response"], "202 Done: //TEST/254/p/22")

    def test_unit_reset_hardware_accepts_native_done_object_text(self):
        with peer([[b"[1] 202 Done: //TEST/254/p/22\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "unit-reset-hardware", "//TEST/254/p/22", "--request")
        self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 ResetHardware\r\n"])
        self.assertTrue(result["cgate_accepted"])
        self.assertEqual(result["response"], "202 Done: //TEST/254/p/22")

    def test_unit_do_psync_and_qsync_use_the_recovered_do_classes(self):
        for operation, native in (("psync", "Psync"), ("qsync", "qsync"),
                                  ("recall-op-stats", "RecallOpStats"),
                                  ("reset-op-stats", "ResetOpStats")):
            with self.subTest(operation=operation), \
                    peer([[b"[1] 202 Done\r\n"]]) as ((host, port), sent):
                result = self.cli(host, port, "unit-do", "//TEST/254/p/22", operation)
            self.assertEqual(sent, [f"[1] DO //TEST/254/p/22 {native}\r\n".encode()])
            self.assertEqual(result["operation"], f"unit-do-{operation}")
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["device_effects_verified"])
            self.assertFalse(result["automatic_replay"])

    def test_unit_do_op_stats_classifies_the_recorded_text_errors(self):
        for operation, native in (("recall-op-stats", "RecallOpStats"),
                                  ("reset-op-stats", "ResetOpStats")):
            for reply in (b"[1] 401 Bad object\r\n", b"[1] 420 Access denied\r\n",
                          b"[1] 408 No Catalog Available\r\n"):
                with self.subTest(operation=operation, reply=reply), \
                        peer([[reply]]) as ((host, port), sent):
                    failure = self.cli_failure(host, port, "unit-do",
                                               "//TEST/254/p/22", operation)
                self.assertEqual(sent, [f"[1] DO //TEST/254/p/22 {native}\r\n".encode()])
                self.assertEqual(failure["reply_classification"], "recorded")

    def test_unit_do_psync_classifies_the_recorded_text_errors(self):
        for reply in (b"[1] 401 Bad object\r\n", b"[1] 420 Access denied\r\n",
                      b"[1] 408 No Catalog Available\r\n"):
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "unit-do",
                                           "//TEST/254/p/22", "psync")
            self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 Psync\r\n"])
            self.assertEqual(failure["reply_classification"], "recorded")

    def test_unit_do_qsync_classifies_the_recorded_refusal_codes(self):
        for reply in (b"[1] 401 Bad object\r\n", b"[1] 408 Operation failed\r\n",
                      b"[1] 420 Access denied\r\n"):
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "unit-do",
                                           "//TEST/254/p/22", "qsync")
            self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 qsync\r\n"])
            self.assertEqual(failure["reply_classification"], "recorded")

    def test_unit_do_unmodeled_fails_closed(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "unit-do", "//TEST/254/p/22", "readrawvalues")
        self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 readrawvalues\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_unit_do_unknown_operation_is_argparse_error(self):
        self.cli_argparse_failure("unit-do", "//TEST/254/p/22", "ResetHardware")

    # -- unit reset-hardware ----------------------------------------------------

    def test_unit_reset_hardware_default_only_plans_without_connecting(self):
        result = self.cli("127.0.0.1", 65534, "unit-reset-hardware", "//TEST/254/p/22")
        self.assertEqual(result["operation"], "unit-reset-hardware")
        self.assertEqual(result["planned_command"], "DO //TEST/254/p/22 ResetHardware")
        self.assertFalse(result["request_sent"])

    def test_unit_reset_hardware_request_sends_once_and_never_replays(self):
        with peer([[b"[1] 202 Done\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "unit-reset-hardware", "//TEST/254/p/22", "--request")
        self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 ResetHardware\r\n"])
        self.assertEqual(result["operation"], "unit-reset-hardware")
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["automatic_replay"])

    def test_unit_reset_hardware_recorded_errors_fail_closed(self):
        for reply in (b"[1] 401 Bad object\r\n", b"[1] 420 Access denied\r\n",
                      b"[1] 408 No Catalog Available\r\n"):
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "unit-reset-hardware",
                                           "//TEST/254/p/22", "--request")
            self.assertEqual(sent, [b"[1] DO //TEST/254/p/22 ResetHardware\r\n"])
            self.assertEqual(failure["reply_classification"], "recorded")

    # -- id ----------------------------------------------------------------------

    def test_id_reads_exactly_one_typed_or_version_row(self):
        for attribute, body in (("type", b"type=5055EDL"), ("version", b"version=2.7.00")):
            with self.subTest(attribute=attribute), peer(
                    [[b"[1] 300 " + body + b"\r\n"]]) as ((host, port), sent):
                result = self.cli(host, port, "id", "//TEST/254/p/22", attribute)
            self.assertEqual(sent, [b"[1] ID //TEST/254/p/22 " + attribute.encode() + b"\r\n"])
            self.assertEqual(result["operation"], "unit-id")
            self.assertEqual(result["attribute"], attribute)
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["device_effects_verified"])

    def test_id_accepts_native_network_unit_row(self):
        for attribute, value, body in (
            ("type", "KEYE1", b"300 p/254/20 type=KEYE1"),
            ("version", "2.5.00", b"300 p/254/20 version=2.5.00"),
        ):
            with self.subTest(attribute=attribute), peer([[b"[1] " + body + b"\r\n"]]) as ((host, port), sent):
                result = self.cli(host, port, "id", "//TEST/254/p/20", attribute)
            self.assertEqual(sent, [b"[1] ID //TEST/254/p/20 " + attribute.encode() + b"\r\n"])
            self.assertEqual(result["attribute"], attribute)
            self.assertEqual(result["value"], value)
            self.assertTrue(result["cgate_accepted"])

    def test_id_classifies_the_recovered_error_statuses(self):
        cases = (
            b"[1] 827 C-Bus Send Error\r\n",
            b"[1] 821 Unit unavailable\r\n",
        )
        for reply in cases:
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "id", "//TEST/254/p/22", "type")
            self.assertEqual(sent, [b"[1] ID //TEST/254/p/22 type\r\n"])
            # The transport surfaces 7xx/8xx rows as statusless; the receipt
            # uses the class's recorded fallthrough instead of the code.
            self.assertEqual(failure["reply_classification"], "statusless_row")
            self.assertIn("Could not read unit ID", json.dumps(failure))
        with peer([[b"[1] 401 Bad object or device ID\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "id", "//TEST/254/p/22", "type")
        self.assertEqual(sent, [b"[1] ID //TEST/254/p/22 type\r\n"])
        self.assertEqual(failure["reply_classification"], "recorded")
        with peer([[b"[1] 300 unexpected\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "id", "//TEST/254/p/22", "type")
        self.assertEqual(sent, [b"[1] ID //TEST/254/p/22 type\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_id_fallthrough_uses_the_recovered_message(self):
        with peer([[b"[1] 999 garbage\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "id", "//TEST/254/p/22", "type")
        self.assertEqual(sent, [b"[1] ID //TEST/254/p/22 type\r\n"])
        self.assertEqual(failure["reply_classification"], "statusless_row")
        self.assertIn("Could not read unit ID", json.dumps(failure))


class ShutdownTests(ToolkitCommandFamilyTests):
    """Toolkit's recovered Shutdown/ShutdownConfirm reply checks (#173)."""

    def test_shutdown_accepts_recorded_600_and_never_auto_confirms(self):
        with peer([[b"[1] 600 Critical operation. Type CONFIRM to continue.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "shutdown")
        self.assertEqual(sent, [b"[1] shutdown\r\n"])
        self.assertEqual(result["operation"], "shutdown")
        self.assertTrue(result["cgate_accepted"])
        self.assertTrue(result["shutdown_pending"])
        self.assertFalse(result["shutdown_confirmed"])
        self.assertEqual(result["response"], "600 Critical operation. Type CONFIRM to continue.")

    def test_confirm_accepts_recorded_206_and_classifies_unpaired_408(self):
        with peer([[b"[1] 206 Shutdown confirmed.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "confirm")
        self.assertEqual(sent, [b"[1] confirm\r\n"])
        self.assertEqual(result["operation"], "shutdown-confirm")
        self.assertTrue(result["shutdown_confirmed"])
        self.assertFalse(result["process_shutdown_verified"])
        with peer([[b"[1] 408 No operation awaiting confirmation\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "confirm")
        self.assertEqual(sent, [b"[1] confirm\r\n"])
        self.assertEqual(failure["reply_classification"], "recorded")

    def test_shutdown_and_confirm_unrecorded_replies_fail_closed(self):
        for command, argument in (("shutdown", ()), ("confirm", ())):
            with self.subTest(command=command), peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, command, *argument)
            self.assertEqual(sent, [b"[1] " + command.encode() + b"\r\n"])
            self.assertEqual(failure["reply_classification"], "unmodeled")


class SessionIdTests(ToolkitCommandFamilyTests):
    """Toolkit's recovered SESSION_ID query/all/tag reply checks (#173)."""

    def test_session_id_query_and_all_accept_recorded_300_rows(self):
        cases = (
            ((), b"[1] 300 sessionID=cmd3\r\n", b"[1] session_id\r\n", "session-id"),
            (("--all",), b"[1] 300-sessionID=cmd1 origin=internal from=20260925-211912 tag=Console\r\n[1] 300 sessionID=cmd3 origin=/127.0.0.1:51156 from=20261219-040355\r\n", b"[1] session_id all\r\n", "session-id-all"),
        )
        for arguments, reply, wire, operation in cases:
            with self.subTest(arguments=arguments), peer([[reply]]) as ((host, port), sent):
                result = self.cli(host, port, "session-id", *arguments)
            self.assertEqual(sent, [wire])
            self.assertEqual(result["operation"], operation)
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["device_effects_verified"])

    def test_session_id_tag_sends_tag_with_spaces_and_accepts_200_ok(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "session-id", "--tag", "C-Bus Toolkit test")
        self.assertEqual(sent, [b"[1] session_id tag C-Bus Toolkit test\r\n"])
        self.assertEqual(result["operation"], "session-id-tag")
        self.assertTrue(result["cgate_accepted"])

    def test_session_id_unrecorded_replies_fail_closed(self):
        cases = (
            ((), b"[1] 300 no session field\r\n", "session-id"),
            (("--all",), b"[1] 200 OK.\r\n", "session-id-all"),
            (("--tag", "toolkit"), b"[1] 300 sessionID=cmd3\r\n", "session-id-tag"),
        )
        for arguments, reply, operation in cases:
            with self.subTest(arguments=arguments), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "session-id", *arguments)
            self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_session_id_rejects_bad_tag_before_connecting(self):
        self.cli_argparse_failure("session-id", "--tag", "bad\nNOOP")
        self.cli_argparse_failure("session-id", "--tag", "")


class StartBackgroundJobTests(ToolkitCommandFamilyTests):
    """Toolkit's recovered StartBackgroundJob reply check (#172)."""

    def test_start_background_job_accepts_recorded_200_ok(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "start-background-job", "XmlToSqlTransformJob")
        self.assertEqual(sent, [b"[1] START_BACKGROUND_JOB XmlToSqlTransformJob\r\n"])
        self.assertEqual(result["operation"], "start-background-job")
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["automatic_replay"])

    def test_start_background_job_classifies_recorded_refusals(self):
        cases = (
            (b"[1] 408 Operation failed\r\n", "408"),
            (b"[1] 420 Access denied\r\n", "420"),
            (b"[1] 400 Syntax Error: Invalid parameter : The background job is not defined.\r\n", "400"),
        )
        for reply, code in cases:
            with self.subTest(code=code), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "start-background-job", "Nope")
            self.assertEqual(sent, [b"[1] START_BACKGROUND_JOB Nope\r\n"])
            self.assertFalse(failure["cgate_accepted"])
            self.assertEqual(failure["reply_classification"], "recorded")

    def test_start_background_job_unrecorded_finish_fails_closed(self):
        for reply in (b"[1] 200 Accepted\r\n", b"[1] 201 Created\r\n"):
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "start-background-job", "XmlToSqlTransformJob")
            self.assertEqual(sent, [b"[1] START_BACKGROUND_JOB XmlToSqlTransformJob\r\n"])
            self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_start_background_job_rejects_control_tokens_before_connecting(self):
        self.cli_argparse_failure("start-background-job", "bad\nNOOP")


if __name__ == "__main__":
    unittest.main()


class TransformMigrateSqlTests(ToolkitCommandFamilyTests):
    """Toolkit's recovered TRANSFORM MIGRATE_SQL lifecycle (#160, #162)."""

    def test_transform_migrate_sql_streams_199_rows_and_finishes_on_200(self):
        with peer([[b"[1] 199-Before: DBVersions match\r\n",
                    b"[1] 199-After: Transform from 2.2 to 2.3\r\n",
                    b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "project", "transform-migrate-sql", "SERVER")
        self.assertEqual(sent, [b"[1] TRANSFORM MIGRATE_SQL SERVER\r\n"])
        self.assertEqual(result["operation"], "transform-migrate-sql")
        self.assertEqual(result["status"], 200)
        self.assertFalse(result["native_upgrade_flow_detected"])
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["automatic_replay"])

    def test_transform_migrate_sql_marks_the_recovered_upgrade_trigger(self):
        with peer([[b"[1] 200 OK dbversion=2.3\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "project", "transform-migrate-sql", "SERVER")
        self.assertEqual(result["native_upgrade_flow_detected"], True)

    def test_transform_migrate_sql_refuses_the_recorded_error_set(self):
        cases = (
            (b"[1] 408 Modification refused: Src filename does not exist\r\n", "408"),
            (b"[1] 420 Access denied\r\n", "Access denied"),
            (b"[1] 460 Validation status: field 2 to be filled\r\n", "to be filled"),
        )
        for reply, fragment in cases:
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "project", "transform-migrate-sql", "SERVER")
            self.assertEqual(sent, [b"[1] TRANSFORM MIGRATE_SQL SERVER\r\n"])
            self.assertEqual(failure["reply_classification"], "recorded")
            self.assertIn(fragment, json.dumps(failure))

    def test_transform_migrate_sql_lone_199_completion_fails_closed(self):
        with peer([[b"[1] 199-Before: DBVersions match\r\n",
                    b"[1] 199 Transform from 2.2 to 2.3\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "project", "transform-migrate-sql", "SERVER")
        self.assertEqual(sent, [b"[1] TRANSFORM MIGRATE_SQL SERVER\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_transform_migrate_sql_rejects_unrecorded_rows_and_final_text(self):
        cases = (
            (b"[1] 300-unrecorded\r\n[1] 200 OK.\r\n", b"300-unrecorded"),
            (b"[1] 199-unknown row\r\n[1] 200 OK.\r\n", b"199-unknown row"),
            (b"[1] 200 Maybe\r\n", b"200 Maybe"),
        )
        for wire, detail in cases:
            with self.subTest(wire=wire), peer([[wire]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "project", "transform-migrate-sql", "SERVER")
            self.assertEqual(sent, [b"[1] TRANSFORM MIGRATE_SQL SERVER\r\n"])
            self.assertEqual(failure["reply_classification"], "unmodeled")
            self.assertIn(detail.decode(), json.dumps(failure))

    def test_transform_migrate_sql_name_length_is_verified_before_sending(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "project", "transform-migrate-sql", "WAYTOLONG")
        self.assertEqual(sent, [])


class PortListTests(ToolkitCommandFamilyTests):
    """Toolkit's recovered `port list` family (#161 PortList, #165)."""

    def test_port_list_streams_rows_and_finishes_on_125(self):
        with peer([[b"[1] 125-COM1 availability=yes light=L1\r\n",
                    b"[1] 125-TCP Server\r\n",
                    b"[1] 125 \r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "port", "list")
        self.assertEqual(sent, [b"[1] port list\r\n"])
        self.assertEqual(result["operation"], "port-list")
        self.assertEqual(result["rows"], ["125-COM1 availability=yes light=L1",
                                          "125-TCP Server"])
        self.assertFalse(result["no_ports"])
        self.assertTrue(result["cgate_accepted"])

    def test_port_list_includes_final_125_row_payload(self):
        cases = (
            ([b"[1] 125 port=ttyS0 status=available\r\n"],
             ["125 port=ttyS0 status=available"], []),
            ([b"[1] 125-port=ttyS0 status=inuse\r\n",
              b"[1] 125 port=ttyS1 status=available\r\n"],
             ["125-port=ttyS0 status=inuse",
              "125 port=ttyS1 status=available"], []),
        )
        for reply, expected_rows, _ in cases:
            with self.subTest(reply=reply), peer([tuple(reply)]) as ((host, port), sent):
                result = self.cli(host, port, "port", "list")
            self.assertEqual(sent, [b"[1] port list\r\n"])
            self.assertEqual(result["rows"], expected_rows)
            self.assertFalse(result["no_ports"])
            self.assertTrue(result["cgate_accepted"])

    def test_port_list_no_ports_is_a_recorded_completion_with_an_empty_list(self):
        cases = (
            (b"[1] 125  no ports\r\n",),
            (b"[1] 126  no ports found\r\n",),
        )
        for reply in cases:
            with self.subTest(reply=reply), peer([[*reply]]) as ((host, port), sent):
                result = self.cli(host, port, "port", "list")
                self.assertEqual(result["no_ports"], True)
                self.assertTrue(result["cgate_accepted"])

    def test_port_list_unmodeled_finish_fails_closed(self):
        with peer([[b"[1] 200 ok\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "port", "list")
        self.assertEqual(failure["reply_classification"], "unmodeled")


class NetworkProjectIdentityTests(ToolkitCommandFamilyTests):
    """Toolkit's recovered NET PROJECT_IDENTIFY / SET_PROJECT_IDENTIFY families (#166)."""

    def test_network_project_identify_sends_native_text_and_returns_receipt(self):
        with peer([[b"[1] 305 Project=TEST UnitCount=2\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "network", "project-identify",
                              "cni@127.0.0.1:10001")
        self.assertEqual(sent, [b"[1] NET PROJECT_IDENTIFY cni@127.0.0.1:10001\r\n"])
        self.assertEqual(result["operation"], "net-project-identify")
        self.assertEqual(result["command"], "NET PROJECT_IDENTIFY cni@127.0.0.1:10001")
        self.assertEqual(result["project"], "TEST")
        self.assertEqual(result["unit_count"], 2)
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["automatic_replay"])

    def test_network_project_identify_accepts_absent_project_marker(self):
        with peer([[b"[1] 305 Project=null UnitCount=0\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "network", "project-identify",
                              "cni@127.0.0.1:10001")
        self.assertEqual(sent, [b"[1] NET PROJECT_IDENTIFY cni@127.0.0.1:10001\r\n"])
        self.assertIsNone(result["project"])
        self.assertEqual(result["unit_count"], 0)
        self.assertTrue(result["cgate_accepted"])

    def test_network_project_identify_unmodeled_finish_fails_closed(self):
        with peer([[b"[1] 302 interface=cni@127.0.0.1:10001 project=TEST\r\n"]]) as (
                (host, port), sent):
            failure = self.cli_failure(host, port, "network", "project-identify",
                                       "cni@127.0.0.1:10001")
        self.assertEqual(sent, [b"[1] NET PROJECT_IDENTIFY cni@127.0.0.1:10001\r\n"])
        self.assertEqual(failure["reply_classification"], "unmodeled")
        self.assertFalse(failure["cgate_accepted"])

    def test_network_project_identify_server_error_fails_closed(self):
        with peer([[b"[1] 408 Operation failed: bad interface specification\r\n"]]) as (
                (host, port), sent):
            failure = self.cli_failure(host, port, "network", "project-identify",
                                       "cni@")
        self.assertEqual(sent, [b"[1] NET PROJECT_IDENTIFY cni@\r\n"])
        self.assertFalse(failure["cgate_accepted"])
        self.assertEqual(failure["reply_classification"], "unrecorded")

    def test_network_set_project_identity_accepts_200_ok(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "network", "set-project",
                              "//TEST/254", "TEST")
        self.assertEqual(sent, [b"[1] NET SET_PROJECT_IDENTIFY //TEST/254 TEST\r\n"])
        self.assertEqual(result["operation"], "net-set-project-identify")
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["persistence_verified"])
        self.assertFalse(result["automatic_replay"])

    def test_network_set_project_identity_classifies_recorded_408(self):
        with peer([[b"[1] 408 Operation failed: Can't find unit to set project name in\r\n"]]) as (
                (host, port), sent):
            failure = self.cli_failure(host, port, "network", "set-project",
                                       "//TEST/254", "TEST")
        self.assertEqual(sent, [b"[1] NET SET_PROJECT_IDENTIFY //TEST/254 TEST\r\n"])
        self.assertFalse(failure["cgate_accepted"])
        self.assertEqual(failure["reply_classification"], "recorded")

    def test_network_set_project_identity_unmodeled_finish_fails_closed(self):
        for reply in (b"[1] 200 unexpected\r\n", b"[1] 200 NOT OK\r\n"):
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "network", "set-project",
                                           "//TEST/254", "TEST")
            self.assertEqual(sent, [b"[1] NET SET_PROJECT_IDENTIFY //TEST/254 TEST\r\n"])
            self.assertEqual(failure["reply_classification"], "unmodeled")


class NetworkCommissioningReplyTests(ToolkitCommandFamilyTests):
    """Toolkit's recovered NET SYNC/SYNCNEW/PINGU/CHECKUNIT/UNRAVEL checks (#166)."""

    def test_network_sync_streams_recorded_rows_and_returns_receipt(self):
        with peer([[b"[1] 120-Net Sync: started at Mon Sep 14 12:53:57 UTC 2026\r\n"
                    b"[1] 120-Net Sync: MMI units at: 4, 16\r\n"
                    b"[1] 120-Net Sync: Unit count: 2\r\n"
                    b"[1] 120-Net Sync: Unit error count: 1\r\n"
                    b"[1] 120-Net Sync: Units at: 4, 16\r\n"
                    b"[1] 120-Net Sync: Unit errors at: 255\r\n"
                    b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            result = self.cli(host, port, "network", "sync", "//TEST/254", "--fast")
        self.assertEqual(sent, [b"[1] NET SYNC //TEST/254 fast\r\n"])
        self.assertEqual(result["operation"], "net-sync")
        self.assertEqual(result["command"], "NET SYNC //TEST/254 fast")
        self.assertEqual(result["response"], "200 OK.")
        self.assertFalse(result["duplicate_reported"])
        self.assertEqual(result["rows"][-1], "200 OK.")
        self.assertTrue(result["cgate_accepted"])
        self.assertFalse(result["device_effects_verified"])
        self.assertFalse(result["automatic_replay"])
        self.assertTrue(result["sent"])

    def test_network_sync_unmodeled_or_refused_finish_fails_closed(self):
        cases = (
            (b"[1] 200 OK.\r\n", "unmodeled"),
            (b"[1] 408 Operation failed: sync failed\r\n", "unrecorded"),
        )
        for reply, classification in cases:
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "network", "sync",
                                           "//TEST/254", "--fast")
            self.assertEqual(sent, [b"[1] NET SYNC //TEST/254 fast\r\n"])
            self.assertEqual(failure["reply_classification"], classification)
            self.assertFalse(failure["cgate_accepted"])
            self.assertFalse(failure["automatic_replay"])
            self.assertTrue(failure["sent"])

    def test_network_syncnew_accepts_recorded_303_finishes(self):
        cases = (
            (("--unit", "4"),
             b"[1] 303 New Unit Found: address=4 type=KEYE1 version=2.5.00 "
             b"serial=101136.1558\r\n",
             b"[1] NET SYNCNEW //TEST/254 4\r\n"),
            ((), b"[1] 303 Duplicate Units Found: address=7\r\n",
             b"[1] NET SYNCNEW //TEST/254\r\n"),
        )
        for extra, reply, wire in cases:
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                result = self.cli(host, port, "network", "sync-new",
                                  "//TEST/254", *extra)
            self.assertEqual(sent, [wire])
            self.assertEqual(result["operation"], "net-syncnew")
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["device_effects_verified"])
            self.assertFalse(result["automatic_replay"])

    def test_network_syncnew_classifies_recorded_408_dispositions(self):
        for fragment, disposition in (
            ("No new units found", "finish"),
            ("Unit at given address not found", "finish"),
            ("Unit already in model", "finish"),
            ("Duplicate units at address 7", "raise"),
            ("Installation MMI failure:incomplete address coverage", "raise"),
        ):
            reply = ("[1] 408 Operation failed: " + fragment + "\r\n").encode()
            with self.subTest(fragment=fragment), peer([[reply]]) as (
                    (host, port), sent):
                failure = self.cli_failure(host, port, "network", "sync-new",
                                           "//TEST/254", "--unit", "4")
            self.assertEqual(sent, [b"[1] NET SYNCNEW //TEST/254 4\r\n"])
            self.assertFalse(failure["cgate_accepted"])
            self.assertEqual(failure["reply_classification"], "recorded")
            self.assertEqual(failure["toolkit_reply_disposition"], disposition)
            self.assertFalse(failure["automatic_replay"])

    def test_network_syncnew_unmodeled_finish_fails_closed(self):
        with peer([[b"[1] 200 OK.\r\n"]]) as ((host, port), sent):
            failure = self.cli_failure(host, port, "network", "sync-new",
                                       "//TEST/254")
        self.assertEqual(sent, [b"[1] NET SYNCNEW //TEST/254\r\n"])
        self.assertFalse(failure["cgate_accepted"])
        self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_network_pingu_accepts_exact_units_reply_and_empty_list(self):
        cases = (
            (b"[1] 302-Units=4, 16\r\n[1] 200 OK.\r\n", [4, 16]),
            (b"[1] 302-Units=\r\n[1] 200 OK.\r\n", []),
        )
        for reply, addresses in cases:
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                result = self.cli(host, port, "network", "discover", "//TEST/254")
            self.assertEqual(sent, [b"[1] NET PINGU //TEST/254\r\n"])
            self.assertEqual(result["operation"], "net-pingu")
            self.assertEqual(result["addresses"], addresses)
            self.assertEqual(result["response"], "200 OK.")
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["automatic_replay"])

    def test_network_pingu_malformed_or_unmodeled_reply_fails_closed(self):
        replies = (
            b"[1] 302-Units=16, 4\r\n[1] 200 OK.\r\n",
            b"[1] 302-Units=4, 4\r\n[1] 200 OK.\r\n",
            b"[1] 302-Units=256\r\n[1] 200 OK.\r\n",
            b"[1] 302-Units=04\r\n[1] 200 OK.\r\n",
            b"[1] 302-Units=null\r\n[1] 200 OK.\r\n",
            b"[1] 200 OK.\r\n",
        )
        for reply in replies:
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "network", "discover",
                                           "//TEST/254")
            self.assertEqual(sent, [b"[1] NET PINGU //TEST/254\r\n"])
            self.assertFalse(failure["cgate_accepted"])
            self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_network_checkunit_accepts_native_and_mock_finish_shapes(self):
        cases = (
            (("--unit", "4", "--unit", "255"),
             b"[1] 120-Single unit detected at address: 4\r\n"
             b"[1] 120 Duplicate units detected at address: 255\r\n",
             b"[1] NET CHECKUNIT //TEST/254 4,255\r\n",
             [{"status": "Single unit detected", "address": 4},
              {"status": "Duplicate units detected", "address": 255}]),
            (("--unit", "4"),
             b"[1] 120-Single unit detected at address: 4\r\n[1] 200 ok\r\n",
             b"[1] NET CHECKUNIT //TEST/254 4\r\n",
             [{"status": "Single unit detected", "address": 4}]),
            ((), b"[1] 200 ok\r\n", b"[1] NET CHECKUNIT //TEST/254 *\r\n", []),
        )
        for extra, reply, wire, checks in cases:
            with self.subTest(wire=wire), peer([[reply]]) as ((host, port), sent):
                result = self.cli(host, port, "network", "check-units",
                                  "//TEST/254", *extra)
            self.assertEqual(sent, [wire])
            self.assertEqual(result["operation"], "net-checkunit")
            self.assertEqual(result["checks"], checks)
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["automatic_replay"])

    def test_network_checkunit_unrecorded_rows_or_finish_fail_closed(self):
        replies = (
            b"[1] 120-Malformed vendor response\r\n[1] 200 ok\r\n",
            b"[1] 120-Single unit detected at address: 04\r\n[1] 200 ok\r\n",
            b"[1] 120-Single unit detected at address: 256\r\n[1] 200 ok\r\n",
            b"[1] 200 unexpected\r\n",
        )
        for reply in replies:
            with self.subTest(reply=reply), peer([[reply]]) as ((host, port), sent):
                failure = self.cli_failure(host, port, "network", "check-units",
                                           "//TEST/254", "--unit", "4")
            self.assertEqual(sent, [b"[1] NET CHECKUNIT //TEST/254 4\r\n"])
            self.assertFalse(failure["cgate_accepted"])
            self.assertEqual(failure["reply_classification"], "unmodeled")

    def test_network_unravel_accepts_progress_and_recorded_finishes(self):
        cases = (
            (("--match-database",),
             b"[1] 120-Unravel: Complete.\r\n[1] 200 OK.\r\n",
             b"[1] NET UNRAVEL //TEST/254 matchdb\r\n",
             "net-unravel", "200 OK."),
            (("--unit", "255"),
             b"[1] 120-Unravel: Complete.\r\n[1] 200 OK.\r\n",
             b"[1] NET UNRAVELUNIT //TEST/254 255\r\n",
             "net-unravelunit", "200 OK."),
            (("--unit", "255"), b"[1] 202 Done\r\n",
             b"[1] NET UNRAVELUNIT //TEST/254 255\r\n",
             "net-unravelunit", "202 Done"),
        )
        for extra, reply, wire, operation, response in cases:
            with self.subTest(wire=wire, response=response), peer([[reply]]) as (
                    (host, port), sent):
                result = self.cli(host, port, "network", "unravel",
                                  "//TEST/254", *extra)
            self.assertEqual(sent, [wire])
            self.assertEqual(result["operation"], operation)
            self.assertEqual(result["response"], response)
            self.assertTrue(result["cgate_accepted"])
            self.assertFalse(result["automatic_replay"])

    def test_network_unravel_classifies_recorded_mmi_errors(self):
        for fragment in (
            "(Not enough lines of MMI response)",
            "(Incomplete MMI results",
            "FAILED: another operation in progress",
        ):
            reply = ("[1] 408 Operation failed: " + fragment + "\r\n").encode()
            with self.subTest(fragment=fragment), peer([[reply]]) as (
                    (host, port), sent):
                failure = self.cli_failure(host, port, "network", "unravel",
                                           "//TEST/254")
            self.assertEqual(sent, [b"[1] NET UNRAVEL //TEST/254\r\n"])
            self.assertFalse(failure["cgate_accepted"])
            self.assertEqual(failure["reply_classification"], "recorded")

    def test_network_unravel_unmodeled_finish_fails_closed(self):
        cases = (
            (("--unit", "255"), b"[1] 200 unexpected\r\n"),
            ((), b"[1] 202 Done\r\n"),
        )
        for extra, reply in cases:
            with self.subTest(extra=extra, reply=reply), peer([[reply]]) as (
                    (host, port), sent):
                failure = self.cli_failure(host, port, "network", "unravel",
                                           "//TEST/254", *extra)
            self.assertFalse(failure["cgate_accepted"])
            self.assertEqual(failure["reply_classification"], "unmodeled")
            self.assertTrue(sent)
