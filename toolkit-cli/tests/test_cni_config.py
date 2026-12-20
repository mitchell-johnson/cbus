"""No LAN access: synthetic CCP frames, loopback peer, local C-Gate stub."""
import argparse
import binascii
import io
import json
import os
import socket
import threading
from dataclasses import replace
from unittest.mock import patch

import pytest

from cbus_toolkit import cni_config as cni
from cbus_toolkit import cli
from cbus_toolkit.cni_codec import site_encoder
from tests.test_cgate import peer

MAC = "02:00:00:00:00:01"
ZERO = "0.0.0.0"
TARGET = dict(ip="192.0.2.20", netmask="255.255.255.0", gateway="192.0.2.1", port=10001)
BEFORE = cni.Device(MAC, "00000001.0001", ZERO, ZERO, ZERO, 10001, 255, 0, 1, 1, ZERO, b"1234", "1.2.3")
AFTER = replace(BEFORE, **TARGET, source=TARGET["ip"])
QUERY = bytes.fromhex("cb80000061626364010001010102010301040105010701080109010b010c011d800102ad87")
WRITE = bytes.fromhex("cb8000006162636483040602000000000180021e31323334"
                      "2ea5562fa806bf87e74c4ca01387c91a6a05fd707aa588267f338001027724")


def args(**kw):
    return argparse.Namespace(**dict(dict(action="provision-cni", bind="192.0.2.3",
        timeout=0.08, mac=MAC, apply=None, **TARGET), **kw))


def frame(body):
    part = bytes.fromhex(body + "80010002")
    return b"\xcb\x81\0\x001234" + part + binascii.crc_hqx(part, 0xfa50).to_bytes(2, "big")


FIELDS = ("8100000101810100010181020003010203810300010181040006020000000001"
          "8105000400001001810700040000000081080004000000008109000400000000"
          "810b00022711810c0001ff811d000100")


def test_read_and_write_framing():
    with patch("secrets.token_bytes", return_value=b"abcd"):
        assert cni.query() == QUERY
    assert cni.decode(frame(FIELDS), ZERO) == BEFORE
    assert cni.checked(bytes.fromhex("0101010b011d")).hex() == "0101010b011d80010247ff"
    packets = []

    def capture(sequence, data):
        assert sequence == b"1234"
        packets.append(data)
        return bytes(len(data))

    wire = cni.write_packet(BEFORE, TARGET, capture)
    assert wire[8:24] == WRITE[8:24]
    assert packets[0][:-5].hex() == "820704c0000214820804ffffff00820904c0000201"
    cni.write_packet(AFTER, dict(TARGET, port=10002), capture)
    assert packets[1][:-5].hex() == "820b022712"


@pytest.mark.parametrize("bad", [
    frame(FIELDS)[:-1], frame(FIELDS) + b"x", frame(FIELDS + "8101000101"),
    frame(FIELDS.replace("8101000101", "8101000103")), frame(FIELDS[:-10]),
    frame(FIELDS.replace("81070004", "81070104")), frame(FIELDS.replace("81080004", "81080003")),
    frame(FIELDS.replace("8104000602", "8104000601")), frame(FIELDS[:-2]),
    frame(FIELDS)[:-2] + b"xx",
])
def test_invalid_packets(bad):
    with pytest.raises(ValueError):
        cni.decode(bad, ZERO)


@pytest.mark.parametrize("bad", [
    dict(bind="192.0.3.5"), dict(mac=""), dict(ip="192.0.2.0"), dict(ip="192.0.2.255"), dict(ip="192.0.2.3"),
    dict(gateway="192.0.3.1"), dict(netmask="255.0.255.0"),
    dict(netmask="0.0.0.255"), dict(port=1024), dict(port=65536), dict(ip=ZERO),
])
def test_invalid_static_target_never_scans(bad):
    with pytest.raises(ValueError):
        cni.commission(args(**bad), None, None)


class Socket:
    def __init__(self):
        self.writes = []

    def sendto(self, data, endpoint):
        self.writes.append(data)
        return len(data)


def run(fake, configuration, *scans):
    with patch.object(cni, "scan", side_effect=scans), patch.object(cni.time, "sleep"):
        return cni.commission(configuration, fake, ("255.255.255.255", 20050),
                              lambda seq, msg: bytes(len(msg)))


def test_reviewed_write_and_verification():
    sock = Socket()
    plan, status = run(sock, args(), ([BEFORE], 0))
    assert status == 0 and not sock.writes and not plan["verified"]
    assert "sequence" not in plan["before"]
    result, status = run(sock, args(apply=plan["plan_id"]),
                         ([replace(BEFORE, sequence=b"next")], 0), ([], 1), ([AFTER], 0))
    assert status == 0 and result["verified"] and len(sock.writes) == 1
    assert sock.writes[0][20:24] == b"next"
    assert result["endpoint"] == "192.0.2.20:10001"
    for action in ["provision-cni", "verify-cni"]:
        assert run(sock, args(action=action), ([AFTER], 0))[1] == 0
    assert run(sock, args(action="verify-cni"), ([BEFORE], 0))[1] == 1
    assert len(sock.writes) == 1


@pytest.mark.parametrize("scan", [
    ([], 0), ([BEFORE, BEFORE], 0), ([BEFORE], 1),
    ([replace(BEFORE, active=1)], 0), ([replace(BEFORE, variant=99)], 0),
    ([replace(BEFORE, serial="00000000.0000")], 0),
    ([BEFORE, replace(AFTER, mac="02:00:00:00:00:02")], 0),
])
def test_preflight_fails_closed(scan):
    sock = Socket()
    plan, _ = run(sock, args(), ([BEFORE], 0))
    with pytest.raises(ValueError):
        run(sock, args(apply=plan["plan_id"]), scan)
    assert not sock.writes


@pytest.mark.parametrize("after", [
    ([], 0), ([BEFORE], 0), ([replace(AFTER, serial="changed")], 0),
    ([replace(AFTER, source=ZERO)], 0), OSError("connection lost"),
])
def test_no_replay_after_ambiguous_result(after):
    sock = Socket()
    plan, _ = run(sock, args(), ([BEFORE], 0))
    result, status = run(sock, args(apply=plan["plan_id"]), ([BEFORE], 0), after, after, after)
    assert status == 1 and not result["verified"] and result["outcome"] == "uncertain"
    assert len(sock.writes) == 1


def test_database_mac_resolution_before_cgate_io(capsys):
    responses = [[f"[{i}] 200 OK.\r\n".encode()] for i in (1, 2, 3)]
    with peer(responses) as (endpoint, sent), patch.object(cni, "run", return_value=(
            {"devices": [AFTER.public()], "ignored_replies": 0}, 0)):
        assert cli.main(["cgate", "--host", endpoint[0], "--port", str(endpoint[1]),
                         "database", "network-new", "LAB", "254", "Local", "Cni",
                         "mac:" + MAC, "--cni-bind", "192.0.2.3"]) == 0
    assert sent == [b"[1] PROJECT USE LAB\r\n", b"[2] DBCREATENET 254 Local Cni 192.0.2.20:10001\r\n",
                    b"[3] NET LOAD DB\r\n"]
    assert json.loads(capsys.readouterr().out)["status"] == 200


def test_bad_codec_and_no_secret_disclosure(tmp_path):
    jar = tmp_path / "bad.jar"
    jar.write_bytes(b"fixture")
    with pytest.raises(ValueError, match="pinned"):
        with site_encoder(jar, True):
            pytest.fail("unsupported codec accepted")


def test_loopback_read_scan():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as server, \
            socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as client:
        server.bind(("127.0.0.1", 0))
        client.bind(("127.0.0.1", 0))
        server.settimeout(2)
        received = []

        def reply():
            data, sender = server.recvfrom(2048)
            received.append(data)
            for response in [b"garbage", frame(FIELDS)]:
                server.sendto(response, sender)

        thread = threading.Thread(target=reply)
        thread.start()
        devices, ignored = cni.scan(client, server.getsockname(), 0.25)
        thread.join(2)
        assert received[0][8:] == QUERY[8:]
        assert ignored == 1 and devices == [replace(BEFORE, source="127.0.0.1")]


@pytest.mark.skipif(not os.getenv("CBUS_CNI_CODEC"), reason="requires owner's codec and JDK")
def test_owned_codec_vector():
    with patch("sys.stdin", io.StringIO("fixture-only\n")), \
            patch("secrets.token_bytes", return_value=b"abcd"), \
            site_encoder(os.environ["CBUS_CNI_CODEC"], True) as encode:
        assert cni.write_packet(BEFORE, TARGET, encode) == WRITE


class SimulatedCni:
    """Exercise CLI, codec and readback without a physical interface."""
    def __init__(self):
        self.sent = []
        self.pending = []
        self.changed = False

    def __enter__(self):
        return self

    def __exit__(self, *_):
        pass

    def setsockopt(self, *args):
        assert args == (socket.SOL_SOCKET, socket.SO_BROADCAST, 1)

    def bind(self, address):
        assert address == ("192.0.2.3", 20050)

    def settimeout(self, timeout):
        assert 0 < timeout <= 2

    def sendto(self, packet, destination):
        assert destination == ("255.255.255.255", 20050)
        self.sent.append(packet)
        if packet == WRITE:
            assert not self.changed
            self.changed = True
        else:
            assert packet == QUERY
            fields = FIELDS
            if self.changed:
                fields = fields.replace("8107000400000000", "81070004c0000214")
                fields = fields.replace("8108000400000000", "81080004ffffff00")
                fields = fields.replace("8109000400000000", "81090004c0000201")
            self.pending.append((frame(fields), (TARGET["ip"] if self.changed else ZERO, 20050)))
        return len(packet)

    def recvfrom(self, size):
        if self.pending:
            return self.pending.pop(0)
        raise TimeoutError


def test_interface_end_to_end_python(capsys, monkeypatch):
    monkeypatch.delenv("CBUS_CNI_CODEC", raising=False)
    simulated = SimulatedCni()
    monkeypatch.setattr(socket, "socket", lambda *_: simulated)
    monkeypatch.setattr(cni.time, "sleep", lambda _: None)
    monkeypatch.setattr("secrets.token_bytes", lambda _: b"abcd")
    route = ["--bind", "192.0.2.3", "--mac", MAC]
    settings = route + ["--ip", TARGET["ip"], "--gateway", TARGET["gateway"],
                        "--netmask", TARGET["netmask"]]

    def invoke(action, options):
        assert cli.main(["interface", action] + options) == 0
        out, err = capsys.readouterr()
        assert "fixture-only" not in out + err
        return json.loads(out)

    assert invoke("inspect-cni", route)["devices"][0]["ip"] == ZERO
    plan = invoke("provision-cni", settings)
    assert not plan["write_sent"]
    monkeypatch.setattr("sys.stdin", io.StringIO("fixture-only\n"))
    result = invoke("provision-cni", settings + ["--apply", plan["plan_id"], "--password-stdin"])
    assert result["write_sent"] and result["verified"]
    assert invoke("verify-cni", settings)["endpoint"] == "192.0.2.20:10001"
    assert simulated.sent == [QUERY, QUERY, QUERY, WRITE, QUERY, QUERY]


def test_discovery_cap_and_malformed_mac_fail_closed():
    with pytest.raises(ValueError):
        cni.mac_address("ff:ff:ff:ff:ff:ff")
    with pytest.raises(ValueError):
        cni.mac_address("00:00:00:00:00:00")
    with pytest.raises(ValueError):
        cni.mac_address("02:00:00")
    simulated = SimulatedCni()
    simulated.pending = [(b"bad", ("192.0.2.40", 20050))] * 256
    with patch("secrets.token_bytes", return_value=b"abcd"), pytest.raises(ValueError, match="limit"):
        cni.scan(simulated, ("255.255.255.255", 20050), 2)


def test_unicast_verification_follows_new_ip():
    original = replace(BEFORE, ip="192.0.2.40", source="192.0.2.40")
    destination = (original.ip, 20050)
    sock = Socket()
    with patch.object(cni, "scan", side_effect=[([original], 0), ([original], 0), ([AFTER], 0)]) as scan, \
            patch.object(cni.time, "sleep"):
        plan, _ = cni.commission(args(), sock, destination)
        result, status = cni.commission(args(apply=plan["plan_id"]), sock, destination,
                                        lambda seq, msg: bytes(len(msg)))
    assert status == 0 and result["verified"] and len(sock.writes) == 1
    assert scan.call_args.args[1] == (AFTER.ip, 20050)


def test_python_encoder_without_java():
    with patch("sys.stdin", io.StringIO("fixture-only\n")), \
            patch("secrets.token_bytes", return_value=b"abcd"), \
            site_encoder(None, True) as encode:
        assert cni.write_packet(BEFORE, TARGET, encode) == WRITE


@pytest.mark.skipif(not os.getenv("CBUS_CNI_CODEC"), reason="requires owner's codec and JDK")
@pytest.mark.parametrize("password", ["", "fixture-only", "x" * 255])
def test_python_interoperability(password):
    with patch("sys.stdin", io.StringIO((password + "\n") * 2)), \
            site_encoder(None, True) as native, site_encoder(os.environ["CBUS_CNI_CODEC"], True) as vendor:
        for sequence, size in [(bytes(4), 10), (b"abcd", 31), (b"\xff"*4, 250)]:
            data = bytes(range(size))
            assert native(sequence, data) == vendor(sequence, data)


def test_extended_setting_write_and_readback():
    extra = "810e00034c6162" "8111000101" "811200020123" "811f000109"
    before = cni.decode(frame(FIELDS + extra), ZERO)
    assert before.settings == {"description": "Lab", "send_keepalives": 1,
                               "default_rto": 291, "send_delay": 9}
    assert before.firmware == "1.2.3"
    assert before.public()["catalogue"] == "5500CN2"
    after = replace(AFTER, settings=dict(before.settings, description="New", send_delay=5),
                    firmware=before.firmware)
    opts = dict(description="New", setting=["send_delay=5"])
    sock = Socket()
    plan, _ = run(sock, args(**opts), ([before], 0))
    assert plan["changes"]["send_delay"] == 5
    result, status = run(sock, args(**opts, apply=plan["plan_id"]), ([before], 0), ([after], 0))
    assert status == 0 and result["verified"] and len(sock.writes) == 1
    assert run(sock, args(action="verify-cni", **opts), ([replace(after, settings=before.settings)], 0))[1] == 1


@pytest.mark.parametrize("options", [dict(description="a"*128), dict(description="x\n"),
    dict(setting=["send_delay=256"]), dict(setting=["send_keepalives=2"]),
    dict(setting=["unit=1"]), dict(setting=["default_rto=1", "default_rto=1"]),
    dict(setting=["dhcp=1"]), dict(setting=["send_length=1"])])
def test_invalid_or_unsupported_options(options):
    with pytest.raises(ValueError):
        run(Socket(), args(**options), ([BEFORE], 0))


@pytest.mark.parametrize("fail", [False, True])
def test_commission_network_cli(capsys, fail):
    replies = [[f"[{i}] 200 OK.\r\n".encode()] for i in range(1, 7)]
    if fail:
        replies = replies[:3] + [[b"[4] 400 Load failed\r\n"]]
    else:
        replies += [[b"[7] 302-Units=16, 17\r\n[7] 200 OK.\r\n"],
                    [b"[8] 120-address=16 output_units=1 clocks_enabled=1 clocks_active=1 burdens_enabled=0\r\n[8] 200 OK.\r\n"]]
    with peer(replies) as (endpoint, sent), patch.object(cni, "run", return_value=(
            {"devices": [AFTER.public()], "ignored_replies": 0}, 0)):
        argv = ["cgate", "--host", endpoint[0], "--port", str(endpoint[1]), "commission-cni",
                "LAB", "254", "Local", "--mac", MAC, "--cni-bind", "192.0.2.3",
                "--new-project", "--scan"]
        assert cli.main(argv) == 0
        plan = json.loads(capsys.readouterr().out)
        assert sent == [] and plan["endpoint"] == "192.0.2.20:10001"
        assert cli.main(argv + ["--apply", plan["plan_id"]]) == int(fail)
        result = json.loads(capsys.readouterr().out)
        assert result["complete"] is not fail
    assert sent[0] == b"[1] PROJECT NEW LAB\r\n"
    if fail:
        assert len(sent) == 4 and result["stage"] == "create_network"
    else:
        assert len(sent) == 8 and result["units"] == [16, 17]
        assert result["clocks"]


def test_full_advanced_frame_and_operand():
    values = {14: b"Lab", 15: b"\x00", 16: b"5500CN2 ", 17: b"\x01",
              **{i: bytes.fromhex("0123") for i in range(18, 29)},
              30: b"\x05\x05\x00", 31: b"\x01", 32: b"\x0d", 33: b"\x02"}
    extension = b"".join(bytes((129, k, 0, len(v))) + v for k, v in values.items())
    device = cni.decode(frame(FIELDS + extension.hex()), ZERO)
    assert device.settings["pci_firmware"] == "5.5.0"
    assert device.settings["model"].strip() == "5500CN2"
    assert device.settings["manufacturer"] == 0
    options = cni.extended_target(args(description="x"*127, setting=[
        f"{name}=0" for name in cni.OPTIONS.values()]))
    payloads = []

    def capture(sequence, body):
        payloads.append(body)
        return bytes(len(body))

    cni.write_packet(device, {**TARGET, **options}, capture)
    expected = bytes.fromhex("820704c0000214820804ffffff00820904c0000201820e7f") + b"x"*127
    expected += b"".join(bytes((130, i, len(v))) + bytes(len(v))
                        for i, v in values.items() if i == 17 or 18 <= i <= 28 or i >= 31)
    assert payloads == [cni.checked(expected)]
    with pytest.raises(ValueError, match="firmware"):
        run(Socket(), args(setting=["send_delay=4"]), ([replace(device, firmware="0.1.2")], 0))


def test_network_clock_failure_stops_completion(capsys):
    replies = [[f"[{i}] 200 OK.\r\n".encode()] for i in range(1, 6)]
    replies += [[b"[6] 302-Units=16\r\n[6] 200 OK.\r\n"], [b"[7] 200 OK.\r\n"]]
    with peer(replies) as (endpoint, sent), patch.object(cni, "run", return_value=(
            {"devices": [AFTER.public()], "ignored_replies": 0}, 0)):
        argv = ["cgate", "--host", endpoint[0], "--port", str(endpoint[1]), "commission-cni",
                "LAB", "254", "Local", "--mac", MAC, "--cni-bind", "192.0.2.3", "--scan"]
        assert cli.main(argv) == 0
        plan = json.loads(capsys.readouterr().out)
        assert cli.main(argv + ["--apply", plan["plan_id"]]) == 1
        result = json.loads(capsys.readouterr().out)
        assert result["stage"] == "clocks" and not result["complete"]
