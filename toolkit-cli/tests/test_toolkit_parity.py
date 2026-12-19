"""Toolkit 1.18 reply handling on an in-memory C-Gate connection."""
import json
from unittest.mock import patch

import pytest

from cbus_toolkit.cli import main


def run_cli(capsys, args, replies, delay=0, status=0):
    clock = 0
    chunks = iter(["201 Service ready", *replies])
    with patch("cbus_toolkit.cgate.socket.create_connection") as connect, \
            patch("cbus_toolkit.cgate.time") as timer:
        sock = connect.return_value
        timer.monotonic.side_effect = lambda: clock

        def receive(size):
            nonlocal clock
            if sock.sendall.called:
                clock += delay
            return (next(chunks) + "\r\n").encode()

        sock.recv.side_effect = receive
        code = main(["cgate", "--host", "fixture.invalid", *args.split()])
        captured = capsys.readouterr()
        assert code == status, captured
        commands = [c.args[0].decode().strip().split(" ", 1)[1]
                    for c in sock.sendall.call_args_list]
        return commands, json.loads(captured.err or captured.out)


def test_apiver_catalogue(capsys):
    _, result = run_cli(capsys, "apiver", [
        "[1] 138-event=2.1", "[1] 138-cmd-syntax=1.0", "[1] 138 legacy-marpa=1.0"])
    assert result["versions"] == {"event": "2.1", "cmd-syntax": "1.0", "legacy-marpa": "1.0"}
    assert result["protocol_reply"] == "legacy-marpa=1.0"


@pytest.mark.parametrize("first", ["138-broken", "138-x=2.1", "408-error"])
def test_bad_catalogue(capsys, first):
    run_cli(capsys, "apiver", ["[1] " + first, "[1] 138 x=1.0"], status=1)


SYNC = ["[1] 120-Net Sync: started at noon", "[1] 120-Units at: 4",
        "[1] 120-Unit error count: 0", "[1] 120-Unit errors at: ", "[1] 200 OK."]


def test_progress_extends_sync(capsys):
    commands, _ = run_cli(capsys, "network sync 254 --fast", SYNC, delay=15)
    assert commands == ["NET SYNC 254 fast 2"]
    run_cli(capsys, "--timeout 10 network sync 254", SYNC, delay=3, status=1)


@pytest.mark.parametrize("command", ["project save TEST", "project repair TEST",
                                    "database get-xml //TEST/254"])
def test_long_operations(capsys, command):
    run_cli(capsys, command, ["[1] 200 OK."], delay=12)


@pytest.mark.parametrize("action,error", [
    ("sync", "MMI failure"), ("sync", "already in progress"),
    ("unravel", "FAILED: another operation in progress")])
def test_progress_failure(capsys, action, error):
    replies = (SYNC[:-1] if action == "sync" else []) + ["[1] 120-" + error, "[1] 200 OK."]
    _, result = run_cli(capsys, "network " + action + " 254", replies, status=1)
    assert not result["cgate_accepted"]


@pytest.mark.parametrize("field", ["kfi2=1", "kfiINVALID", "kfi80=1"])
def test_kfiget_final(capsys, field):
    run_cli(capsys, "label kfiget 254/56 8", ["[1] 300 " + field], status=1)


@pytest.mark.parametrize("args,wire", [
    ("stop TEST", "PROJECT STOP TEST"), ("directory", "PROJECT DIR ALL"),
    ("close TEST --force", "PROJECT CLOSE TEST /force"),
    ("close TEST --strict", "PROJECT CLOSE TEST /strict")])
def test_project_commands(capsys, args, wire):
    commands, _ = run_cli(capsys, "project " + args, ["[1] 200 OK."])
    assert commands == [wire]


@pytest.mark.parametrize("reason,verb", [("DBVersion", "PROJECT"), ("SchemaVersion", "MIGRATE_SQL")])
def test_upgrade(capsys, reason, verb):
    failure = "[1] 408 Operation failed: Project load failed " + reason
    args = "project load TEST --upgrade-backup SAFE"
    commands, result = run_cli(capsys, args, [failure, "[2] 200 OK.", "[3] 200 OK."])
    assert commands == ["PROJECT LOAD TEST", "PROJECT COPY TEST SAFE", "TRANSFORM " + verb + " TEST"]
    assert result["backup_project"] == "SAFE"
    commands, _ = run_cli(capsys, args, [failure, "[2] 408 Operation failed"], status=1)
    assert len(commands) == 2
    commands, _ = run_cli(capsys, "project load TEST", [failure], status=1)
    assert commands == ["PROJECT LOAD TEST"]


def test_tree_xml_joins_only_347_rows(capsys):
    _, result = run_cli(capsys, "network tree 254 --xml", [
        "[1] 347-<Net", "[1] 120-working", "[1] 347-work/>", "[1] 344 End of XML"])
    assert result["xml"] == "<Network/>"
    assert result["status"] == 344
    _, result = run_cli(capsys, "network tree 254 --xml", [
        "[1] 401 Bad object or device ID"], status=1)
    assert result["xml"] == "" and not result["cgate_accepted"]


def test_ambiguous_backup_never_starts_upgrade(capsys):
    commands, _ = run_cli(capsys, "project load TEST --upgrade-backup SAFE", [
        "[1] 408 Operation failed: Project load failed DBVersion",
        "[2] 408-copy failed", "[2] 200 OK."], status=1)
    assert len(commands) == 2
