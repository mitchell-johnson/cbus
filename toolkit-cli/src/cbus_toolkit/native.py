"""C-Gate-backed native project operations.

The vendor server owns SQLite migrations and business rules. This module
never edits its database files directly and never opens networks implicitly.
"""
from __future__ import annotations

import re


def _command(client, command):
    response = client.command(command)
    if getattr(response, "code", 200) >= 400:
        raise RuntimeError("Native operation did not complete: " + response.final)
    return response


def _token(value, label="argument"):
    if value is None or isinstance(value, bool):
        raise ValueError(f"{label} is required")
    value = str(value)
    if not value or any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in value):
        raise ValueError(f"{label} must be one nonempty C-Gate token")
    return value


def _tail(value):
    if value is None:
        raise ValueError("C-Gate value cannot be None")
    value = str(value)
    if any(ord(c) < 32 or ord(c) == 127 for c in value):
        raise ValueError("C-Gate values cannot contain control characters")
    return value


def _project(value):
    value = _token(value, "project name")
    if not re.fullmatch(r"[A-Za-z0-9_]{1,8}", value):
        raise ValueError("Project names must contain 1..8 letters, digits or underscores")
    return value


def _address(value):
    if isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= 255:
        raise ValueError("Entity address must be an integer in 0..255")
    return str(value)


class NativeProjects:
    def __init__(self, client):
        self.client = client

    def list(self):
        return _command(self.client, "PROJECT LIST")

    def directory(self):
        return _command(self.client, "PROJECT DIR")

    def operation(self, action, name, other=None, *, test=False,
                  xslt_file=None, output_file=None):
        action = action.lower()
        if type(test) is not bool or test and action != "transform":
            raise ValueError("--test is supported only for TRANSFORM PROJECT")
        if action != "transform" and (xslt_file is not None or output_file is not None):
            raise ValueError("XSLT and output-file options are supported only for TRANSFORM PROJECT")
        if action in ("new", "use", "load", "save", "close", "delete", "repair"):
            if other is not None:
                raise ValueError(f"PROJECT {action.upper()} takes one project name")
            command = f"PROJECT {action.upper()} {_project(name)}"
        elif action == "transform":
            if other is not None:
                raise ValueError("TRANSFORM PROJECT uses named stylesheet/output options")
            if output_file is not None and xslt_file is None:
                raise ValueError("--output-file requires --xslt-file")
            command = f"TRANSFORM PROJECT {'--test ' if test else ''}{_project(name)}"
            if xslt_file is not None:
                command += f" {_token(xslt_file, 'server-side XSLT file')}"
            if output_file is not None:
                command += f" {_token(output_file, 'server-side output file')}"
        elif action in ("copy", "rename"):
            command = f"PROJECT {action.upper()} {_project(name)} {_project(other)}"
        elif action in ("archive", "restore"):
            command = f"PROJECT {action.upper()} {_project(name)} {_token(other, 'server file path')}"
        else:
            raise ValueError(f"Unknown native project operation: {action}")
        response = _command(self.client, command)
        if getattr(response, "code", 200) != 200:
            raise RuntimeError("Native project operation did not complete: " + response.final)
        return response


def start_project(client, name):
    """Run Toolkit's recovered `project start <p>` lifecycle (issues #161, #162).

    Toolkit's ProjectStart class accepts "200 OK" and refuses "project not
    closed" plus 408; every other completion fails closed through the
    transport. The operation is registered outside NativeProjects and outside
    the archived source-contract nodes.
    """
    response = _command(client, f"PROJECT START {_project(name)}")
    if getattr(response, "code", 200) != 200:
        raise RuntimeError(
            f"unmodeled C-Gate reply for project start: {response.final!r}")
    final = getattr(response, "final", None)
    if isinstance(final, str):
        if "project not closed" in final.lower():
            raise RuntimeError("C-Gate refused project start: " + final)
        if not final.upper().startswith("200 OK"):
            raise RuntimeError(
                f"unmodeled C-Gate reply for project start: {final!r}")
    return response


class NativeDatabase:
    def __init__(self, client):
        self.client = client

    def get(self, path, *, xml=False):
        return _command(self.client, f"{'DBGETXML' if xml else 'DBGET'} {_token(path, 'database path')}")

    def set_xml(self, path, document):
        """Submit one complete native DBSETXML document without an implicit save.

        The transport owns here-document framing and its ambiguity boundary.
        The recovered DBSetXML client accepts one ``301 OID=...`` completion
        and classifies ``446`` with the ``unable to set xml`` fragment as a
        refusal. Other completions fail closed; one command is never replayed.
        """
        path = _token(path, "database path")
        if "<" in path or ">" in path:
            raise ValueError("Database path cannot contain XML delimiters")
        if not isinstance(document, str) or not document:
            raise ValueError("Native XML document must be nonempty text")
        command = f"DBSETXML {path}"
        from .cgate import CGateError
        try:
            response = self.client.command_document(command, document)
        except CGateError as error:
            final = error.response.final
            matched = (error.response.status == 446
                       and "unable to set xml" in final.lower())
            error.details = {
                "operation": "database-set-xml", "command": command,
                "sent": True, "automatic_replay": False,
                "cgate_accepted": False, "device_effects_verified": False,
                "response": final,
                "reply_classification": "recorded" if matched else "unrecorded",
                "matched_recorded_fragments": matched,
            }
            raise
        final = getattr(response, "final", "")
        status = getattr(response, "code", getattr(response, "status", None))
        if status == 301 and re.fullmatch(r"301 OID=\S+", final):
            return response
        from .native_commands import NativeCommandError
        raise NativeCommandError(
            f"unmodeled C-Gate reply for database-set-xml ({command}): {final!r}",
            {
                "operation": "database-set-xml", "command": command,
                "sent": True, "automatic_replay": False,
                "cgate_accepted": False, "device_effects_verified": False,
                "accepted": False, "response": final,
                "reply_classification": "unmodeled",
            })

    def create_network(self, project, address, name, interface_type, interface_address):
        """Create all required network fields, then load its closed runtime model."""
        interface_type = _token(interface_type, "interface type")
        if interface_type.lower() not in ("serial", "cni", "bridge"):
            raise ValueError("Interface type must be Serial, Cni or Bridge")
        project = _project(project)
        command = (f"DBCREATENET {_address(address)} {_token(name, 'network name')} "
                   f"{interface_type} {_token(interface_address, 'interface address')}")
        NativeProjects(self.client).operation("use", project)
        from .cgate import CGateError
        try:
            created = _command(self.client, command)
        except CGateError as error:
            recorded = error.response.status in (400, 408)
            error.details = {
                "operation": "database-create-network", "command": command,
                "sent": True, "automatic_replay": False,
                "cgate_accepted": False, "device_effects_verified": False,
                "response": error.response.final,
                "reply_classification": "recorded" if recorded else "unrecorded",
            }
            raise
        creation_code = getattr(created, "code", 200)
        native_oid = (creation_code == 301 and re.fullmatch(
            r"301 OID=[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", created.final,
        ))
        if creation_code != 200 and not native_oid:
            raise RuntimeError("Native network creation did not complete: " + created.final)
        loaded = _command(self.client, "NET LOAD DB")
        if getattr(loaded, "code", 200) != 200:
            raise RuntimeError("Native network definition load did not complete: " + loaded.final)
        return created

    def create_unit(self, network, address, name, unit_type, firmware, *, catalog_number=None):
        """Create a native database unit and initialize its full-sized PP memory.

        Loading the new database unit lets C-Gate allocate memory from its
        specification. PP NEW incorrectly fixes memory at 2048 bytes, which
        prevents initializing devices such as eDLT and architectural dimmers.
        No physical unit is read or written by this workflow.
        """
        from .programming import Programmer
        network = _token(network, "network address")
        match = re.fullmatch(r"//([A-Za-z0-9_]{1,8})/([0-9]{1,3})", network)
        if match is None or int(match[2]) > 255:
            raise ValueError("Use a fully qualified network address such as //TEST/254")
        address_text = _address(address)
        unit_type = _tail(unit_type)
        if not unit_type.strip():
            raise ValueError("Unit type cannot be blank")
        firmware = _token(firmware, "firmware")
        if catalog_number is not None:
            catalog_number = _tail(catalog_number)
        path = network + "/p/" + address_text
        created = self.add(network, "unit", address, name)
        try:
            for field, value in (("UnitType", unit_type), ("UnitName", unit_type), ("FirmwareVersion", firmware)):
                self.set(path + "/" + field, value)
            if catalog_number is not None:
                self.set(path + "/CatalogNumber", catalog_number)
            with Programmer(self.client).load(network, "/db" + path) as session:
                session.reset_defaults()
                values = session.values()
                if "UnitAddress" in values:
                    session.set("UnitAddress", address_text)
                if "Project" in values:
                    session.set("Project", match[1])
                saved = session.save_to_source()
            return {"unit": path, "unit_type": unit_type, "firmware": firmware,
                    "catalog_number": catalog_number, "parameter_count": len(values),
                    "created": created, "saved": saved}
        except (ValueError, OSError, RuntimeError) as error:
            try:
                self.delete(path)
            except (ValueError, OSError, RuntimeError) as cleanup:
                raise RuntimeError(f"Unit initialization failed: {error}; unable to remove new database unit {path}: {cleanup}") from error
            raise

    def add(self, parent, kind, address, name, *, pre_initializer=None):
        """Add metadata, optionally admitting its receipt before initialization.

        A guarded workflow can reject an unbound issued OID before Level
        initialization performs any identity read, value write, or cleanup.
        The callback owns receipt admission; ordinary callers keep the existing
        initialization behavior.
        """
        if pre_initializer is not None and not callable(pre_initializer):
            raise ValueError("Metadata receipt admission must be callable")
        if kind.lower() not in ("network", "application", "group", "unit", "level", "netvar"):
            raise ValueError("Expected network, application, group, unit, level or netvar")
        name = _tail(name)
        if not name.strip():
            raise ValueError("Tag name cannot be blank")
        element = "NetVar" if kind.lower() == "netvar" else kind.title()
        response = _command(self.client, f"DBADDSAFE {_token(parent)} {element} {_address(address)} {name}")
        if pre_initializer is not None:
            pre_initializer(response)
        if kind.lower() == "level":
            self._initialize_level(response, address)
        return response

    def _initialize_level(self, response, value):
        # Native DBADDSAFE sets Level/Address but leaves Level/Value NULL,
        # violating the C-Gate 3 SQLite constraint at PROJECT SAVE. DBCOPYSAFE
        # likewise keeps the old Value when assigning a different Address.
        matches = [re.fullmatch(r"301[- ]OID=([0-9a-fA-F-]{36})", line) for line in response.lines]
        identifiers = [match[1] for match in matches if match]
        if len(identifiers) != 1:
            raise RuntimeError("New level did not return one OID; unable to initialize its value")
        oid = identifiers[0]
        # !OID addressing also works for NetVar levels, whose numeric Level
        # paths trigger a native Group-only cast exception.
        path = "!" + oid
        identity = self.get(path + "/OID")
        if identity.code != 342 or identity.final.rsplit("=", 1)[-1] != oid:
            raise RuntimeError(f"New level {oid} could not be uniquely resolved at {path}")
        try:
            self.set(path + "/Value", value)
        except (ValueError, OSError, RuntimeError) as error:
            try:
                self.delete(path)
            except (ValueError, OSError, RuntimeError) as cleanup:
                raise RuntimeError(f"Level initialization failed: {error}; unable to remove new level {oid}: {cleanup}") from error
            raise

    def set(self, parameter_path, value):
        return _command(self.client, f"DBSETSAFE {_token(parameter_path)} {_tail(value)}")

    def copy(self, source, parent, address, name):
        from .programming import xml_text
        from xml.etree import ElementTree as ET
        name = _tail(name)
        if not name.strip():
            raise ValueError("Tag name cannot be blank")
        source, parent, address_text = _token(source), _token(parent), _address(address)
        document = xml_text(self.get(source, xml=True))
        if "<!DOCTYPE" in document.upper() or "<!ENTITY" in document.upper():
            raise ValueError("Unsupported source XML declarations")
        try:
            kind = ET.fromstring(document).tag.rsplit("}", 1)[-1]
        except ET.ParseError as error:
            raise RuntimeError("Unable to determine native copy source type") from error
        response = _command(self.client, f"DBCOPYSAFE {source} {parent} {address_text} {name}")
        if kind == "Level":
            self._initialize_level(response, address)
        return response

    def delete(self, path):
        return _command(self.client, f"DBDELETE {_token(path)}")

    def validate(self, path):
        return _command(self.client, f"DBVALIDATE {_token(path)}")

    def rename_network(self, path, address):
        """Rename only the database layer; runtime NET RENAME is separate."""
        path = _token(path, "network path")
        match = re.fullmatch(r"//([A-Za-z0-9_]{1,8})/([0-9]{1,3})", path)
        if not match or int(match[2]) > 255:
            raise ValueError("Use a fully qualified network path such as //PROJECT/254")
        destination = _address(address)
        if int(match[2]) == address:
            raise ValueError("New network address must differ from its current address")
        NativeProjects(self.client).operation("use", match[1])
        return _command(self.client, f"DBRENAMENETSAFE {int(match[2])} {destination}")
