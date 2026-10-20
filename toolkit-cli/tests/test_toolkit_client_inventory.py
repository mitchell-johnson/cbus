"""The Toolkit client inventory record (#161) stays schema-checked and bounded.

The record transcribes the recovered native reply checks from the static
decompile; these tests keep the record well-formed, provenance-bearing and
free of invented check fields.
"""

import json
import unittest
from pathlib import Path

import os
import re
import socket

import pytest

from research.cgate_dbsetxml_unit_differential import owned_server

ROOT = Path(__file__).resolve().parents[1]
INVENTORY = ROOT / "research" / "toolkit-client" / "inventory.json"

ALLOWED_KEYS = {
    "class", "classes", "command_text", "recording", "accept", "accept_also",
    "reject", "policy", "rows", "finishes_on", "fragments",
    "progress_fragments", "extends", "verbatim", "inferred_low_confidence",
    "low_confidence", "upgrade_trigger",
}
ALLOWED_RECORDINGS = {"complete", "partial"}


class ToolkitClientInventoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.record = json.loads(INVENTORY.read_text())

    def test_provenance_and_recovery_are_fully_declared(self):
        for key in ("schema_version", "subject", "recovery", "shared_reply_parser",
                    "managed_client_facts", "low_confidence", "classes"):
            self.assertIn(key, self.record)
        recovery = self.record["recovery"]
        self.assertEqual(
            recovery["tools"][0], "REA over the managed DLLs (SharpCGateCommunicator 7.15)")
        self.assertTrue(recovery["tools"][1].startswith("Ghidra 12.1.4"))
        self.assertEqual(recovery["execution"], "Nothing was executed.")
        self.assertLessEqual(recovery["off_repository_bounds"],
                             ["vendor binaries", "decompiled source", "key material"])
        self.assertEqual(recovery["off_repository_bounds"].index("vendor binaries"), 0)

    def test_shared_parser_matches_the_recovered_rules(self):
        parser = self.record["shared_reply_parser"]
        self.assertEqual(parser["command_framing"].startswith("Commands go out as [<id>]"), True)
        self.assertEqual(parser["error_policy"], "Only the first error raised counts.")
        self.assertIn("StrToIntDef", parser["status_code"])
        self.assertIn("OnProcessResults", parser["row_dispatch"])

    def test_managed_client_facts_are_pinned_to_the_decompile(self):
        facts = self.record["managed_client_facts"]
        self.assertEqual(facts["tls_port"], 20123)
        self.assertEqual(facts["plain_port"], 20023)
        self.assertEqual(facts["default_timeout_seconds"], 10)
        self.assertEqual(facts["timeouts_seconds"]["PPLoad"], 60)
        self.assertEqual(facts["timeout_error_code"], 9999)

    def test_every_class_entry_only_uses_recorded_fields(self):
        seen = set()
        for entry in self.record["classes"]:
            self.assertTrue(entry.get("class"), entry)
            recording = entry.get("recording")
            self.assertIn(recording, ALLOWED_RECORDINGS, entry)
            unknown = set(entry) - ALLOWED_KEYS
            self.assertEqual(unknown, set(), entry["class"])
            self.assertTrue(entry["class"] not in seen)
            seen.add(entry["class"])

    def test_low_confidence_rows_are_declared_at_the_top_level(self):
        self.assertEqual(
            self.record["low_confidence"],
            ["argument layouts (from string joins)", "DBGet 401",
             "ProjectSave 408", "the Event 412-421 range"])

    def test_typed_project_start_and_config_families_are_recorded(self):
        names = {entry["class"] for entry in self.record["classes"]}
        for name in ("ProjectStart", "ConfigGet", "ConfigGetSetOB", "APIver",
                     "NetTextFamily", "PortProbe", "PortCNIScan", "KFIGet",
                     "DoPsyncResetHardwareRecallResetOpStats",
                     "SyncReadRawValuesSingleUnravel", "TcgcIdentify",
                     "GetFamily"):
            self.assertIn(name, names)

    def test_configget_and_apiver_record_only_the_recovered_fragments(self):
        classes = {entry["class"]: entry for entry in self.record["classes"]}
        self.assertEqual(
            classes["ConfigGet"]["recording"], "complete")
        self.assertIn("401 Bad object or device ID", classes["ConfigGet"]["reject"])
        self.assertEqual(classes["ConfigGet"]["finishes_on"], {"303": "ends"})
        self.assertEqual(classes["APIver"]["accept"], {"138": "x=a.b form"})



class Session:
    def __init__(self, port):
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=10)
        self.file = self.socket.makefile("rwb")
        assert self.file.readline().startswith(b"201 ")
        self.tag = 0

    def __call__(self, command):
        self.tag += 1
        tag = f"[{self.tag}] "
        self.file.write(f"{tag}{command}\n".encode())
        self.file.flush()
        lines = []
        while True:
            line = self.file.readline().decode().rstrip("\r\n")
            assert line, f"connection closed during {command!r}"
            if not line.startswith(tag):
                continue
            line = line[len(tag):]
            lines.append(line)
            if re.match(r"\d{3} ", line):
                return lines


def codes(lines):
    return {int(line[:3]) for line in lines}


def test_mock_replies_fit_toolkit_parsers():
    supplied = os.environ.get("CBUS_CGATE_MOCK_BIN")
    if not supplied:
        pytest.skip("Select CBUS_CGATE_MOCK_BIN for the Toolkit client reply check")
    binary = Path(supplied).resolve()
    assert binary.is_file() and os.access(binary, os.X_OK)
    with owned_server("cgate-mock", binary) as port:
        send = Session(port)
        # Empty server: native empty-list codes, which Toolkit matches by text.
        assert send("project list") == ["124 no projects found"]
        assert send("project dir all") == ["124 no projects found"]
        assert send("net list_all") == ["132 no networks found"]
        assert send("pp units") == ["122 no open sessions"]
        assert send("pp list_lock") == ["122 no open locks"]

        # TcgcMark relies on an unregistered verb answering a syntax error.
        assert send("Mark") == ["400 Syntax Error."]
        assert send("login") == ["210 Access level: Program"]
        assert send("login user") == ["400 Syntax Error."]
        assert send("login user secret") == ["211 Access level set to: Program"]
        assert send("noop") == ["200 OK."]

        assert send("project new TOOLKIT") == ["200 OK."]
        assert send("project load TOOLKIT")[-1].startswith("200 ")
        assert send("project use") == ["123 project=TOOLKIT"]
        assert send("project list") == ["123 project=TOOLKIT state=stopped"]
        assert send("project start TOOLKIT")[-1].startswith("200 ")
        assert send("project list") == ["123 project=TOOLKIT state=started"]
        listed = send("project dir all")
        assert re.fullmatch(
            r"123 project=TOOLKIT repository=XML creationDate=\d\d/\d\d/\d{4} description=",
            listed[-1],
        ), listed

        # Toolkit quotes the network name; native C-Gate answers with its OID.
        created = send('dbcreatenet 254 "Toolkit Net" Cni 127.0.0.1:10001')
        assert len(created) == 1 and created[0].startswith("301 OID="), created
        assert send('dbcreatenet 253 "Unbalanced Cni 127.0.0.1:10001') == [
            "400 Syntax Error: Missing parameter : name"
        ]
        assert send("net list") == ["131 network=254 State=new InterfaceState=closed"]
        oid = created[0].removeprefix("301 OID=")
        assert send("net list_all") == [
            f"135 project=TOOLKIT address=//TOOLKIT/254 OID={oid} interfaceType=Cni "
            "interfaceAddress=127.0.0.1:10001 state=new interfaceState=closed"
        ]

        # TcgcID marks itself done after one row, so ID must answer one line.
        assert send("ID //TOOLKIT/254/p/20 type") == [
            "401 Bad object or device ID: //TOOLKIT/254/p/20 (Object not found )"
        ]
        assert send("DBADDSAFE //TOOLKIT/254 Unit 20 Keypad")[-1].startswith("301 OID=")
        assert send("DBSETSAFE //TOOLKIT/254/p/20/UnitType KEYE1")[-1].startswith("200 ")
        assert send("ID //TOOLKIT/254/p/20 type") == ["521 Unit unavailable: Identify failed."]
        assert send("net open 254")[-1].startswith("200 ")
        assert send("ID //TOOLKIT/254/p/20 type") == ["300 p/254/20 type=KEYE1"]
        version = send("ID //TOOLKIT/254/p/20 version")
        assert len(version) == 1 and version[0].startswith("300 p/254/20 version="), version
        assert send("ID //TOOLKIT/254/p/20 bogus") == ["521 Unit unavailable: Identify failed."]
        assert send("do //TOOLKIT/254/p/20 qsync") == ["202 Done: //TOOLKIT/254/p/20"]
        assert send("net close 254")[-1].startswith("200 ")

        assert send("pp lock TheLock //TOOLKIT/254")[-1].startswith("200 ")
        assert send("pp start TheSession TheLock")[-1].startswith("200 ")
        assert send("pp units") == ["121 name=TheSession address=//TOOLKIT/254"]
        assert send("pp list_lock") == ["121 name=TheLock address=//TOOLKIT/254"]
        assert codes(send("pp end TheSession")) == {200}
        assert codes(send("pp unlock TheLock")) == {200}

        assert send("session_id tag toolkit")[-1].startswith("200 ")
        assert codes(send("session_id all")) == {300}
        assert codes(send("stop 999")) == {207}

        assert send("START_BACKGROUND_JOB XmlToSqlTransformJob") == ["200 OK."]
        assert send("START_BACKGROUND_JOB Undefined") == [
            "400 Syntax Error: Invalid parameter : The background job is not defined."
        ]
        # The mock has no CAL responder: a closed network reports the native
        # send error before Toolkit's `Response=` line.
        assert send("send //TOOLKIT/254 0021") == [
            "524-//TOOLKIT/254: Command send error",
            "300 Response=",
        ]
        assert send("send //TOOLKIT/9 0021") == ["401 Bad object or device ID."]

        assert codes(send("project close TOOLKIT")) == {200}
        assert send("project list") == ["124 no projects found"]

if __name__ == "__main__":
    unittest.main()
