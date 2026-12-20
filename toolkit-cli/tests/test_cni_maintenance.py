"""Local-only CNI maintenance fixtures. No production equipment or credentials."""
import hashlib
import io
import json
from dataclasses import replace
from unittest.mock import patch

import pytest

from cbus_toolkit import cli, cni_config as cni, cni_maintenance as m
from cbus_toolkit.cni_t32 import encode
from tests.test_cni_config import AFTER, MAC, SimulatedCni

DEVICE = replace(AFTER, firmware="2.0.1")
BASE = ["--bind", "192.0.2.3", "--mac", MAC]
PEER = (DEVICE.ip, 20050)


def record(tag, data):
    raw = bytes([len(data)+1]) + data
    return tag + (raw + bytes([255 - sum(raw) % 256])).hex().upper().encode() + b"\r\n"


IMAGE = (record(b"S0", bytes.fromhex("000001010102010007") + bytes(59))
         + record(b"S2", bytes(18)) + record(b"S8", bytes(3)))


def test_image(tmp_path):
    assert m.inspect_image(IMAGE) == (1, 1, 2, 1, 0, 7)
    for invalid in (b"", IMAGE[:144], IMAGE[:-8], IMAGE.replace(b"S2", b"S1"),
                    IMAGE.replace(b"010102", b"010202"), IMAGE + b"bad"):
        with pytest.raises(ValueError):
            m.inspect_image(invalid)
    path = tmp_path / "wrong.exe"
    path.write_bytes(IMAGE)
    with pytest.raises(ValueError):
        m.loader(path)


class Stream:
    def __init__(self, incoming):
        self.remaining = bytearray(incoming)
        self.sent = []

    def recv(self, n):
        return bytes([self.remaining.pop(0)]) if self.remaining else b""

    def sendall(self, value):
        self.sent.append(value)

    def settimeout(self, timeout):
        assert 0 < timeout <= 30


def test_transfer():
    info = bytes([1, 1, 2, 0, 1, 7])
    stream = Stream(b"\1\0" + info + bytes(7))
    result = {}
    m.transfer(stream, b"token", DEVICE, 7, b"x"*1026, b"loader", result)
    assert stream.sent == [b"\1", b"token", b"\0", b"x"*1024, b"xx", b"\0", b"loader", b"\0"]
    assert not stream.remaining
    for reply in [b"", b"\1\1", b"\1\0" + info[:-1] + b"\2",
                  b"\1\0" + info + b"\x80", b"\1\0" + info + b"\0"]:
        stream = Stream(reply)
        with pytest.raises((OSError, ValueError)):
            m.transfer(stream, b"token", DEVICE, 7, IMAGE, b"loader", {})
        assert stream.sent.count(IMAGE) <= 1 and b"loader" not in stream.sent


def reply(password, body):
    def checked(raw):
        return raw + cni.RESULT_CHECK + cni.checksum(raw + cni.RESULT_CHECK)
    encrypted = encode(hashlib.sha256(password).digest(), b"peer", checked(body))
    return b"\xcb\x81\0\0test" + checked(bytes([128, 2, 0, len(encrypted)+4]) + b"peer" + encrypted)


class Peer(SimulatedCni):
    def sendto(self, packet, destination):
        assert destination == PEER
        self.sent.append(packet)
        return len(packet)


def test_password_cli(capsys, monkeypatch):
    mock = Peer()
    mock.pending = [(reply(b"old", b"\0\3\0"), PEER)]
    monkeypatch.setattr("socket.socket", lambda *_: mock)
    monkeypatch.setattr("sys.stdin", io.StringIO("old\nnew-secret\nnew-secret\n"))
    argv = ["interface", "password-cni"] + BASE
    with patch.object(cni, "scan", return_value=([DEVICE], 0)):
        assert cli.main(argv) == 0
        plan = json.loads(capsys.readouterr().out)
        assert not mock.sent
        assert cli.main(argv + ["--apply", plan["plan_id"], "--password-stdin"]) == 0
        out, err = capsys.readouterr()
        assert "new-secret" not in out + err
        assert json.loads(out)["acknowledged"]
        assert len(mock.sent) == 1 and b"new-secret" not in mock.sent[0]
        assert encode(hashlib.sha256(b"old").digest(), DEVICE.sequence, mock.sent[0][24:-5]) == cni.checked(
            b"\x80\x03\x0anew-secret")


def test_response_integrity():
    packet = reply(b"pw", b"\x80\x05\0\3xyz")
    codec = lambda seq, data: encode(hashlib.sha256(b"pw").digest(), seq, data)
    assert m.response(packet, codec, 5) == b"xyz"
    for bad in (packet[:-1], packet + packet, reply(b"pw", b"\x00\x05\x01"),
                reply(b"pw", b"\x00\x03\0"), reply(b"other", b"\x00\x05\0")):
        with pytest.raises(ValueError):
            m.response(bad, codec, 5)


@pytest.mark.parametrize("mode", ["success", "lost", "stale", "mismatch", "old_version"])
def test_firmware_cli(tmp_path, monkeypatch, capsys, mode):
    image = tmp_path / "image.srec"
    image.write_bytes(IMAGE)
    mock = Peer()
    if mode != "lost":
        mock.pending = [(reply(b"pw", b"\x80\x05\0\3xyz"), PEER)]
    monkeypatch.setattr("socket.socket", lambda *_: mock)
    monkeypatch.setattr("sys.stdin", io.StringIO("pw\n"))
    monkeypatch.setattr(m, "loader", lambda path: b"helper")
    monkeypatch.setattr(m.time, "sleep", lambda _: None)
    stream = Stream(b"\1\0" + bytes([1, 1, 2, 0, 1, 7]) + bytes(6))
    after = replace(DEVICE, firmware="2.1.0")
    reads = [DEVICE, DEVICE, DEVICE] + ([DEVICE]*6 if mode == "old_version" else [after])
    if mode == "stale":
        reads[1] = replace(DEVICE, serial="00000002.0001")
    if mode == "mismatch":
        reads[2] = replace(DEVICE, variant=2)
    argv = ["interface", "firmware-cni", *BASE, "--image", str(image), "--loader", "fixture"]
    from contextlib import nullcontext
    with patch.object(cni, "scan", side_effect=[([d], 0) for d in reads]), \
            patch("socket.create_connection", return_value=nullcontext(stream)) as connect:
        assert cli.main(argv) == 0
        plan = json.loads(capsys.readouterr().out)
        assert not mock.sent and not connect.called
        assert plan["image_sha256"] == hashlib.sha256(IMAGE).hexdigest()
        status = cli.main(argv + ["--apply", plan["plan_id"], "--password-stdin"])
        out, err = capsys.readouterr()
        assert "xyz" not in out + err
        if mode in ("stale", "mismatch"):
            assert status != 0 and not mock.sent and not connect.called
            return
        result = json.loads(out)
        assert len(mock.sent) == 1
        if mode == "lost":
            assert status and not connect.called and result["outcome"] == "uncertain"
            return
        connect.assert_called_once_with((DEVICE.ip, 20051), timeout=10, source_address=(BASE[1], 0))
        assert stream.sent == [b"\1", b"xyz", b"\0", IMAGE, b"\0", b"helper", b"\0"]
        assert result["verified"] == (mode == "success")
        assert status == int(mode != "success")


@pytest.mark.parametrize("lines", ["old\n\n\n", "old\nnew\nwrong\n", "old\nnew\n", "old\n" + "x"*244 + "\n"])
def test_password_input_refused(monkeypatch, capsys, lines):
    mock = Peer()
    monkeypatch.setattr("socket.socket", lambda *_: mock)
    monkeypatch.setattr("sys.stdin", io.StringIO(lines))
    with patch.object(cni, "scan", return_value=([DEVICE], 0)):
        argv = ["interface", "password-cni"] + BASE
        assert cli.main(argv) == 0
        plan = json.loads(capsys.readouterr().out)
        assert cli.main(argv + ["--apply", plan["plan_id"], "--password-stdin"]) != 0
        assert not mock.sent


def test_password_lost_ack(capsys, monkeypatch):
    mock = Peer()
    monkeypatch.setattr("socket.socket", lambda *_: mock)
    monkeypatch.setattr("sys.stdin", io.StringIO("old\nnew\nnew\n"))
    with patch.object(cni, "scan", return_value=([DEVICE], 0)):
        argv = ["interface", "password-cni"] + BASE
        assert cli.main(argv) == 0
        plan = json.loads(capsys.readouterr().out)
        assert cli.main(argv + ["--apply", plan["plan_id"], "--password-stdin"]) == 1
        result = json.loads(capsys.readouterr().out)
        assert result["outcome"] == "uncertain" and not result["acknowledged"]
        assert len(mock.sent) == 1



@pytest.mark.parametrize("device", [
    replace(DEVICE, firmware="1.9.9"), replace(DEVICE, firmware="2.1.0"),
    replace(DEVICE, firmware="3.1.2"), replace(DEVICE, variant=2), replace(DEVICE, active=1),
    replace(DEVICE, source="192.0.2.90"), replace(DEVICE, ip="192.0.2.255", source="192.0.2.255"),
])
def test_refuse_incompatible_firmware(tmp_path, monkeypatch, device):
    image = tmp_path / "image.srec"
    image.write_bytes(IMAGE)
    peer = Peer()
    monkeypatch.setattr("socket.socket", lambda *_: peer)
    argv = ["interface", "firmware-cni", *BASE, "--image", str(image), "--loader", "fixture"]
    with patch.object(m, "loader", return_value=b"loader"), \
            patch.object(cni, "scan", return_value=([device], 0)):
        assert cli.main(argv) != 0
        assert not peer.sent


def test_bad_record_counts():
    header, data, end = IMAGE.splitlines(keepends=True)
    for image in [header + data + record(b"S5", b"\0\3") + end,
                  header + data + header + end, IMAGE.replace(data, data + data)]:
        with pytest.raises(ValueError):
            m.inspect_image(image)
