"""CNI2 configuration on the local IPv4 segment, separate from the PCI socket."""
from __future__ import annotations

import binascii
import hashlib
import ipaddress
import json
import os
import re
import secrets
import socket
import time
from dataclasses import asdict, dataclass, field

from .cni_discovery import DISCOVERY_PORT, _ipv4, _port, _timeout

# CCP parameter IDs from IP Utility 1.5.0.3. Class 1 has no DHCP field.
SIZES = {0: 1, 1: 1, 2: 3, 3: 1, 4: 6, 5: 4, 7: 4, 8: 4, 9: 4, 11: 2, 12: 1, 29: 1}
WRITABLE = {"ip": 7, "netmask": 8, "gateway": 9, "port": 11}
# Property widths and access from the IP Utility CNI2 descriptor.
TIMERS = ("default_rto", "minimum_rto", "maximum_rto", "delayed_ack_timeout",
          "connection_timeout", "fin_wait_2_timeout", "time_wait_timeout",
          "keepalive_timeout", "keepalive_retry", "max_retransmits", "max_keepalives")
SEND = ("send_delay", "send_delimiter", "send_length")
OPTIONS = {17: "send_keepalives", **dict(enumerate(TIMERS, 18)), **dict(enumerate(SEND, 31))}
EXTRA = {14: "description", 15: "manufacturer", 16: "model", **OPTIONS, 30: "pci_firmware"}
WIDTHS = {15: 1, 16: 8, 30: 3, **{k: 2 if name in TIMERS else 1 for k, name in OPTIONS.items()}}
WRITABLE["description"] = 14
WRITABLE.update({name: k for k, name in OPTIONS.items()})
CHECK = bytes.fromhex("800102")
RESULT_CHECK = bytes.fromhex("80010002")


def mac_address(text):
    if not re.fullmatch(r"(?:[0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}", text):
        raise ValueError("Use six colon-separated MAC octets")
    raw = bytes.fromhex(text.replace(":", ""))
    if not any(raw) or raw[0] & 1:
        raise ValueError("A nonzero unicast MAC is required")
    return raw.hex(":")


def checksum(data):
    return binascii.crc_hqx(data, 0xFA50).to_bytes(2, "big")


def checked(body):
    return body + CHECK + checksum(body + CHECK)


def request(body):
    return b"\xcb\x80\0\0" + secrets.token_bytes(4) + checked(body)


def query(extra=()):
    return request(b"".join(bytes((1, param)) for param in (*SIZES, *extra)))


def version(raw):
    return ".".join(map(str, raw))


def parse_extra(key, raw):
    if key == 14:
        if len(raw) > 127:
            raise ValueError("Oversize description")
    elif key not in WIDTHS or len(raw) != WIDTHS[key]:
        raise ValueError("Invalid CCP extension field")
    if key in (14, 16):
        return raw.rstrip(b"\0").decode("ascii")
    if key == 30:
        return version(raw)
    if key == 17 and raw[0] > 1:
        raise ValueError("Invalid keepalive flag")
    return int.from_bytes(raw, "big")


def extended_target(args):
    options = {}
    description = getattr(args, "description", None)
    if description is not None:
        if not re.fullmatch(r"[ -~]{0,127}", description):
            raise ValueError("Description must contain at most 127 printable ASCII characters")
        options["description"] = description
    for pair in getattr(args, "setting", None) or ():
        name, _, value = pair.partition("=")
        if name not in OPTIONS.values() or name in options or not re.fullmatch("[0-9]{1,5}", value):
            raise ValueError("Use each supported --setting NAME=VALUE once with a decimal integer")
        maximum = 1 if name == "send_keepalives" else 65535 if name in TIMERS else 255
        if int(value) > maximum:
            raise ValueError(f"{name} must be within 0..{maximum}")
        options[name] = int(value)
    return options


@dataclass(frozen=True)
class Device:
    mac: str
    serial: str
    ip: str
    netmask: str
    gateway: str
    port: int
    unit: int
    active: int
    password_status: int
    variant: int
    source: str
    # The peer's sequence belongs to this reply, not a persistent identifier.
    sequence: bytes = field(repr=False)

    firmware: str = "0.0.0"
    settings: dict = field(default_factory=dict)

    def public(self):
        result = asdict(self)
        del result["sequence"]
        result["catalogue"] = {1: "5500CN2", 2: "5100CN2"}.get(self.variant)
        return result


def decode(packet, source):
    """Require a complete, checksummed read response for a CNI2."""
    if len(packet) < 14 or packet[:4] != b"\xcb\x81\0\0":
        raise ValueError("Unknown CCP reply header")
    if packet[-6:-2] != RESULT_CHECK or checksum(packet[8:-2]) != packet[-2:]:
        raise ValueError("Missing or invalid CCP response checksum")
    pos, end = 8, len(packet) - 6
    values, settings, seen = {}, {}, set()
    while pos < end:
        if pos + 4 > end or packet[pos] != 0x81:
            raise ValueError("Expected a CCP read result")
        _, key, result, length = packet[pos:pos+4]
        pos += 4
        if key in seen or pos + length > end:
            raise ValueError("Duplicate or truncated CCP result")
        seen.add(key)
        if key in EXTRA:
            if not result:
                settings[EXTRA[key]] = parse_extra(key, packet[pos:pos+length])
            pos += length
            continue
        if result or length != SIZES.get(key):
            raise ValueError(f"Invalid or unavailable CCP field {key}")
        values[key] = packet[pos:pos+length]
        pos += length
    if not SIZES.keys() <= values.keys() or values[1] != b"\x01":
        raise ValueError("Incomplete or non-CNI2 response")
    serial = int.from_bytes(values[5], "big")
    return Device(
        mac_address(values[4].hex(":")), f"{serial >> 12:08d}.{serial & 4095:04d}",
        *(str(ipaddress.IPv4Address(values[k])) for k in (7, 8, 9)),
        int.from_bytes(values[11], "big"), values[12][0], values[29][0],
        values[0][0], values[3][0], source, packet[4:8], version(values[2]), settings,
    )


def scan(sock, destination, timeout, extra=()):
    outgoing = query(extra)
    if sock.sendto(outgoing, destination) != len(outgoing):
        raise OSError("Short discovery write")
    deadline = time.monotonic() + timeout
    devices, ignored = [], 0
    for _ in range(256):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        sock.settimeout(remaining)
        try:
            packet, (source, port) = sock.recvfrom(2049)
        except TimeoutError:
            break
        if packet == outgoing:
            continue
        if port != destination[1] or len(packet) > 2048:
            ignored += 1
            continue
        try:
            device = decode(packet, source)
        except ValueError:
            ignored += 1
            continue
        devices.append(device)
    else:
        raise ValueError("Incomplete CCP scan at datagram limit")
    return devices, ignored


def desired(args):
    ip = ipaddress.IPv4Address(args.ip)
    mask = ipaddress.IPv4Address(args.netmask)
    network = ipaddress.IPv4Network((str(ip), str(mask)), strict=False)
    if mask != network.netmask or not 1 <= network.prefixlen <= 30:
        raise ValueError("Expected a contiguous IPv4 netmask with usable hosts")
    adapter = ipaddress.IPv4Address(args.bind)
    if adapter not in network or adapter in (network.network_address, network.broadcast_address):
        raise ValueError("Bind a local host on the target subnet for verification")
    gateway = ipaddress.IPv4Address(args.gateway)
    for host in (ip, gateway) if int(gateway) else (ip,):
        if (host not in network or host in (network.network_address, network.broadcast_address)
                or host.is_multicast or host.is_loopback or host.is_reserved
                or host.packed[0] == 0 or str(host) == args.bind):
            raise ValueError("Use distinct usable addresses on the target subnet, excluding the local host")
    if gateway == ip:
        raise ValueError("The CNI and gateway must have different addresses")
    if args.port is not None and _port(args.port, "CNI TCP port") < 1025:
        raise ValueError("CNI TCP port must be 1025..65535")
    return dict(ip=str(ip), netmask=str(mask), gateway=str(gateway), port=args.port)


def select(devices, mac, ip):
    matches = [d for d in devices if d.mac == mac]
    if len(matches) != 1:
        raise ValueError(f"Expected one CNI2 reply for the selected MAC, received {len(matches)}")
    if any(d.mac != mac and ip in (d.source, d.ip) for d in devices):
        raise ValueError("Another CNI2 reports the requested IP")
    return matches[0]


def changes(device, target):
    return {k: v for k, v in target.items() if v != getattr(device, k, device.settings.get(k))}


def write_packet(device, target, encode):
    body = bytearray()
    for key, value in changes(device, target).items():
        if key == "description":
            raw = value.encode("ascii")
        elif key in OPTIONS.values():
            raw = value.to_bytes(WIDTHS[WRITABLE[key]], "big")
        elif key == "port":
            raw = value.to_bytes(2, "big")
        else:
            raw = ipaddress.IPv4Address(value).packed
        body.extend(bytes((0x82, WRITABLE[key], len(raw))) + raw)
    if not body:
        raise ValueError("Empty configuration write")
    return encrypted_packet(device, bytes(body), encode)


def encrypted_packet(device, body, encode):
    if len(body) > 246:
        raise ValueError("CCP encrypted request exceeds operand size")
    cipher = encode(device.sequence, checked(body))
    if len(cipher) != len(body) + 5:
        raise ValueError("Unexpected length from C-Gate codec")
    match = bytes.fromhex("830406") + bytes.fromhex(device.mac.replace(":", ""))
    return request(match + bytes((0x80, 2, len(cipher)+4)) + device.sequence + cipher)


def matches(device, target):
    return not changes(device, target) and device.source == target["ip"]


def commission(args, sock, destination, encoder=None):
    mac = mac_address(args.mac) if args.mac is not None else None
    target = None if args.action == "inspect-cni" else desired(args)
    options = extended_target(args)
    extra = sorted(EXTRA) if getattr(args, "details", False) else sorted(WRITABLE[k] for k in options)
    devices, ignored = scan(sock, destination, args.timeout, extra)
    if target is None:
        return {"devices": [d.public() for d in devices if not mac or d.mac == mac],
                "ignored_replies": ignored, "write_sent": False}, 0
    device = select(devices, mac, target["ip"])
    if options.keys() - device.settings.keys():
        raise ValueError("CNI did not return all requested settings")
    if options.keys() & set(SEND) and tuple(map(int, device.firmware.split("."))) < (0, 1, 3):
        raise ValueError("Send settings require firmware 0.1.3 or newer")
    target.update(options)
    if target["port"] is None:
        target["port"] = device.port
    if not 1025 <= target["port"] <= 65535:
        raise ValueError("Supply a usable TCP port explicitly")
    result = {"before": device.public(), "target": target, "changes": changes(device, target),
              "write_sent": False, "ignored_replies": ignored, "verified": matches(device, target)}
    if args.action == "verify-cni" or not result["changes"]:
        if result["verified"]:
            result["endpoint"] = f"{device.ip}:{device.port}"
        return result, 0 if result["verified"] else 1
    if device.active != 0:
        raise ValueError("CNI is active or status unknown. Disconnect its clients before provisioning")
    if device.variant not in (1, 2):
        raise ValueError("Unsupported CNI2 variant")
    if ignored:
        raise ValueError("Unrecognised replies on the commissioning segment. Isolate the target")
    scope = [args.bind, destination, device.public(), target]
    token = hashlib.sha256(json.dumps(scope, sort_keys=True).encode()).hexdigest()
    result["plan_id"] = token
    if not args.apply:
        return result, 0
    if not secrets.compare_digest(args.apply, token):
        raise ValueError("Plan mismatch. Inspect the device again before applying")
    if encoder is None:
        raise ValueError("An authorised C-Gate codec is required")
    packet = write_packet(device, target, encoder)
    # Never replay a write, even after an ambiguous send or lost acknowledgement.
    result.update(write_sent=None, outcome="uncertain", verified=False)
    try:
        if sock.sendto(packet, destination) != len(packet):
            raise OSError("Short configuration write")
        result["write_sent"] = True
        # A unicast readback must follow the CNI to its new address.
        if destination[0] in (device.source, device.ip):
            destination = (target["ip"], destination[1])
        time.sleep(5)
        for _ in range(3):
            found, skipped = scan(sock, destination, args.timeout, extra)
            result["ignored_replies"] += skipped
            if not any(d.mac == mac for d in found):
                continue
            after = select(found, mac, target["ip"])
            result["after"] = after.public()
            if (after.serial, after.variant) != (device.serial, device.variant):
                raise ValueError("CNI identity changed during verification")
            if matches(after, target):
                result.update(verified=True, outcome="verified", endpoint=f"{after.ip}:{after.port}")
                return result, 0
    except (OSError, ValueError, KeyboardInterrupt) as exc:
        result["error"] = str(exc) or "Verification interrupted"
    result["recovery"] = "Run verify-cni on the target subnet. Do not repeat the write automatically."
    return result, 1


def register(operations):
    for name, help_text in (
        ("password-cni", "Plan or set a CNI2 password using the current site credential"),
        ("firmware-cni", "Plan or install a newer CNI2 firmware image"),
        ("inspect-cni", "Read MAC, serial and IP settings from responding CNI2 interfaces"),
        ("provision-cni", "Plan a static CNI2 configuration or apply one reviewed plan"),
        ("verify-cni", "Rediscover a CNI2 by MAC and check its network settings without writing"),
    ):
        parser = operations.add_parser(name, help=help_text)
        parser.add_argument("--bind", required=True, help="Local adapter IPv4 address")
        parser.add_argument("--destination", default="255.255.255.255",
                            help="Numeric IPv4 broadcast or unicast destination")
        parser.add_argument("--timeout", type=float, default=2.0, help="Seconds per scan (0..10]")
        parser.add_argument("--mac", required=name != "inspect-cni", help="Six colon-separated octets")
        if name in ("password-cni", "firmware-cni"):
            parser.add_argument("--apply", metavar="PLAN_ID", help="Apply the exact reviewed plan once")
            parser.add_argument("--password-stdin", action="store_true",
                                help="Current password line, then new and confirmation lines for password changes")
            if name == "firmware-cni":
                parser.add_argument("--image", required=True, help="Original CNI2 S-record file")
                parser.add_argument("--loader", required=True, help="IP Utility 1.5.0.3 executable or loader resource")
        elif name == "inspect-cni":
            parser.add_argument("--details", action="store_true", help="Read advanced TCP and device properties")
        else:
            parser.add_argument("--description", help="CNI description, up to 127 printable ASCII characters")
            parser.add_argument("--setting", action="append", metavar="NAME=VALUE",
                                help="Repeat for advanced properties: " + ", ".join(OPTIONS.values()))
            parser.add_argument("--ip", required=True, help="Desired static IPv4 address")
            parser.add_argument("--netmask", required=True, help="Dotted IPv4 netmask")
            parser.add_argument("--gateway", required=True, help="Router address or 0.0.0.0")
            parser.add_argument("--port", type=int, help="TCP port, default preserves current")
        if name == "provision-cni":
            parser.add_argument("--apply", metavar="PLAN_ID", help="Recheck and issue one write")
            parser.add_argument("--codec", help="Optional vendor encoder override (default Python, or CBUS_CNI_CODEC)")
            parser.add_argument("--password-stdin", action="store_true",
                                help="Read one site password line from stdin instead of a terminal prompt")


def run(args):
    from contextlib import nullcontext
    bind = ipaddress.IPv4Address(args.bind)
    destination = _ipv4(args.destination, "CNI destination")
    if bind.is_unspecified or bind.is_multicast or bind.is_reserved:
        raise ValueError("Bind a specific unicast adapter address")
    if ipaddress.IPv4Address(destination).is_multicast or destination == "0.0.0.0":
        raise ValueError("Invalid CNI destination")
    if _timeout(args.timeout) > 10:
        raise ValueError("CNI configuration scan timeout must not exceed ten seconds")
    if bind.is_loopback != ipaddress.IPv4Address(destination).is_loopback:
        raise ValueError("Loopback tests require both addresses on loopback")
    context = nullcontext()
    if args.action == "provision-cni":
        if args.apply is not None:
            codec = args.codec or os.getenv("CBUS_CNI_CODEC")
            if not re.fullmatch("[0-9a-f]{64}", args.apply):
                raise ValueError("Apply requires an exact plan ID")
            from .cni_codec import site_encoder
            context = site_encoder(codec, args.password_stdin)
        elif args.codec or args.password_stdin:
            raise ValueError("Supply codec and credentials only with --apply")
    with context as encoder, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        sock.bind((str(bind), DISCOVERY_PORT))
        if args.action in ("password-cni", "firmware-cni"):
            from .cni_maintenance import maintenance
            return maintenance(args, sock, (destination, DISCOVERY_PORT))
        return commission(args, sock, (destination, DISCOVERY_PORT), encoder)


def resolve_network(args):
    """Resolve a reviewed MAC to a currently advertised endpoint before C-Gate I/O."""
    if args.interface_type != "Cni" or not args.interface_address.startswith("mac:"):
        if args.cni_bind is not None:
            raise ValueError("--cni-bind requires Cni mac:XX:XX:XX:XX:XX:XX")
        return args.interface_address
    if not args.cni_bind:
        raise ValueError("Cni mac: addressing requires --cni-bind")
    selected = resolve_device(args.cni_bind, args.interface_address[4:])
    return f"{selected['ip']}:{selected['port']}"


def resolve_device(bind, mac):
    from argparse import Namespace
    mac = mac_address(mac)
    result, _ = run(Namespace(action="inspect-cni", bind=bind,
                              destination="255.255.255.255", mac=None, timeout=2.0))
    devices = result["devices"]
    candidates = [d for d in devices if d["mac"] == mac]
    if len(candidates) != 1 or result["ignored_replies"]:
        raise ValueError("Expected one unambiguous CNI2 response for the requested MAC")
    selected = candidates[0]
    address = ipaddress.IPv4Address(selected["ip"])
    if (selected["source"] != selected["ip"] or address.is_unspecified or address.is_multicast
            or address.is_reserved or address.is_loopback or selected["port"] < 1025
            or any(d is not selected and selected["ip"] in (d["ip"], d["source"]) for d in devices)):
        raise ValueError("Unverified or conflicting endpoint. Provision and verify the CNI2 first")
    return selected
