"""Typed Toolkit command workflows recovered from the static decompile.

These commands send Toolkit's own command text and classify replies exactly as
far as ``research/toolkit-client/inventory.json`` records the recovered native
client classes (repository issue #161). A reply the inventory does not record
fails closed: the command is never retried and the receipt reports the
unmodeled reply. No handler claims a physical effect; the server-side
acceptance is the only claim a successful receipt makes.

The transport also accepts the two legacy unit ID refusal codes.
"""
from __future__ import annotations

import re

from .cgate import CGateError
from .native import _project, _token

# Unit parameters named by the recovered Get* client classes (issue #162).
UNIT_GET_PARAMETERS = (
    "NetVoltage", "DCPVersion", "DSIChannelStatus", "DSIUnitStatus",
    "Current", "OpStats", "ChannelMode", "ControlMode", "ErrorState",
    "DCPPanic1InputActive", "DCPPanic2InputActive", "DCPPanic3InputActive",
    "DCPBackupGenActive", "DCPHalogenCleanupActive", "RawValue",
)

# Recovered text errors of the Get* client classes (issue #161). Status 420
# arrives as a reply code, so it is not part of this fragment list.
GET_TEXT_ERROR_FRAGMENTS = (
    "Parameter not found",
    "Network not found",
    "Unit not found",
    "Operation not supported by:",
    "Bad application address",
    "Syntax Error",
    "Bad object",
    "No Catalog Available",
)

# Recovered Do*-family error bodies (issue #161).
DO_TEXT_ERROR_FRAGMENTS = (
    "401 Bad object",
    "420 Access denied",
    "408 No Catalog Available",
)

# Recovered PortProbe error bodies (issue #161); 431/432/408 arrive as codes.
PORT_PROBE_TEXT_ERROR_FRAGMENTS = ("PC interface not detected",)
PORT_PROBE_ERROR_CODES = (431, 432, 408)

ID_ERROR_CODES = (827, 821)


class NativeCommandError(RuntimeError):
    """A typed native command failed; `details` completes the receipt."""

    def __init__(self, message, details):
        super().__init__(message)
        self.details = details


def _details(operation, command, extra=None):
    payload = {"operation": operation, "command": command, "sent": True,
               "automatic_replay": False, "cgate_accepted": False,
               "device_effects_verified": False}
    if extra:
        payload.update(extra)
    return payload


def _unmodeled(operation, command, reply_text):
    raise NativeCommandError(
        f"unmodeled C-Gate reply for {operation} ({command}): {reply_text!r}",
        _details(operation, command,
                 {"accepted": False, "cgate_accepted": False,
                  "reply_classification": "unmodeled"}))


def _refused(operation, command, response, codes=None, fragments=()):
    """Fail on a complete server error reply using the recorded fragments."""
    final = response.final if response is not None else ""
    code = final.split(" ", 1)[0]
    matched = bool(code in tuple(map(str, codes or ()))) or \
        any(fragment in final for fragment in fragments)
    classification = "recorded" if matched else "unrecorded"
    line = f"C-Gate refused {operation}: {final}"
    line += " (recorded native error)" if matched else "  reply classification: unrecorded"
    raise NativeCommandError(line, _details(operation, command, {
        "accepted": False, "cgate_accepted": False,
        "response": final, "reply_classification": classification,
        "matched_recorded_fragments": matched,
    }))


def _transport_refusal(operation, command, error, *, statusless_fallthrough=None):
    """Receipt for a transport-level rejection of one exact typed command.

    Toolkit's own parser completes every tagged row, including 7xx/8xx/9xx
    statuses; this transport only completes 1xx..6xx rows, so a reply without
    such a status is reported as `statusless_row` instead of a transport
    fault. Mirrors the shipped records honestly either way.
    """
    statusless = "did not begin with a status code" in str(error)
    if statusless and statusless_fallthrough:
        raise NativeCommandError(
            statusless_fallthrough,
            _details(operation, command, {"reply_classification": "statusless_row"}),
        ) from None
    line = f"C-Gate refused {operation}: {error}  reply classification: "
    line += "statusless_row" if statusless else "transport_error"
    raise NativeCommandError(
        line, _details(operation, command, {
            "reply_classification": "statusless_row" if statusless else "transport_error"}),
    ) from None


def apiver(client):
    """Toolkit always runs `apiver` and demands a 138 version row (issue #161).

    Success requires the recorded ``x=a.b`` value shape; the recovered 400
    error and any other completion fail closed as unmodeled replies.
    """
    command = "apiver"
    operation = "apiver"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response, fragments=("Syntax Error",))
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    versions = {}
    for row in response.lines:
        match = re.fullmatch(r"138[- ]([A-Za-z0-9_-]+)=([0-9]+(?:\.[0-9]+)+)", row)
        if not match or match[1] in versions:
            _unmodeled(operation, command, row)
        versions[match[1]] = match[2]
    if not versions or response.status != 138:
        _unmodeled(operation, command, response.final)
    return {"operation": operation, "command": command, "sent": True,
            "accepted": True, "cgate_accepted": True, "versions": versions,
            "protocol_reply": response.final[4:], "automatic_replay": False,
            "device_effects_verified": False}


def shutdown(client):
    """Request native `SHUTDOWN`; C-Gate replies the recorded 600 confirmation row."""
    command = "shutdown"
    operation = "shutdown"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if (response.status == 600 and isinstance(response.final, str)
            and response.final.startswith("600 ")):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": list(response.lines),
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False,
                "shutdown_pending": True,
                "shutdown_confirmed": False}
    _unmodeled(operation, command, response.final)


def confirm_shutdown(client):
    """Confirm one pending native `SHUTDOWN` with the recorded 206 completion."""
    command = "confirm"
    operation = "shutdown-confirm"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response, codes=(408,),
                 fragments=("No operation awaiting confirmation", "Syntax Error"))
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if (response.status == 206 and isinstance(response.final, str)
            and response.final.startswith("206 ")):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": list(response.lines),
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False,
                "shutdown_confirmed": True,
                "process_shutdown_verified": False}
    _unmodeled(operation, command, response.final)


def session_id(client, *, all_sessions=False, tag=None):
    """Toolkit `SESSION_ID [ALL|TAG <t>]` (issue #173).

    Query and ALL replies use the recovered 300 session rows carrying
    ``sessionID=`` (with origin/from/tag when present); TAG finishes on the
    recorded 200 OK row.
    """
    if not isinstance(all_sessions, bool):
        raise ValueError("SESSION_ID ALL must be a boolean")
    if all_sessions and tag is not None:
        raise ValueError("Select SESSION_ID ALL or SESSION_ID TAG, not both")
    if tag is not None:
        if (not isinstance(tag, str) or not tag.strip()
                or any(ord(character) < 32 or ord(character) == 127
                       for character in tag)):
            raise ValueError("SESSION_ID tag must be nonempty text without control characters")
        command = f"session_id tag {tag}"
        operation = "session-id-tag"
    else:
        command = "session_id all" if all_sessions else "session_id"
        operation = "session-id-all" if all_sessions else "session-id"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if tag is not None:
        if (response.status == 200 and isinstance(response.final, str)
                and response.final.startswith("200 OK")):
            return {"operation": operation, "command": command, "sent": True,
                    "cgate_accepted": True, "rows": list(response.lines),
                    "response": response.final, "automatic_replay": False,
                    "device_effects_verified": False}
        _unmodeled(operation, command, response.final)
    rows = list(response.lines)
    if (response.status == 300 and rows and isinstance(response.final, str)
            and response.final.startswith("300 ")
            and all(row.startswith("300-") or row == response.final
                    for row in rows)
            and all("sessionID=" in row for row in rows)):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": rows,
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False}
    _unmodeled(operation, command, response.final)


def start_background_job(client, job):
    """Toolkit `START_BACKGROUND_JOB <job>` (StartBackgroundJob, issue #172).

    The recovered class accepts the recorded `200 OK` completion and rejects
    408/420. Native C-Gate answers an undefined job with the recovered 400
    background-job-not-defined syntax row, which is classified as recorded.
    """
    command = f"START_BACKGROUND_JOB {_token(job, 'background job')}"
    operation = "start-background-job"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response, codes=(408, 420),
                 fragments=("The background job is not defined.",
                            "background-job-not-defined"))
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if (response.status == 200 and isinstance(response.final, str)
            and response.final.startswith("200 OK")):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": list(response.lines),
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False,
                "durable_effect_verified": False}
    _unmodeled(operation, command, response.final)


def config_get(client, key):
    """Toolkit `config get <key>`; a `303 <key>=<value>` row finishes (issue #173)."""
    command = f"config get {_token(key, 'config key')}"
    operation = "config-get"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 fragments=("400 Syntax Error", "401 Bad object or device ID"))
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if (response.status == 303 and isinstance(response.final, str)
            and response.final.startswith("303 ")):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": list(response.lines),
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False}
    _unmodeled(operation, command, response.final)


def config_obget(client, object_path, key):
    """Toolkit `config obget <object> <key>`; a `303 ` row finishes (issue #161)."""
    command = f"config obget {_token(object_path, 'object')} {_token(key, 'key')}"
    return _config_result(client, "config-obget", command)


def config_obset(client, object_path, key, value=None):
    """Toolkit `config obset <object> <key> [<value>]` (issue #162).

    Per the maintained CONFIG family, OBSET is a durable internal override;
    a successful receipt reports a local configuration change, never a host
    or device effect. Native C-Gate answers OBSET with `200 OK.` (the
    recorded native fixture), while the recovered Toolkit mock shape ends on
    `303`; accept both exact completion forms.
    """
    command = f"config obset {_token(object_path, 'object')} {_token(key, 'key')}"
    if value is not None:
        command += " " + _token(value, "value")
    return _config_result(client, "config-obset", command)


def _config_result(client, operation, command):
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 fragments=("400 Syntax Error", "401 Bad object or device ID"))
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    accepted = response.status == 303
    if (operation == "config-obset" and response.status == 200
            and response.final.startswith("200 OK")):
        accepted = True
    if accepted:
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": list(response.lines),
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False,
                "durable_override_intended": operation == "config-obset"}
    _unmodeled(operation, command, response.final)


def label_kfiget(client, address, group):
    """Toolkit `label kfiget <net>/<app> <group>` (issue #162).

    The recovered KFIGet class reads ``300-kfi...`` continuation rows and a
    ``300 kfi8`` final row; anything else fails closed. The argument layout
    is one of the recovery's low-confidence items and stays documented as such.
    """
    if isinstance(group, bool) or not isinstance(group, int) or not 0 <= group <= 255:
        raise ValueError("KFI group must be an integer in 0..255")
    command = f"label kfiget {_token(address, 'label address')} {group}"
    operation = "label-kfiget"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    rows = list(response.lines)
    if (rows and re.fullmatch(r"300 kfi8(?:=[0-9]+)?", response.final)
            and all(re.match(r"300-kfi[1-7](?:[ =]|$)", row) for row in rows[:-1])):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": rows,
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False,
                "argument_layout_confidence": "low"}
    _unmodeled(operation, command, response.final)


def label_kfiset(client, address, unit, values):
    """Write Toolkit's recovered `LABEL KFISET` eight KFI values (issue #169).

    The maintained native service accepts an application path, a unit id and
    exactly eight 0..15 values. The recovered OKSuccessClasses client accepts
    the recorded `200 OK` completion and ignores progress text; every other
    completion fails closed without replay.
    """
    if isinstance(unit, bool) or not isinstance(unit, int) or not 0 <= unit <= 255:
        raise ValueError("KFI unit must be an integer in 0..255")
    values = tuple(values)
    if len(values) != 8 or any(
            isinstance(value, bool) or not isinstance(value, int) or not 0 <= value <= 15
            for value in values):
        raise ValueError("KFI set requires exactly eight integer values in 0..15")
    command = (f"label kfiset {_token(address, 'label address')} {unit} "
               + " ".join(map(str, values)))
    operation = "label-kfiset"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if response.status == 200 and response.final.startswith("200 OK"):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": list(response.lines),
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False}
    _unmodeled(operation, command, response.final)


def port_list(client):
    """Toolkit's `port list` — 125 rows, a `125 ` row finishes (issue #161).

    The recovered class scans 125- rows and finishes on `125 `; its reported
    "no ports" case is the same completion with an empty list. Anything
    else fails closed.
    """
    command = "port list"
    operation = "port-list"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if response.status not in (125, 126):
        _unmodeled(operation, command, response.final)
    data_rows = [row for row in response.lines if row.startswith("125-")]
    empty = response.status == 126 or "no ports" in response.final
    if empty and data_rows:
        # The recovered fragment marks an empty list; it must not coexist
        # with port rows.
        _unmodeled(operation, command, response.final)
    # Native C-Gate moves the final port into the `125 ` completion row
    # (e.g. `125 port=ttyS0 status=available`); the recovered list includes
    # that row's payload as a port too.  An empty completion carries no port.
    if (response.status == 125 and not empty
            and response.final.startswith("125 ")
            and response.final[4:].strip() and response.final not in data_rows):
        data_rows.append(response.final)
    return {"operation": operation, "command": command, "sent": True,
            "cgate_accepted": True, "rows": data_rows,
            "no_ports": empty,
            "response": response.final, "automatic_replay": False,
            "device_effects_verified": False}


def port_probe(client, name, address=None):
    """Toolkit `port probe <port>` or native `port probe <type> <address>`.

    `230 ok` succeeds (issue #161).  The recovered PortProbe command-text
    layout is low-confidence; C-Gate documents the two-token form
    `<serial|socket|cni|wiser|etherlite> <address>`, so accept both that
    native form and the recovered bare port-name token.
    """
    if address is None:
        command = f"port probe {_token(name, 'port name')}"
    else:
        command = (f"port probe {_token(name, 'port type')} "
                   f"{_token(address, 'port address')}")
    operation = "port-probe"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 PORT_PROBE_ERROR_CODES, PORT_PROBE_TEXT_ERROR_FRAGMENTS)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if response.status == 230 and (response.final == "230 ok"
                                    or response.final.startswith("230 Probe succeeded")):
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "response": response.final,
                "automatic_replay": False, "device_effects_verified": False}
    _unmodeled(operation, command, response.final)


def _validate_cniscan_reply(operation, command, response):
    if response.status != 130 or not response.final.startswith("130 "):
        _unmodeled(operation, command, response.final)
    rows = list(response.lines)
    continuation = rows[:-1] if rows and rows[-1] == response.final else rows
    for row in continuation:
        if (not row.startswith("129-") or "port=" not in row
                or "status=" not in row or "type=" not in row):
            _unmodeled(operation, command, response.final)
    return {"operation": operation, "command": command, "sent": True,
            "cgate_accepted": True, "rows": rows,
            "response": response.final, "automatic_replay": False,
            "device_effects_verified": False}


def port_cniscan(client, name=None, fast=False):
    """Toolkit `port cniscan [range] [fast]`; row `130 ` finishes (issue #161)."""
    command = "port cniscan"
    if name is not None:
        command += " " + _token(name, "port name")
    if fast:
        command += " fast"
    operation = "port-cniscan"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    return _validate_cniscan_reply(operation, command, response)


def port_cniscan2(client, interface=None, destination=None, fast=False):
    """Toolkit `port cniscan2 [interface] [ip-address] [fast]` (issue #165)."""
    command = "port cniscan2"
    for value, label in ((interface, "interface address"),
                         (destination, "destination address")):
        if value is not None:
            command += " " + _token(value, label)
    if fast:
        command += " fast"
    operation = "port-cniscan2"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    return _validate_cniscan_reply(operation, command, response)


def port_iflist(client):
    """Toolkit `port iflist` — 127 rows, 128 when empty (issue #165)."""
    command = "port iflist"
    operation = "port-iflist"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if response.status not in (127, 128):
        _unmodeled(operation, command, response.final)
    rows = [row for row in response.lines if row.startswith("127-")]
    empty = response.status == 128 or "no interfaces found" in response.final
    if empty and rows:
        _unmodeled(operation, command, response.final)
    if (response.status == 127 and not empty
            and response.final.startswith("127 ")
            and response.final[4:].strip()
            and response.final not in rows):
        rows.append(response.final)
    return {"operation": operation, "command": command, "sent": True,
            "cgate_accepted": True, "rows": rows,
            "no_interfaces": empty, "response": response.final,
            "automatic_replay": False, "device_effects_verified": False}


def port_refresh(client):
    """Send native `port refresh`; C-Gate answers with the recorded 408 (issue #165)."""
    command = "port refresh"
    operation = "port-refresh"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 fragments=("This command is not applicable.",
                            "The list of ports is automatically updated."))
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    _unmodeled(operation, command, response.final)


def send_cal_identify(client, network, command_text):
    """Toolkit `SEND <net> <command>` (SendCALIdentify, issue #165)."""
    command = f"send {_token(network, 'network')} {_token(command_text, 'command')}"
    operation = "send-cal-identify"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if response.status == 300 and "Response=" in response.final:
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "rows": list(response.lines),
                "response": response.final, "automatic_replay": False,
                "device_effects_verified": False}
    _unmodeled(operation, command, response.final)


def unit_parameter(client, address, parameter):
    """Toolkit's `get <unit> X` family using the recovered class checks.

    Success requires a `300 ` final row (plus the recorded `dcpversion`
    fragment for DCPVersion); the recovered text errors and 420 classify as
    server refusals, and every other reply fails closed (issue #161).
    """
    if parameter not in UNIT_GET_PARAMETERS:
        raise ValueError(
            "Parameter must be one of the recovered unit GET parameters: "
            + ", ".join(UNIT_GET_PARAMETERS))
    command = f"GET {_token(address, 'unit address')} {parameter}"
    operation = "unit-get"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 (420,), GET_TEXT_ERROR_FRAGMENTS)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    final = response.final
    if response.status == 300:
        if "=" not in final:
            _unmodeled(operation, command, final)
        if parameter == "DCPVersion" and "dcpversion" not in final:
            _unmodeled(operation, command, final)
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "parameter": parameter,
                "rows": list(response.lines), "response": final,
                "automatic_replay": False, "device_effects_verified": False,
                "value_readback_verified": False}
    _unmodeled(operation, command, final)


def unit_do(client, address, operation_command):
    """Toolkit's `do <unit> readrawvalues`, `Psync`, `qsync` and op-stats actions.

    Success requires the recorded ``202 Done`` row. The recovered
    SyncReadRawValuesSingleUnravel class records no error fragments, while
    DoPsyncResetHardwareRecallResetOpStats owns the recorded Psync text errors
    and DoQSync records the 401/408/420 refusal codes. This sends one unit
    command; op-stats or physical persistence is not verified here.
    """
    commands = {
        "readrawvalues": ("readrawvalues", "unit-do-readrawvalues",
                          "SyncReadRawValuesSingleUnravel records only the 202 Done success", (), ()),
        "psync": ("Psync", "unit-do-psync",
                  "DoPsyncResetHardwareRecallResetOpStats records the 401/420/408 text errors",
                  (), DO_TEXT_ERROR_FRAGMENTS),
        "qsync": ("qsync", "unit-do-qsync",
                  "DoQSync records the 401/408/420 refusal codes", (401, 408, 420), ()),
        "recall-op-stats": ("RecallOpStats", "unit-do-recall-op-stats",
                            "DoPsyncResetHardwareRecallResetOpStats records the 401/420/408 text errors",
                            (), DO_TEXT_ERROR_FRAGMENTS),
        "reset-op-stats": ("ResetOpStats", "unit-do-reset-op-stats",
                           "DoPsyncResetHardwareRecallResetOpStats records the 401/420/408 text errors",
                           (), DO_TEXT_ERROR_FRAGMENTS),
    }
    if operation_command not in commands:
        raise ValueError("Supported DO operations: readrawvalues, psync, qsync, "
                         "recall-op-stats, reset-op-stats "
                         "(reset-hardware has its own gated command)")
    native_command, operation, provenance, codes, fragments = commands[operation_command]
    command = f"DO {_token(address, 'unit address')} {native_command}"
    return _do_result(client, operation, command,
                      error_provenance=provenance, error_codes=codes,
                      error_fragments=fragments)


def unit_reset_hardware(client, address):
    """Toolkit's destructive `do <unit> ResetHardware` (issues #161 and #162).

    The caller must pass --request before anything is sent. One exact command
    is sent once; an uncertain outcome is never retried, and no receipt
    claims the physical reset verified. The recovered
    DoPsyncResetHardwareRecallResetOpStats class owns the recorded error
    fragments used here.
    """
    command = f"DO {_token(address, 'unit address')} ResetHardware"
    return _do_result(client, "unit-reset-hardware", command,
                      error_provenance=None,
                      error_fragments=DO_TEXT_ERROR_FRAGMENTS)


def _do_result(client, operation, command, error_provenance=None,
               error_codes=(), error_fragments=()):
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 codes=error_codes, fragments=error_fragments)
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if (response.final == "202 Done"
            or response.final.startswith("202 Done: ")):
        receipt = {"operation": operation, "command": command, "sent": True,
                   "cgate_accepted": True, "response": response.final,
                   "automatic_replay": False, "device_effects_verified": False,
                   "unit_persistence_verified": False}
        if error_provenance is not None:
            receipt["recorded_error_provenance"] = error_provenance
        return receipt
    _unmodeled(operation, command, response.final)


def unit_id(client, address, attribute):
    """Toolkit's `ID <addr> type|version` (issues #161 and #162).

    Only a single 300 row with the requested attribute is accepted.
    """
    if attribute not in ("type", "version"):
        raise ValueError("Attribute must be type or version")
    command = f"ID {_token(address, 'unit address')} {attribute}"
    operation = "unit-id"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 codes=ID_ERROR_CODES, fragments=("Bad object or device ID", "521 Unit unavailable"))
    except RuntimeError as error:
        _transport_refusal(operation, command, error,
                           statusless_fallthrough="Could not read unit ID (reply without a 1xx..6xx status row)")
    rows = list(response.lines)
    final = response.final
    # Native C-Gate answers `300 p/<net>/<unit> <field>=<value>`; the mock
    # and recovered harness rows use the shorter `300 <field>=<value>` form.
    match = re.fullmatch(
        rf"300 (?:p/\d+/\d+ )?{re.escape(attribute)}=(.+)", final)
    if len(rows) == 1 and match:
        return {"operation": operation, "command": command, "sent": True,
                "cgate_accepted": True, "attribute": attribute,
                "value": match.group(1), "response": final,
                "automatic_replay": False, "device_effects_verified": False,
                "recorded_status_row_layout": "exactly one 300 row"}
    raise NativeCommandError(
        f"Could not read unit ID from {final!r}",
        _details(operation, command, {"cgate_accepted": False,
                                      "accepted": False,
                                      "response": final,
                                      "reply_classification": "unmodeled"}))


TRANSFORM_PROGRESS_FRAGMENTS = (
    "DBVersions match",
    "Transform from",
    "Calculated transform list:",
    "Transform with XSLT file:",
    "current DBVersion is:",
    "wanted DBVersion is:",
)


def _transform_reply_problem(response):
    final = getattr(response, "final", None)
    if isinstance(final, str) and not final.upper().startswith("200 OK"):
        return final
    for row in getattr(response, "lines", None) or ():
        if not isinstance(row, str):
            continue
        if row.upper().startswith("200 OK"):
            continue
        if not row.startswith("199-") or not any(
                fragment in row for fragment in TRANSFORM_PROGRESS_FRAGMENTS):
            return row
    return None


def ramp_group(client, address, level, seconds):
    """Toolkit's `RAMP <group> <level> <seconds>` RampGroup reply check (issue #168)."""
    command = f"RAMP {_token(address, 'group address')} {level} {seconds}"
    operation = "ramp-group"
    try:
        response = client.command(command)
    except CGateError as error:
        _refused(operation, command, error.response,
                 fragments=("Group light level cannot be changed",))
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if (response.status == 200
            and "Group light level cannot be changed" not in response.final):
        return response
    _unmodeled(operation, command, response.final)


def transform_migrate_sql(client, name):
    """Run Toolkit's recovered `TRANSFORM MIGRATE_SQL <project>` (issue #160).

    The migration shares TRANSFORM PROJECT's recovered reply family: `199`
    rows ending with a "200 OK" row complete the migration; 401/402/405/408,
    a "420 Access denied" or a "460 ... to be filled" refusal fail. A
    successful row whose text names dbversion or schemaversion starts
    Toolkit's upgrade flow; the receipt marks the row without treating it
    as an error.
    """
    operation = "transform-migrate-sql"
    command = f"TRANSFORM MIGRATE_SQL {_project(name)}"
    try:
        response = client.command(command)
    except CGateError as error:
        final = error.response.final
        matched = ("Access denied" in final or "to be filled" in final
                   or final.split(" ", 1)[0] in ("401", "402", "405", "408", "420", "460"))
        line = f"C-Gate refused {operation}: {final}"
        line += " (recorded native error)" if matched else "  reply classification: unrecorded"
        raise NativeCommandError(line, _details(operation, command, {
            "accepted": False, "response": final,
            "reply_classification": "recorded" if matched else "unrecorded",
        })) from None
    except RuntimeError as error:
        _transport_refusal(operation, command, error)
    if response.status != 200:
        # Toolkit's transform rows end on the "200 OK" row; anything else
        # finishing first (for example a lone "199 " row) fails closed.
        _unmodeled(operation, command, response.final)
    problem = _transform_reply_problem(response)
    if problem is not None:
        _unmodeled(operation, command, problem)
    receipt = {"operation": operation, "command": command, "sent": True,
               "accepted": True, "cgate_accepted": True,
               "status": response.status, "rows": list(response.lines),
               "response": response.final, "automatic_replay": False,
               "device_effects_verified": False}
    receipt["native_upgrade_flow_detected"] = (
        "dbversion" in response.final or "schemaversion" in response.final)
    return receipt


def project_lifecycle(client, args):
    """Toolkit project variants outside the legacy transform command surface."""
    if args.remote_action == "directory":
        return client.command("PROJECT DIR ALL")
    name = _project(args.name)
    if args.remote_action == "stop":
        command = f"PROJECT STOP {name}"
    elif args.remote_action == "close":
        suffix = " /force" if args.force else " /strict" if args.strict else ""
        command = f"PROJECT CLOSE {name}{suffix}"
    elif args.remote_action == "load":
        command = f"PROJECT LOAD {name}"
        if args.upgrade_backup is not None and _project(args.upgrade_backup).upper() == name.upper():
            raise ValueError("Upgrade backup must be a different project")
    else:
        raise ValueError("Unknown project lifecycle command")
    try:
        reply = client.command(command)
    except CGateError as error:
        if args.remote_action != "load" or error.response.status != 408:
            raise
        text = error.response.final.lower()
        if len(error.response.lines) != 1 or not text.startswith("408 operation failed: project load failed "):
            raise
        versions = [v for v in ("dbversion", "schemaversion") if v in text]
        if len(versions) != 1:
            raise
        if not args.upgrade_backup:
            raise NativeCommandError(
                f"{error}. Supply --upgrade-backup PROJECT to back up and upgrade",
                {"upgrade_required": versions[0], "automatic_replay": False}) from None
        return _upgrade_project(client, name, args.upgrade_backup, versions[0])
    if reply.status != 200:
        _unmodeled("project-" + args.remote_action, command, reply.final)
    return reply


def _upgrade_project(client, name, backup, version):
    """Stop on any uncertain outcome. Never repeat LOAD or a transform."""
    copy = f"PROJECT COPY {name} {backup}"
    result = client.command(copy)
    if len(result.lines) != 1 or not re.fullmatch(r"200 OK[.]?", result.final, re.I):
        _unmodeled("project-copy", copy, result.final)
    verb = "PROJECT" if version == "dbversion" else "MIGRATE_SQL"
    command = f"TRANSFORM {verb} {name}"
    reply = client.command(command)
    problem = _transform_reply_problem(reply)
    if reply.status != 200 or problem is not None:
        _unmodeled("project-upgrade", command, problem or reply.final)
    return {"operation": "project-upgrade", "project": name, "backup_project": backup,
            "command": command, "response": reply.final, "automatic_replay": False,
            "load_verified": False}
