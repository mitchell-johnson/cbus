"""cmqttd conformance against the recovered Toolkit client checks (#180).

This sibling of ``test_cgate_mock_inventory_conformance.py`` drives the #160
Toolkit reply checks against the embedded C-Gate service in ``cmqttd`` with
an owned scripted PCI simulator and a live project/network fixture.  Cases
that only make sense against the deterministic in-memory mock are replaced
here with the native/cmqttd reply shape; genuinely physical-only rows stay
explicit recorded skips.
"""
from __future__ import annotations

import base64
import os
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import threading
import time
import unittest

from cbus_toolkit.cgate import CGateClient
from cbus_toolkit.simulator import PCISimulator, UnitState, default_units

import test_cgate_mock_inventory_conformance as mock_suite

ROOT = Path(__file__).resolve().parents[2]
XSLT = (
    b'<?xml version="1.0"?><xsl:stylesheet version="1.0" '
    b'xmlns:xsl="http://www.w3.org/1999/XSL/Transform">'
    b'<xsl:template match="/"><out/></xsl:template></xsl:stylesheet>'
)


def find_cmqttd():
    override = os.environ.get("CBUS_CMQTTD_BIN")
    candidate = Path(override) if override else ROOT / "rust" / "target" / "debug" / "cmqttd"
    if candidate.is_file() and os.access(candidate, os.X_OK):
        return candidate.resolve()
    return None


CMQTTD_BIN = find_cmqttd()


class InitializedPCI(PCISimulator):
    def _command(self, line, context):
        if line in (b"~", b"A32100FF", b"A32200FF", b"A342000E", b"A3300079"):
            return b"", None
        return super()._command(line, context)


def live_units():
    units = []
    for unit in default_units():
        if unit.address == 16:
            units.append(unit)
    units.append(
        UnitState(
            20,
            {
                1: b"KEYE1   ",
                2: b"2.5.00  ",
                4: bytes.fromhex("38FFFFFFFF18B10616A20005"),
                0x10: bytes.fromhex("030000FF"),
            },
            {0: b"\x41\x00\x00", 1: b"\x42\x00"},
            {0: 0x41, 1: 0x42},
            mmi_state=2,
        )
    )
    return units


class CmqttInventoryConformance(mock_suite.CgateMockInventoryConformance):
    """Drive the #160 Toolkit reply checks against the embedded service."""

    def setUp(self):
        if CMQTTD_BIN is None:
            self.skipTest("cmqttd binary is not built")
        self.tempdir = tempfile.TemporaryDirectory(prefix="cbus-cmqtt-conformance-")
        scratch = Path(self.tempdir.name)
        project = scratch / "project.xml"
        project.write_text(
            '<Installation><Project><TagName>TEST</TagName>'
            '<Network><TagName>Local</TagName><Address>254</Address>'
            '<Interface><InterfaceType>CNI</InterfaceType>'
            '<InterfaceAddress>127.0.0.1:10001</InterfaceAddress></Interface>'
            '<Unit><Address>16</Address><TagName>Local Interface</TagName>'
            '<UnitName>Local Interface</UnitName><UnitType>PC_CNIED</UnitType>'
            '<FirmwareVersion>5.5.00</FirmwareVersion></Unit>'
            '<Unit><Address>20</Address><TagName>Lounge</TagName>'
            '<UnitName>Lounge</UnitName></Unit>'
            '</Network></Project></Installation>',
            encoding="utf-8",
        )
        self.simulator = InitializedPCI(
            live_units(), profile="captured", command_checksum=True,
            state_path=scratch / "pci-state.json",
        )
        self.simulator_context = self.simulator.running()
        pci = self.simulator_context.__enter__()
        self.addCleanup(self._stop_simulator)
        self.broker = socket.socket()
        self.broker.bind(("127.0.0.1", 0))
        self.broker.listen(1)
        self.addCleanup(self.broker.close)
        log_path = scratch / "cmqttd.log"
        log = log_path.open("w")
        self.addCleanup(log.close)
        self.process = subprocess.Popen(
            [
                str(CMQTTD_BIN),
                "--tcp", f"{pci[0]}:{pci[1]}",
                "--broker-address", "127.0.0.1",
                "--broker-port", str(self.broker.getsockname()[1]),
                "--broker-disable-tls",
                "--timesync", "0",
                "--status-resync", "0",
                "--project-file", str(project),
                "--cgate-bind", "127.0.0.1:0",
                "--cgate-state", str(scratch / "state.json"),
            ],
            stdout=subprocess.DEVNULL,
            stderr=log,
        )
        self.addCleanup(self._stop_process)
        deadline = time.monotonic() + 15
        port = None
        while time.monotonic() < deadline:
            match = re.search(
                r"C-Gate service listening on 127\.0\.0\.1:(\d+)",
                log_path.read_text(encoding="utf-8"),
            )
            if match:
                port = int(match.group(1))
                break
            if self.process.poll() is not None:
                self.fail("cmqttd exited before its C-Gate listener opened")
            time.sleep(0.02)
        if port is None:
            self.fail("cmqttd did not report its C-Gate listener within 15 seconds")
        self.client = CGateClient("127.0.0.1", port, timeout=30.0)
        self.addCleanup(self.client.close)
        self.client.connect()
        # The legacy transform file engine consumes named project XML from
        # the controlled FILE namespace; stage one owned source document.
        upload = self.client.command_document(
            "FILE UPLOAD TEST.xml",
            base64.b64encode(
                b'<?xml version="1.0"?><Installation><Project><TagName>TEST</TagName></Project></Installation>'
            ).decode("ascii"),
        )
        self.assertEqual(upload.status, 200, upload.final)

    def _stop_simulator(self):
        if getattr(self, "simulator_context", None) is not None:
            try:
                self.simulator_context.__exit__(None, None, None)
            except Exception:
                pass
            self.simulator_context = None

    def _stop_process(self):
        process = getattr(self, "process", None)
        if process is not None:
            try:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait(timeout=5)
            finally:
                self.process = None
        if getattr(self, "tempdir", None) is not None:
            try:
                self.tempdir.cleanup()
            except Exception:
                pass
            self.tempdir = None

    # -- native/cmqttd reply shape substitutions ------------------------------

    def _secondary_project(self):
        self.assertEqual(self.command("PROJECT NEW AUX").status, 200)
        self.command("PROJECT USE AUX")
        self.assertEqual(
            self.command("DBCREATENET 254 AuxNet Cni 127.0.0.1:10001").status,
            301,
        )

    def test_config_obget_streams_a_value_row_and_finishes_on_303(self):
        response = self.command("config obget cgate command-port")
        self.assertEqual(response.status, 303, response.final)
        self.assertTrue(response.final.startswith("303 command-port="), response.final)

    def test_config_obget_terminates_so_toolkit_sees_the_303_finish(self):
        response = self.command("config obget cgate command-port")
        self.assertEqual(response.status, 303, response.final)
        self.assertTrue(response.final.startswith("303 command-port="), response.final)

    def test_config_obget_refuses_an_unresolvable_object(self):
        response = self.refusal("config obget //MISSING/254 command-port")
        # Native fixture native_cgate_config.json records 440 for a missing
        # qualified project object.
        self.assertEqual(response.status, 440, response.final)
        self.assertIn("No object specified", response.final)

    def test_config_obset_writes_the_value_and_finishes_on_303(self):
        response = self.command("config obset cgate event-millis 250")
        self.assertEqual(response.status, 200, response.final)
        self.assertEqual(response.final, "200 OK.")
        readback = self.command("config obget cgate event-millis")
        self.assertEqual(readback.status, 303, readback.final)
        self.assertEqual(readback.final, "303 event-millis=250")

    def test_dbrenamenet_success_reports_the_recovered_200_ok_text(self):
        self._secondary_project()
        response = self.command("dbrenamenet 254 253")
        self.assertEqual(response.status, 200, response.final)
        self.assertEqual(response.final, "200 ok")

    def test_dbrenamenet_refuses_unknown_networks_as_recorded(self):
        self._secondary_project()
        response = self.refusal("dbrenamenet 299 300")
        self.assertEqual(response.status, 401, response.final)
        self.assertIn("Bad object or device ID", response.final)

    def test_dbrenamenet_refuses_non_numeric_sources(self):
        self._secondary_project()
        response = self.refusal("dbrenamenet NOPE 253")
        self.assertEqual(response.status, 401, response.final)
        self.assertIn("Bad object or device ID", response.final)

    def test_net_checkunit_final_row_matches_the_200_ok_text(self):
        response = self.command("net checkunit //TEST/254 20")
        self.assertEqual(response.status, 200, response.final)
        self.assertEqual(response.final, "200 ok", response.final)
        rows = response.lines[:-1]
        self.assertTrue(all(row.startswith("120-") for row in rows), response.lines)
        self.assertIn("120-Single unit detected at address: 20", rows)

    def test_net_clocks_streams_address_rows_and_finishes_on_200_ok(self):
        self.assertEqual(self.command("NET SYNC //TEST/254").status, 200)
        response = self.command("NET CLOCKS //TEST/254")
        self.assertEqual(response.status, 200, response.final)
        self.assertEqual(response.final, "200 OK", response.final)
        rows = response.lines[:-1]
        self.assertTrue(rows, response.lines)
        for row in rows:
            self.assertTrue(row.startswith("120-"), row)
            self.assertIn("address=", row)

    def test_pp_reset_to_defaults_replies_the_recovered_rows(self):
        self.assertEqual(
            self.refusal("PP RESET_TO_DEFAULTS missing").final,
            "408 Operation failed: Programming session not found",
        )
        self.command("PP LOCK L1 //TEST/254")
        self.assertEqual(self.command("PP START S1 L1").status, 200)
        # Without a configured vendor unit-specification catalogue the live
        # service refuses the reset instead of fabricating defaults.
        response = self.refusal("PP RESET_TO_DEFAULTS S1")
        self.assertEqual(response.status, 408, response.final)
        self.assertIn("unit specification", response.final.lower())

    def test_file_dir_lists_directory_rows_for_the_virtual_root(self):
        first = self.command("file dir")
        self.assertIn(first.status, (304, 305), first.final)
        self.assertTrue(first.final.startswith(("304 ", "305 ")), first.final)
        self.command("FILE MKDIR paperwork")
        listed = self.command("file dir")
        self.assertIn(listed.status, (304, 305), listed.final)
        self.assertTrue(
            any('name="paperwork/"' in row for row in listed.lines), listed.lines
        )

    def test_net_sync_streams_the_recorded_rows_then_the_captured_200_end(self):
        self.assertEqual(self.command("NET OPEN //TEST/254").status, 200)
        response = self.command("NET SYNC //TEST/254 fast")
        self.assertEqual(response.code, 200, response.final)
        rows = [*response.lines, response.final]
        self.assertTrue(rows[0].startswith("120-Net Sync: started at "), rows)
        self.assertTrue(any("Unit error count: " in row for row in rows), rows)
        self.assertTrue(any("Unit errors at: " in row for row in rows), rows)
        self.assertTrue(
            any(row.startswith("120-Net Sync: Units at:") and "20" in row for row in rows),
            rows,
        )
        self.assertEqual(response.final, "200 OK.", response.final)
        self.assertTrue(
            all(row.startswith("120-") for row in response.lines[:-1]),
            response.lines,
        )

    def test_send_literal_completes_on_a_response_row(self):
        self.command("NET CLOSE //TEST/254")
        response = self.command("send 254 0021")
        self.assertEqual(response.status, 300, response.final)
        self.assertEqual(response.final, "300 Response=", response.final)
        self.assertTrue(
            any(row.startswith("524-") for row in response.lines[:-1]),
            response.lines,
        )

    def test_port_probe_bare_name_replies_230_ok(self):
        listener = socket.socket()
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        self.addCleanup(listener.close)
        port = listener.getsockname()[1]

        def peer():
            try:
                connection, _ = listener.accept()
                with connection:
                    data = b""
                    deadline = time.monotonic() + 5
                    while b"@2104\r" not in data and time.monotonic() < deadline:
                        chunk = connection.recv(1024)
                        if not chunk:
                            return
                        data += chunk
                    connection.sendall(b"@2104\r")
            except OSError:
                pass

        threading.Thread(target=peer, daemon=True).start()
        response = self.command(f"PORT PROBE socket 127.0.0.1:{port}")
        self.assertEqual(response.status, 230, response.final)
        self.assertTrue(response.final.startswith("230 Probe succeeded"), response.final)

    def _stage_stylesheet(self):
        self.assertEqual(self.command("FILE MKDIR transform").status, 200)
        upload = self.client.command_document(
            "FILE UPLOAD transform/v22tov23.xslt",
            base64.b64encode(XSLT).decode("ascii"),
        )
        self.assertEqual(upload.status, 200, upload.final)

    # -- physical-only recorded skips -----------------------------------------

    def test_aircon_uppercase_console_grammar_stays_native(self):
        self.skipTest(
            "physical AIRCON broadcast; the scripted PCI fixture has no HVAC "
            "application responder"
        )

    def test_label_clearedlt_reports_the_200_ok_row(self):
        self.skipTest(
            "physical eDLT OEM label-clear control; the scripted PCI fixture "
            "has no eDLT control responder"
        )

    def test_label_kfiget_without_dataset_replies_the_final_kfi_row(self):
        self.skipTest(
            "physical KFIGET selector/IDENTIFY sequence; requires a KFI "
            "responder on the live PCI peer"
        )

    def test_label_kfiget_streams_kfi_continuation_rows_then_the_final_row(self):
        self.skipTest(
            "physical KFISET/KFIGET device-memory sequence; requires a KFI "
            "responder on the live PCI peer"
        )

    def test_label_kfiset_replies_the_200_ok_success_class(self):
        self.skipTest(
            "physical KFISET device-memory sequence; requires a KFI responder "
            "on the live PCI peer"
        )

    def test_label_kfiset_short_form_reports_cmqttd_grammar(self):
        response = self.refusal("LABEL KFISET //TEST/254 8")
        self.assertEqual(response.status, 400, response.final)
        self.assertIn("requires an application, unit-id and eight KFI values", response.final)


CmqttInventoryConformance.__unittest_skip__ = False
CmqttInventoryConformance.__unittest_skip_why__ = None


if __name__ == "__main__":
    unittest.main()
