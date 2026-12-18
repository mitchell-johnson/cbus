import os
import unittest
import uuid

from cbus_toolkit.native import NativeDatabase, NativeProjects


class CaptureClient:
    def __init__(self):
        self.commands = []

    def command(self, command):
        self.commands.append(command)
        return command


class NativeGrammarTests(unittest.TestCase):
    def setUp(self):
        self.client = CaptureClient()

    def test_parameter_values_are_remainder_not_shell_quoted(self):
        db = NativeDatabase(self.client)
        db.set("//TEST/254/56/1/TagName", 'Living room "north"')
        self.assertEqual(self.client.commands, ['DBSETSAFE //TEST/254/56/1/TagName Living room "north"'])

    def test_rejects_command_injection_before_any_io(self):
        db = NativeDatabase(self.client)
        for value in ("text\r\nSHUTDOWN", "bad\x00value"):
            with self.assertRaises(ValueError):
                db.set("//TEST/254/TagName", value)
        with self.assertRaises(ValueError):
            db.get("//TEST/254\nNOOP")
        self.assertEqual(self.client.commands, [])

    def test_complete_xml_document_uses_one_here_document_and_rejects_bad_paths(self):
        from cbus_toolkit.cgate import CGateResponse

        class DocumentClient(CaptureClient):
            def command_document(self, command, document):
                self.commands.append((command, document))
                return CGateResponse((), "301 OID=11111111-1111-4111-8111-111111111111", 301)

        client = DocumentClient()
        database = NativeDatabase(client)
        xml = "<Group><OID>11111111-1111-4111-8111-111111111111</OID></Group>"
        reply = database.set_xml("//TEST/254/56/1", xml)
        self.assertEqual(reply.code, 301)
        self.assertEqual(client.commands, [("DBSETXML //TEST/254/56/1", xml)])
        client.commands.clear()
        for path in ("//TEST/254/56/1\r\nNOOP", "//TEST/254<bad>", ""):
            with self.assertRaises(ValueError):
                database.set_xml(path, xml)
        with self.assertRaises(ValueError):
            database.set_xml("//TEST/254/56/1", "")
        self.assertEqual(client.commands, [])

    def test_set_xml_classifies_only_the_recovered_oid_reply_and_446_refusal(self):
        from cbus_toolkit.cgate import CGateError, CGateResponse
        from cbus_toolkit.native_commands import NativeCommandError

        class DocumentClient(CaptureClient):
            def __init__(self, response=None, error=None):
                super().__init__()
                self.response = response
                self.error = error

            def command_document(self, command, document):
                self.commands.append((command, document))
                if self.error is not None:
                    raise self.error
                return self.response

        document = "<Group><OID>11111111-1111-4111-8111-111111111111</OID></Group>"
        accepted = CGateResponse(
            ("301 OID=11111111-1111-4111-8111-111111111111",),
            "301 OID=11111111-1111-4111-8111-111111111111", 301)
        client = DocumentClient(response=accepted)
        self.assertIs(NativeDatabase(client).set_xml("//TEST/254/56/1", document), accepted)
        self.assertEqual(len(client.commands), 1)

        for reply in (
            CGateResponse(("200 OK.",), "200 OK.", 200),
            CGateResponse(("301 OID=",), "301 OID=", 301),
            CGateResponse(("301 OID=one two",), "301 OID=one two", 301),
        ):
            with self.subTest(reply=reply.final):
                client = DocumentClient(response=reply)
                with self.assertRaises(NativeCommandError) as captured:
                    NativeDatabase(client).set_xml("//TEST/254/56/1", document)
                self.assertEqual(len(client.commands), 1)
                self.assertEqual(captured.exception.details["operation"], "database-set-xml")
                self.assertEqual(captured.exception.details["reply_classification"], "unmodeled")
                self.assertFalse(captured.exception.details["cgate_accepted"])
                self.assertFalse(captured.exception.details["automatic_replay"])

        recorded = CGateError(CGateResponse(
            ("446 Unable to set XML: org.xml.sax.SAXParseException;",),
            "446 Unable to set XML: org.xml.sax.SAXParseException;", 446))
        client = DocumentClient(error=recorded)
        with self.assertRaises(CGateError) as captured:
            NativeDatabase(client).set_xml("//TEST/254/56/1", document)
        self.assertEqual(len(client.commands), 1)
        self.assertIs(captured.exception, recorded)
        self.assertEqual(captured.exception.details["reply_classification"], "recorded")
        self.assertTrue(captured.exception.details["matched_recorded_fragments"])
        self.assertFalse(captured.exception.details["automatic_replay"])

        unrecorded = CGateError(CGateResponse(
            ("401 Bad object or device ID",), "401 Bad object or device ID", 401))
        client = DocumentClient(error=unrecorded)
        with self.assertRaises(CGateError) as captured:
            NativeDatabase(client).set_xml("//TEST/254/56/1", document)
        self.assertEqual(len(client.commands), 1)
        self.assertEqual(captured.exception.details["reply_classification"], "unrecorded")
        self.assertFalse(captured.exception.details["matched_recorded_fragments"])

    def test_address_and_project_name_validation(self):
        projects = NativeProjects(self.client)
        for name in ("NINECHARS", "../../x", "name two", ""):
            with self.assertRaises(ValueError):
                projects.operation("new", name)
        with self.assertRaises(ValueError):
            projects.operation("copy", "TEST")
        db = NativeDatabase(self.client)
        for address in (-1, 256, True, "1"):
            with self.assertRaises(ValueError):
                db.add("//TEST", "network", address, "Local")
        self.assertEqual(self.client.commands, [])

    def test_database_network_rename_uses_selected_project_and_decimal_addresses(self):
        db = NativeDatabase(self.client)
        db.rename_network("//TEST/254", 253)
        self.assertEqual(self.client.commands, ["PROJECT USE TEST", "DBRENAMENETSAFE 254 253"])
        self.client.commands.clear()
        for source, target in (("254", 253), ("//TEST/256", 253), ("//TEST/254", 256), ("//TEST/254", 254), ("//TEST/254\nNOOP", 253)):
            with self.assertRaises(ValueError):
                db.rename_network(source, target)
        self.assertEqual(self.client.commands, [])

    def test_create_network_classifies_the_recorded_creation_refusals(self):
        from cbus_toolkit.cgate import CGateError, CGateResponse

        class RefusingClient(CaptureClient):
            def __init__(self, error):
                super().__init__()
                self.error = error

            def command(self, command):
                self.commands.append(command)
                if command.startswith("DBCREATENET "):
                    raise self.error
                return CGateResponse(("200 OK.",), "200 OK.", 200)

        for status, classification in ((400, "recorded"), (408, "recorded"),
                                       (401, "unrecorded")):
            with self.subTest(status=status):
                final = f"{status} creation refused"
                error = CGateError(CGateResponse((final,), final, status))
                client = RefusingClient(error)
                with self.assertRaises(CGateError) as captured:
                    NativeDatabase(client).create_network(
                        "TEST", 254, "Offline", "Cni", "127.0.0.1:1")
                self.assertIs(captured.exception, error)
                self.assertEqual(client.commands, [
                    "PROJECT USE TEST",
                    "DBCREATENET 254 Offline Cni 127.0.0.1:1",
                ])
                self.assertEqual(captured.exception.details["operation"],
                                 "database-create-network")
                self.assertEqual(captured.exception.details["reply_classification"],
                                 classification)
                self.assertFalse(captured.exception.details["cgate_accepted"])
                self.assertFalse(captured.exception.details["automatic_replay"])

    def test_native_confirmation_stops_dependent_writes_and_backup_workflows(self):
        from cbus_toolkit.cgate import CGateResponse
        class Confirmation(CaptureClient):
            def command(self, command):
                self.commands.append(command)
                return CGateResponse(("600 Confirmation required",), "600 Confirmation required", 600)
        client = Confirmation()
        with self.assertRaisesRegex(RuntimeError, "did not complete"):
            NativeDatabase(client).create_network("TEST", 254, "Offline", "Cni", "127.0.0.1:1")
        self.assertEqual(client.commands, ["PROJECT USE TEST"])
        client.commands.clear()
        with self.assertRaisesRegex(RuntimeError, "did not complete"):
            NativeProjects(client).operation("copy", "TEST", "BACKUP")
        self.assertEqual(client.commands, ["PROJECT COPY TEST BACKUP"])
        with self.assertRaisesRegex(RuntimeError, "did not complete"):
            NativeDatabase(client).set("//TEST/254/TagName", "Example")

    def test_add_receipt_rejection_precedes_level_initialization_and_cleanup(self):
        from cbus_toolkit.cgate import CGateResponse

        class ReceiptClient(CaptureClient):
            def command(self, command):
                self.commands.append(command)
                return CGateResponse(("301 OID=11111111-1111-4111-8111-111111111111",),
                                     "301 OID=11111111-1111-4111-8111-111111111111", 301)

        client = ReceiptClient()
        def reject(receipt):
            self.assertEqual(receipt.code, 301)
            self.assertEqual(client.commands, ["DBADDSAFE //TEST/254/202/7 Level 1 Action"])
            raise RuntimeError("Existing OID")

        with self.assertRaisesRegex(RuntimeError, "Existing OID"):
            NativeDatabase(client).add("//TEST/254/202/7", "level", 1, "Action",
                                       pre_initializer=reject)
        self.assertEqual(client.commands, ["DBADDSAFE //TEST/254/202/7 Level 1 Action"])
        client.commands.clear()
        with self.assertRaisesRegex(ValueError, "must be callable"):
            NativeDatabase(client).add("//TEST/254/202/7", "level", 1, "Action",
                                       pre_initializer="invalid")
        self.assertEqual(client.commands, [])

    def test_accepted_add_hook_and_default_call_keep_level_initialization_order(self):
        from cbus_toolkit.cgate import CGateResponse
        identity = "11111111-1111-4111-8111-111111111111"
        expected = ["DBADDSAFE //TEST/254/202/7 Level 1 Action",
                    "DBGET !" + identity + "/OID",
                    "DBSETSAFE !" + identity + "/Value 1"]

        class LevelClient(CaptureClient):
            def command(self, command):
                self.commands.append(command)
                if command.startswith("DBADDSAFE "):
                    line, code = "301 OID=" + identity, 301
                elif command.startswith("DBGET "):
                    line, code = "342 !" + identity + "/OID=" + identity, 342
                else:
                    line, code = "200 OK", 200
                return CGateResponse((line,), line, code)

        for guarded in (False, True):
            with self.subTest(guarded=guarded):
                client = LevelClient()
                observed = []
                def admit(receipt):
                    self.assertEqual(client.commands, expected[:1])
                    observed.append(receipt)
                kwargs = {"pre_initializer": admit} if guarded else {}
                receipt = NativeDatabase(client).add("//TEST/254/202/7", "level", 1,
                                                     "Action", **kwargs)
                self.assertEqual(client.commands, expected)
                self.assertEqual(observed, [receipt] if guarded else [])


@unittest.skipUnless(os.environ.get("CBUS_CGATE_TEST_HOST"), "set CBUS_CGATE_TEST_HOST for disposable real-server acceptance")
class NativeOracleTests(unittest.TestCase):
    def test_database_network_rename_and_reload_do_not_claim_runtime_rename(self):
        from cbus_toolkit.cgate import CGateClient, CGateError
        name = "N" + uuid.uuid4().hex[:7].upper()
        with CGateClient(os.environ["CBUS_CGATE_TEST_HOST"], int(os.environ.get("CBUS_CGATE_TEST_PORT", "20023"))) as client:
            projects, db = NativeProjects(client), NativeDatabase(client)
            projects.operation("new", name)
            saved = False
            try:
                db.create_network(name, 254, "Offline", "Cni", "127.0.0.1:29999")
                self.assertEqual(db.rename_network(f"//{name}/254", 253).code, 200)
                self.assertTrue(db.get(f"//{name}/253/Address").final.endswith("=253"))
                self.assertTrue(db.get(f"//{name}/253/NetworkNumber").final.endswith("=253"))
                self.assertIn("InterfaceState=closed", client.command(f"GET //{name}/254 InterfaceState").final)
                with self.assertRaises(CGateError):
                    client.command(f"GET //{name}/253 state")
                projects.operation("save", name)
                saved = True
                projects.operation("close", name)
                projects.operation("load", name)
                self.assertIn("InterfaceState=closed", client.command(f"GET //{name}/253 InterfaceState").final)
            finally:
                projects.operation("close", name)
                if saved:
                    projects.operation("delete", name)

    def test_named_level_creation_and_copy_save_and_reload(self):
        from cbus_toolkit.cgate import CGateClient, CGateError
        project = "L" + uuid.uuid4().hex[:7].upper()
        with CGateClient(os.environ["CBUS_CGATE_TEST_HOST"], int(os.environ.get("CBUS_CGATE_TEST_PORT", "20023"))) as client:
            projects, db = NativeProjects(client), NativeDatabase(client)
            projects.operation("new", project)
            saved = False
            try:
                network, group = f"//{project}/254", f"//{project}/254/56/1"
                db.create_network(project, 254, "Offline", "Cni", "127.0.0.1:29999")
                db.add(network, "application", 56, "Lighting")
                db.add(network + "/56", "group", 1, "Hall")
                db.add(group, "level", 123, "Evening")
                db.copy(group + "/123", group, 124, "Reading")
                db.add(network, "application", 202, "Trigger")
                db.add(network + "/202", "netvar", 1, "Scene")
                level = db.add(network + "/202/1", "level", 42, "Dinner")
                level_oid = "!" + level.final.split("=", 1)[1]
                copied = db.copy(level_oid, network + "/202/1", 43, "Breakfast")
                copied_oid = "!" + copied.final.split("=", 1)[1]
                self.assertTrue(db.get(level_oid + "/Value").final.endswith("=42"))
                self.assertTrue(db.get(copied_oid + "/Value").final.endswith("=43"))
                self.assertTrue(db.get(group + "/123/Value").final.endswith("=123"))
                self.assertTrue(db.get(group + "/124/Value").final.endswith("=124"))
                self.assertIn("Breakfast", db.get(copied_oid + "/TagName").final)
                with self.assertRaises(CGateError):
                    db.add(group, "level", 123, "Duplicate")
                self.assertIn("Evening", db.get(group + "/123/TagName").final)
                projects.operation("save", project)
                saved = True
                projects.operation("close", project)
                projects.operation("load", project)
                self.assertIn("Reading", db.get(group + "/124/TagName").final)
                self.assertTrue(db.get(group + "/124/Value").final.endswith("=124"))
            finally:
                projects.operation("close", project)
                if saved:
                    projects.operation("delete", project)

    def test_create_units_initializes_large_memory_and_rolls_back_failures(self):
        from cbus_toolkit.cgate import CGateClient, CGateError
        from cbus_toolkit.programming import Programmer
        name = "J" + uuid.uuid4().hex[:7].upper()
        with CGateClient(os.environ["CBUS_CGATE_TEST_HOST"], int(os.environ.get("CBUS_CGATE_TEST_PORT", "20023"))) as client:
            projects, db = NativeProjects(client), NativeDatabase(client)
            projects.operation("new", name)
            saved = False
            try:
                network = f"//{name}/254"
                db.create_network(name, 254, "Local", "Cni", "127.0.0.1:1")
                for address, kind, firmware, catalog, minimum in (
                        (20, "KEY4", "1.2.67", None, 30),
                        (21, "KEYGL5", "5.5.00", "5055EDL", 800),
                        (22, "DMXDO12", "1.0.00", "5500DMX", 60),
                        (23, "DIMAR3", "1.0.00", "L5103D5UA*", 390)):
                    with self.subTest(kind=kind):
                        result = db.create_unit(network, address, "Fixture " + kind, kind, firmware, catalog_number=catalog)
                        self.assertGreaterEqual(result["parameter_count"], minimum)
                        with Programmer(client).load(network, f"/db{network}/p/{address}") as session:
                            self.assertEqual(int(session.values("UnitAddress")["UnitAddress"], 16), address)
                            self.assertEqual(session.values("Project")["Project"].strip(), name)
                with self.assertRaises(RuntimeError):
                    db.create_unit(network, 24, "Invalid fixture", "NO_SUCH_UNIT", "1.0")
                with self.assertRaises(CGateError):
                    db.get(network + "/p/24")
                # A duplicate ADD must never delete or alter an existing unit.
                with self.assertRaises(CGateError):
                    db.create_unit(network, 20, "Duplicate", "KEY4", "1.2.67")
                self.assertIn("Fixture KEY4", str(db.get(network + "/p/20/TagName")))
                projects.operation("save", name)
                saved = True
                projects.operation("close", name)
                projects.operation("load", name)
                with Programmer(client).load(network, f"/db{network}/p/21") as session:
                    self.assertGreaterEqual(len(session.values()), 800)
            finally:
                projects.operation("close", name)
                if saved:
                    projects.operation("delete", name)

    def test_native_sqlite_project_lifecycle(self):
        from cbus_toolkit.cgate import CGateClient
        name = "T" + uuid.uuid4().hex[:7].upper()
        copy = "T" + uuid.uuid4().hex[:7].upper()
        with CGateClient(os.environ["CBUS_CGATE_TEST_HOST"], int(os.environ.get("CBUS_CGATE_TEST_PORT", "20023"))) as c:
            p, db = NativeProjects(c), NativeDatabase(c)
            created = []
            saved = set()
            try:
                p.operation("new", name)
                created.append(name)
                p.operation("use", name)
                db.create_network(name, 254, "Local", "Cni", "127.0.0.1:29999")
                db.add(f"//{name}/254", "application", 56, "Lighting")
                db.add(f"//{name}/254/56", "group", 1, "Lounge")
                db.set(f"//{name}/254/56/1/TagName", "Living room")
                self.assertIn("Living room", str(db.get(f"//{name}/254/56/1/TagName")))
                db.copy(f"//{name}/254/56/1", f"//{name}/254/56", 2, "Hall")
                self.assertIn("Hall", str(db.get(f"//{name}/254/56/2/TagName")))
                db.delete(f"//{name}/254/56/2")
                p.operation("save", name)
                saved.add(name)
                p.operation("close", name)
                p.operation("load", name)
                self.assertIn("Living room", str(db.get(f"//{name}/254/56/1/TagName")))
                p.operation("copy", name, copy)
                created.append(copy)
                saved.add(copy)
                p.operation("load", copy)
                self.assertIn("Living room", str(db.get(f"//{copy}/254/56/1/TagName")))
            finally:
                for project in created:
                    try:
                        p.operation("close", project)
                    finally:
                        if project in saved:
                            p.operation("delete", project)


if __name__ == "__main__":
    unittest.main()
