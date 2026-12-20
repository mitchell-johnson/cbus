"""Single-device, operator-authorised CNI2 maintenance. No automatic replay."""
import hashlib
import io
import ipaddress
import json
from pathlib import Path
import re
import secrets
import socket
import time

from . import cni_config as cni
from .cni_codec import read_password, site_encoder

# IP Utility 1.5.0.3, RT_RCDATA resource 2. Never execute the supplied file.
UTILITY_HASH = "285e33e12077a546ebfc919db2109eebe6158196e973fe746b007f90b70e05ce"
LOADER_HASH = "1fa79f0bb11c6e864b6105e4d11d58583413ebcf063d9fbc38480ea1d7fc68d7"
LIMIT = 8 * 1024 * 1024


def read_file(path):
    path = Path(path)
    if not path.is_file() or not 0 < path.stat().st_size <= LIMIT:
        raise ValueError("Expected a regular file of at most 8 MiB")
    with path.open("rb") as stream:
        data = stream.read(LIMIT + 1)
    if len(data) > LIMIT:
        raise ValueError("Oversize CNI file")
    return data


def digest(data):
    return hashlib.sha256(data).hexdigest()


def loader(path):
    data = read_file(path)
    if digest(data) == UTILITY_HASH:
        data = data[2877612:2878810]
    if digest(data) != LOADER_HASH:
        raise ValueError("Expected IP Utility 1.5.0.3 executable or its original CNI loader resource")
    return data


def inspect_image(image):
    """Check S-record lengths, checksums, address widths and CNI S0 metadata."""
    metadata = None
    data_type = None
    finished = counted = False
    ranges = []
    for line in io.BytesIO(image):
        line = line.removesuffix(b"\n").removesuffix(b"\r")
        if finished or not re.fullmatch(rb"S[012356789][0-9a-fA-F]{8,512}", line):
            raise ValueError("Malformed firmware record")
        kind = int(line[1:2])
        raw = bytes.fromhex(line[2:].decode("ascii"))
        if len(raw) != raw[0] + 1 or sum(raw) % 256 != 255:
            raise ValueError("Invalid S-record length or checksum")
        if metadata is None:
            if kind != 0 or raw[0] < 69 or raw[3] > 15:
                raise ValueError("Missing or unsupported CNI firmware header")
            metadata = tuple(raw[4:10])
        elif kind in (1, 2, 3):
            if counted or data_type not in (None, kind) or raw[0] <= kind + 2:
                raise ValueError("Invalid firmware data record")
            data_type = kind
            start = int.from_bytes(raw[1:kind+2], "big")
            end = start + raw[0] - kind - 2
            if end > 1 << (8 * (kind + 1)):
                raise ValueError("Firmware address overflow")
            ranges.append((start, end))
        elif kind in (5, 6):
            if (counted or not ranges or raw[0] != kind - 2
                    or int.from_bytes(raw[1:-1], "big") != len(ranges)):
                raise ValueError("Invalid firmware record count")
            counted = True
        elif kind in (7, 8, 9) and data_type == 10 - kind and raw[0] == data_type + 2:
            finished = True
        elif kind != 0 or ranges:
            raise ValueError("Unexpected firmware record")
    if not finished or metadata is None or metadata[0] != 1 or metadata[1] not in (1, 2):
        raise ValueError("Expected complete CNI2 firmware for a supported variant")
    ranges.sort()
    if any(a[1] > b[0] for a, b in zip(ranges, ranges[1:])):
        raise ValueError("Overlapping firmware records")
    return metadata


def _items(data):
    if len(data) < 6 or data[-6:-2] != cni.RESULT_CHECK or cni.checksum(data[:-2]) != data[-2:]:
        raise ValueError("Invalid maintenance reply checksum")
    items = {}
    pos, end = 0, len(data)-6
    while pos < end:
        if end-pos < 3:
            raise ValueError("Truncated maintenance reply")
        op, key, status = data[pos:pos+3]
        pos += 3
        size = 0
        if op & 128:
            if pos >= end:
                raise ValueError("Missing result size")
            size = data[pos]
            pos += 1
        index = (op & 127, key)
        if status or index in items or pos+size > end:
            raise ValueError("Device refused operation or returned an invalid reply")
        items[index] = data[pos:pos+size]
        pos += size
    return items


def response(packet, codec, command):
    if packet[:4] != b"\xcb\x81\0\0":
        raise ValueError("Invalid maintenance reply")
    envelope = _items(packet[8:]).get((0, 2), b"")
    if not 4 < len(envelope) <= 255:
        raise ValueError("Missing encrypted maintenance reply")
    result = _items(codec(envelope[:4], envelope[4:]))
    if (0, command) not in result:
        raise ValueError("Missing command acknowledgement")
    return result[0, command]


def transfer(stream, token, device, parameter, image, helper, result):
    """IP Utility TCP handshake and acknowledged application/loader transfers."""
    deadline = time.monotonic() + 300

    def limit():
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("CNI transfer deadline exceeded")
        stream.settimeout(min(30, remaining))

    def send(raw):
        limit()
        stream.sendall(raw)

    def receive(count):
        data = bytearray()
        while len(data) < count:
            limit()
            part = stream.recv(count-len(data))
            if not part:
                raise OSError("CNI closed firmware stream")
            data.extend(part)
        return bytes(data)

    def ack(final=False):
        for _ in range(256):
            value = receive(1)[0]
            if value > 127:
                raise ValueError("CNI refused firmware data")
            if value == 0 or not final:
                return
        raise ValueError("No final firmware acknowledgement")

    send(b"\1")
    if receive(1) != b"\1":
        raise ValueError("Unsupported transfer protocol")
    send(token)
    if receive(1) != b"\0":
        raise ValueError("CNI refused transfer token")
    identity = receive(6)
    if identity[:5] != bytes([1, device.variant, *map(int, device.firmware.split("."))]):
        raise ValueError("CNI identity or version changed")
    if identity[5] != parameter:
        raise ValueError("Parameter version differs. Use the vendor utility to review the reset")
    send(b"\0")
    for stage, content in (("application", image), ("loader", helper)):
        result.update(stage=stage, bytes_sent=0)
        for start in range(0, len(content), 1024):
            ack()
            block = content[start:start+1024]
            send(block)
            result["bytes_sent"] += len(block)
        ack()
        send(b"\0")
        ack(final=True)


def maintenance(args, sock, destination):
    firmware = args.action == "firmware-cni"
    mac = cni.mac_address(args.mac)
    plan = dict(action=args.action, bind=args.bind, destination=destination[0])
    if firmware:
        image = read_file(args.image)
        info = inspect_image(image)
        helper = loader(args.loader)
        plan.update(image_sha256=digest(image), target_version=cni.version(info[2:5]),
                    variant=info[1], parameter_version=info[5])
    if args.apply is None and args.password_stdin:
        raise ValueError("Supply credentials only with --apply")
    if args.apply is not None and not re.fullmatch("[0-9a-f]{64}", args.apply):
        raise ValueError("Expected an exact plan ID")

    def inspect():
        devices, ignored = cni.scan(sock, destination, args.timeout)
        candidates = [d for d in devices if d.mac == mac]
        if ignored or len(candidates) != 1:
            raise ValueError("Expected a unique CNI2 on an isolated LAN")
        device = cni.select(devices, mac, candidates[0].ip)
        ip = ipaddress.IPv4Address(device.ip)
        network = ipaddress.IPv4Network((device.ip, device.netmask), strict=False)
        if (network.prefixlen not in range(1, 31) or str(network.netmask) != device.netmask
                or ip in (network.network_address, network.broadcast_address)
                or ipaddress.IPv4Address(args.bind) not in network
                or device.active or device.variant not in (1, 2) or device.source != device.ip
                or ip.is_multicast or ip.is_reserved or ip.is_loopback or ip.is_unspecified
                or device.ip == args.bind):
            raise ValueError("Provision and disconnect the CNI2 before maintenance")
        return device

    device = inspect()
    if firmware:
        current = tuple(map(int, device.firmware.split(".")))
        if device.variant != info[1] or current < (2, 0, 0) or current >= info[2:5]:
            raise ValueError("Requires a matching CNI2 running 2.0.0 or later and a newer image")
    plan["device"] = device.public()
    token = digest(json.dumps(plan, sort_keys=True).encode())
    plan.update(plan_id=token, acknowledged=False, write_sent=False, stage="plan")
    if args.apply is None:
        return plan, 0
    if not secrets.compare_digest(token, args.apply):
        raise ValueError("Device, route or firmware changed. Review a fresh plan")
    peer = (device.ip, cni.DISCOVERY_PORT)
    with site_encoder(None, args.password_stdin) as codec:
        if firmware:
            command, body = 5, b"\x80\x05\0"
        else:
            password = read_password(args.password_stdin, "New CNI password: ")
            confirm = read_password(args.password_stdin, "Confirm new password: ")
            if not password or len(password) > 243 or not secrets.compare_digest(password, confirm):
                raise ValueError("Supply matching nonempty passwords of at most 243 printable ASCII bytes")
            command, body = 3, bytes((128, 3, len(password))) + password
        # Refresh the sequence after interactive prompts and compare all stable fields.
        fresh = inspect()
        if fresh.public() != plan["device"]:
            raise ValueError("Device changed during credential entry")
        packet = cni.encrypted_packet(fresh, body, codec)
        plan.update(stage="authorise" if firmware else "change_password", write_sent=None)
        try:
            if sock.sendto(packet, peer) != len(packet):
                raise OSError("Short maintenance send")
            plan["write_sent"] = True
            sock.settimeout(args.timeout)
            raw, source = sock.recvfrom(2049)
            if source != peer or len(raw) > 2048:
                raise ValueError("Unexpected maintenance responder")
            receipt = response(raw, codec, command)
            if not firmware:
                plan.update(stage="password_acknowledged", acknowledged=True)
                return plan, 0
            if not receipt:
                raise ValueError("Missing transfer token")
            plan["stage"] = "handshake"
            with socket.create_connection((device.ip, 20051), timeout=10,
                                          source_address=(args.bind, 0)) as stream:
                transfer(stream, receipt, device, info[5], image, helper, plan)
            plan.update(stage="rediscover", acknowledged=True, verified=False)
            for _ in range(6):
                time.sleep(5)
                devices, ignored = cni.scan(sock, destination, args.timeout)
                if ignored or not any(d.mac == mac for d in devices):
                    continue
                after = cni.select(devices, mac, device.ip)
                if (after.serial, after.variant) != (device.serial, device.variant):
                    raise ValueError("CNI identity changed during restart")
                plan["after"] = after.public()
                if after.firmware == plan["target_version"] and after.source == after.ip == device.ip:
                    plan.update(stage="verified", verified=True)
                    return plan, 0
            raise ValueError("New version could not be confirmed")
        except (OSError, ValueError, KeyboardInterrupt) as error:
            plan.update(error=str(error) or "Interrupted", outcome="uncertain",
                        recovery="Do not replay. Inspect the same MAC and check status with IP Utility.")
            return plan, 1
