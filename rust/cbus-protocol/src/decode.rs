//! C-Bus frame decoder. Compatibility-sensitive branches are pinned by
//! golden vectors.

use crate::cal::Cal;
use crate::common::{
    bridge_length, cbus_checksum, CAL_REPLY, CONFIRMATION_CODES, DAT_POINT_TO_MULTIPOINT,
    DAT_POINT_TO_POINT, DAT_POINT_TO_POINT_TO_MULTIPOINT, HEX_CHARS, MIN_MESSAGE_SIZE,
};
use crate::packet::{Meta, Packet};
use crate::sal;
use crate::DecodeError;

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() == 1 {
        return haystack.iter().position(|&b| b == needle[0]);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Decode a single C-Bus Serial Interface packet from the head of `data`.
/// Returns `(packet-or-none, consumed)`. `consumed == 0` means "wait for
/// more data".
pub fn decode_packet(
    data: &[u8],
    checksum: bool,
    strict: bool,
    from_pci: bool,
) -> (Option<Packet>, usize) {
    decode_packet_mode(data, checksum, strict, from_pci, false)
}

/// Decode while an installation MMI response is expected.
///
/// Standard-status MMI blocks are byte-ambiguous with some valid addressed
/// frames, so callers must opt into this mode only for the lifetime of a
/// confirmed installation MMI transaction.
pub fn decode_packet_install_mmi(
    data: &[u8],
    checksum: bool,
    strict: bool,
    from_pci: bool,
) -> (Option<Packet>, usize) {
    decode_packet_mode(data, checksum, strict, from_pci, true)
}

fn decode_packet_mode(
    data: &[u8],
    checksum: bool,
    strict: bool,
    from_pci: bool,
    install_mmi: bool,
) -> (Option<Packet>, usize) {
    let mut checksum = checksum;
    let mut confirmation: Option<u8> = None;
    let mut device_management_cal = false;

    if data.is_empty() {
        return (None, 0);
    }

    // transport-layer specials
    let end: Option<usize> = if from_pci {
        if data[0] == b'+' {
            return (Some(Packet::PowerOn), 1);
        }
        if data[0] == b'!' {
            return (Some(Packet::PciError), 1);
        }
        if data.len() < MIN_MESSAGE_SIZE {
            return (None, 0);
        }
        if CONFIRMATION_CODES.contains(&data[0]) {
            let success = data[1] == 0x2e; // b'.'
            return (
                Some(Packet::Confirmation {
                    code: data[0],
                    success,
                }),
                2,
            );
        }
        // Native C-Gate's receiver ends a PCI line at CR or LF, whichever
        // comes first, and drops empty lines. A basic-mode PCI echoes the
        // client's CR-only lines (`~\r`, `|\r`), so waiting for CRLF would
        // hold that echo, and every confirmation behind it, until unrelated
        // CRLF traffic arrived. A CR that is the last buffered byte waits
        // for one more byte, so a CRLF split across reads is still one
        // terminator.
        match data.iter().position(|&b| matches!(b, b'\r' | b'\n')) {
            Some(e) if data[e] == b'\r' && e + 1 == data.len() => None,
            other => other,
        }
    } else {
        if data[0] == b'~' {
            return (Some(Packet::Reset), 1);
        }
        if data.starts_with(b"null") {
            // Toolkit is buggy, just ignore it.
            return (None, 4);
        }
        if data.starts_with(b"|\r") || data.starts_with(b"||\r") {
            // SMART + CONNECT shortcut
            let f = find(data, b"\r").unwrap();
            return (Some(Packet::SmartConnect), f + 1);
        }
        // Cancel request (s4.2.4): discard data before-and-including '?'
        let nlp = find(data, b"\r");
        let qp = find(data, b"?");
        if let (Some(q), Some(n)) = (qp, nlp) {
            if q < n {
                return (None, q + 1);
            }
        }
        find(data, b"\r")
    };

    let end = match end {
        Some(e) => e,
        None => return (None, 0),
    };
    let mut body = &data[..end];
    let consumed = if from_pci && data[end] == b'\r' && data.get(end + 1) == Some(&b'\n') {
        end + 2
    } else {
        end + 1
    };

    if body.is_empty() {
        return (None, consumed);
    }

    if !from_pci {
        if body[0] == b'@' {
            // Once-off BASIC mode command (s4.2.7)
            checksum = false;
            device_management_cal = true;
            body = &body[1..];
        } else if body[0] == b'\\' {
            body = &body[1..];
        } else {
            device_management_cal = true;
        }

        // confirmation char detection: last byte not uppercase hex
        let last = match body.last() {
            Some(&l) => l,
            // Truncated bridge metadata is invalid.
            None => return (Some(Packet::Invalid), consumed),
        };
        if !HEX_CHARS.contains(&last) {
            confirmation = Some(last);
            if !CONFIRMATION_CODES.contains(&last) && strict {
                return (Some(Packet::Invalid), consumed);
            }
            // lenient: warn + accept
            body = &body[..body.len() - 1];
        }
    }

    // UPPERCASE base16 only
    for &c in body {
        if !HEX_CHARS.contains(&c) {
            return (Some(Packet::Invalid), consumed);
        }
    }
    // Hex decoding requires an even number of digits.
    if !body.len().is_multiple_of(2) {
        return (Some(Packet::Invalid), consumed);
    }
    let mut raw = match hex::decode(body) {
        Ok(r) => r,
        Err(_) => return (Some(Packet::Invalid), consumed),
    };

    if checksum {
        if !crate::common::validate_cbus_checksum(&raw) {
            let _real = if raw.len() > 1 {
                cbus_checksum(&raw[..raw.len() - 1])
            } else {
                0
            };
            if strict {
                return (Some(Packet::Invalid), consumed);
            }
            // lenient: warn, still strip and decode
        }
        raw.pop();
    }

    if raw.is_empty() {
        // A packet without flags is invalid.
        return (Some(Packet::Invalid), consumed);
    }

    match decode_body(
        &raw,
        checksum,
        from_pci,
        device_management_cal,
        confirmation,
        consumed,
        install_mmi,
    ) {
        Ok((p, c)) => (Some(p), c),
        Err(_) => (Some(Packet::Invalid), consumed),
    }
}

/// The `try:` block of `decode_packet` — any error becomes InvalidPacket.
fn decode_body(
    raw: &[u8],
    checksum: bool,
    from_pci: bool,
    device_management_cal: bool,
    confirmation: Option<u8>,
    consumed: usize,
    install_mmi: bool,
) -> Result<(Packet, usize), DecodeError> {
    let flags = raw[0];
    let address_type = flags & 0x07;
    let dp = flags & 0x20 == 0x20;
    let priority_class = (flags >> 6) & 0x03;

    // Standard-status MMI blocks are direct from-PCI messages. Their first
    // byte is a C/D marker with a low-five-bit byte count, not an addressed
    // packet header. The wire form is ambiguous with priority-3 addressed
    // traffic, so only recognize installation blocks inside an active MMI
    // transaction and only for the installation application. Installation
    // blocks carry their checksum on the wire even into a checksum-off
    // session, so there a trailing byte that completes a valid checksum is
    // framing. Any other length falls through to the ordinary decoders.
    if install_mmi && from_pci && flags & 0xe0 == 0xc0 && raw.get(1) == Some(&0xff) {
        let count = usize::from(flags & 0x1f);
        let body = if count >= 3 && raw.len() == count + 1 {
            Some(raw)
        } else if !checksum
            && count >= 3
            && raw.len() == count + 2
            && crate::common::validate_cbus_checksum(raw)
        {
            Some(&raw[..raw.len() - 1])
        } else {
            None
        };
        if let Some(body) = body {
            let application = body[1];
            let block_start = body[2];
            let mut states = Vec::with_capacity((body.len() - 3) * 4);
            for value in &body[3..] {
                states.extend((0..4).map(|shift| (value >> (shift * 2)) & 0x03));
            }
            if usize::from(block_start) + states.len() > 256 {
                return Err(DecodeError::new(
                    "standard-status block extends beyond address 255",
                ));
            }
            return Ok((
                Packet::StandardStatus {
                    application,
                    block_start,
                    states,
                },
                consumed,
            ));
        }
    }

    // Direct CAL replies: from-PCI frames whose "flags" byte is really a
    // CAL header (address type not 3/5/6, dp clear). The *entire* payload
    // including the flags byte parses as a CAL stream.
    // IDENTIFY4's twelve-byte payload encodes as reply opcode 0x8D, whose
    // low address bits collide with an addressed packet type. Other direct
    // replies used here do not collide. Keep this exception exact so a short
    // ordinary 0x86 point-to-point packet is never reinterpreted as a CAL.
    // Replies may also arrive checksummed into a checksum-off session
    // (units emit checksums regardless of the command session mode): a
    // trailing byte that completes the checksum is framing, not data.
    let complete_bare_reply = flags == (CAL_REPLY | 13) && raw.len() == 14;
    let checksummed_trailer = !checksum
        && flags == (CAL_REPLY | 13)
        && raw.len() == 15
        && crate::common::validate_cbus_checksum(raw);
    if from_pci
        && !dp
        && (complete_bare_reply
            || checksummed_trailer
            || !matches!(
                address_type,
                DAT_POINT_TO_POINT_TO_MULTIPOINT | DAT_POINT_TO_MULTIPOINT | DAT_POINT_TO_POINT
            ))
    {
        let mut cals = Vec::new();
        let mut cal_data = if checksummed_trailer {
            &raw[..raw.len() - 1]
        } else {
            raw
        };
        while !cal_data.is_empty() {
            let (cal, cal_len) = Cal::decode_one(cal_data)?;
            cal_data = cal_data.get(cal_len..).unwrap_or(&[]);
            cals.push(cal);
        }
        return Ok((
            Packet::PointToPoint {
                meta: Meta {
                    checksum,
                    priority_class,
                    source_address: None,
                    confirmation: None,
                },
                unit_address: 0,
                bridged: false,
                hops: vec![],
                cals,
            },
            consumed,
        ));
    }

    let mut rest = &raw[1..];

    // from-PCI frames carry a source address byte right after flags
    let source_addr: Option<u8> = if from_pci {
        let s = *rest
            .first()
            .ok_or_else(|| DecodeError::new("missing source address"))?;
        rest = &rest[1..];
        Some(s)
    } else {
        None
    };

    if device_management_cal && !dp {
        // Bare CAL return uses compatibility-sensitive consumed accounting:
        // frame-consumed plus the CAL length.
        let (cal, cal_len) = Cal::decode_one(rest)?;
        return Ok((Packet::BareCal(cal), consumed + cal_len));
    }

    let addressed: Result<Packet, DecodeError> = (|| {
        if dp {
            // DeviceManagementPacket.decode_packet: [param, 0x00, value], len 3
            let parameter = *rest
                .first()
                .ok_or_else(|| DecodeError::new("short DM packet"))?;
            if *rest
                .get(1)
                .ok_or_else(|| DecodeError::new("short DM packet"))?
                != 0
            {
                return Err(DecodeError::new(
                    "second byte of DeviceManagementPacket must be 0",
                ));
            }
            let value = *rest
                .get(2)
                .ok_or_else(|| DecodeError::new("short DM packet"))?;
            if rest.len() != 3 {
                return Err(DecodeError::new(
                    "Unexpected DeviceManagementPacket payload length",
                ));
            }
            Ok(Packet::DeviceManagement {
                meta: Meta::new(checksum, priority_class),
                parameter,
                value,
            })
        } else if address_type == DAT_POINT_TO_POINT {
            // Captured OEM programming responses carry a local 01 00 route,
            // unlike the outgoing 09 00 selector and ordinary bridge lengths.
            if from_pci && rest.get(1..3) == Some(&[0x01, 0x00]) {
                let mut direct = vec![rest[0], 0];
                direct.extend_from_slice(&rest[3..]);
                decode_pp(&direct, checksum, priority_class, from_pci)
            } else {
                decode_pp(rest, checksum, priority_class, from_pci)
            }
        } else if address_type == DAT_POINT_TO_MULTIPOINT {
            decode_pm(rest, checksum, priority_class)
        } else {
            // PPM and everything else: NotImplementedError
            Err(DecodeError::new(format!(
                "Destination address type = 0x{:x}",
                address_type
            )))
        }
    })();

    let mut p = match addressed {
        Ok(p) => p,
        // A bare CAL reply header uses 0x80 | (payload length + 1), which
        // can collide with the addressed packet types (e.g. IDENTIFY16's
        // four-byte reply starts 0x85). Prefer an addressed parse when it
        // succeeds; fall back to the direct CAL stream when it does not.
        Err(_) if from_pci && !dp => {
            let packet = decode_direct_cal_reply(raw, checksum, priority_class)?;
            return Ok((packet, consumed));
        }
        Err(error) => return Err(error),
    };

    if !from_pci {
        if let Some(meta) = p.meta_mut() {
            meta.confirmation = confirmation;
            meta.source_address = None;
        }
    } else if let Some(s) = source_addr {
        // only assigned when truthy (source 0 leaves it None)
        if s != 0 {
            if let Some(meta) = p.meta_mut() {
                meta.source_address = Some(s);
                meta.confirmation = None;
            }
        }
    }
    Ok((p, consumed))
}

/// Decode a direct CAL reply from a PCI (naked CAL stream in the full raw
/// payload). Units emit checksums even into a checksum-off session; accept a
/// trailing checksum byte as framing when the session did not strip it.
fn decode_direct_cal_reply(
    raw: &[u8],
    checksum: bool,
    priority_class: u8,
) -> Result<Packet, DecodeError> {
    fn parse(bytes: &[u8]) -> Result<Vec<Cal>, DecodeError> {
        let mut cals = Vec::new();
        let mut cal_data = bytes;
        while !cal_data.is_empty() {
            let (cal, cal_len) = Cal::decode_one(cal_data)?;
            cal_data = cal_data.get(cal_len..).unwrap_or(&[]);
            cals.push(cal);
        }
        Ok(cals)
    }
    let cals = match parse(raw) {
        Ok(cals) => cals,
        Err(error) if !checksum && raw.len() > 1 && crate::common::validate_cbus_checksum(raw) => {
            match parse(&raw[..raw.len() - 1]) {
                Ok(cals) => cals,
                Err(_) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    Ok(Packet::PointToPoint {
        meta: Meta {
            checksum,
            priority_class,
            source_address: None,
            confirmation: None,
        },
        unit_address: 0,
        bridged: false,
        hops: vec![],
        cals,
    })
}

/// PointToMultipointPacket.decode_packet
fn decode_pm(data: &[u8], checksum: bool, priority_class: u8) -> Result<Packet, DecodeError> {
    let application = *data
        .first()
        .ok_or_else(|| DecodeError::new("short PM packet"))?;
    // Application(data[0]) raises for values outside the IntEnum; the
    // registry lookup then raises for unregistered apps. Both -> Invalid,
    // and sal::decode_sals errors for anything unregistered, so a single
    // check suffices.
    if *data
        .get(1)
        .ok_or_else(|| DecodeError::new("short PM packet"))?
        != 0
    {
        return Err(DecodeError::new("Routing data in PM message?"));
    }
    let sals = sal::decode_sals(application, &data[2..])?;
    Ok(Packet::PointToMultipoint {
        meta: Meta::new(checksum, priority_class),
        application,
        sals,
    })
}

/// PointToPointPacket.decode_packet
fn decode_pp(
    data: &[u8],
    checksum: bool,
    priority_class: u8,
    from_pci: bool,
) -> Result<Packet, DecodeError> {
    let b1 = *data
        .get(1)
        .ok_or_else(|| DecodeError::new("short PP packet"))?;
    let unit_address;
    let bridged;
    let mut hops = Vec::new();
    let mut rest;
    if b1 == 0 {
        unit_address = data[0];
        rest = &data[2..];
        bridged = false;
    } else {
        let bridge_address = data[0];
        // Commands sent to a PCI use the Network-PCI stack header (09, 12,
        // ...). Replies emitted by a PCI use the Reply Network count from
        // CBUS-SIUG 4.3.3.1 (01..06). Both carry the number of route bytes
        // before the terminal replying-unit address.
        let bl = if from_pci {
            usize::from(b1)
                .checked_sub(1)
                .filter(|count| *count <= 5)
                // Retain decoding of earlier Network-PCI-shaped captures;
                // native smart-mode Reply Network frames use 01..06.
                .or_else(|| bridge_length(b1))
        } else {
            bridge_length(b1)
        }
        .ok_or_else(|| DecodeError::new(format!("bad bridge length code {:#x}", b1)))?;
        // The first bridge is the source address only on a PCI-to-client
        // Reply Network packet. An outgoing Network-PCI request has no
        // source address: its first bridge belongs to the complete outbound
        // route. Dropping it made a decoded routed WRITE target the wrong
        // path when a PCI emulator or command inspector consumed the packet.
        if !from_pci {
            hops.push(bridge_address);
        }
        rest = &data[2..];
        for _ in 0..bl {
            let h = *rest
                .first()
                .ok_or_else(|| DecodeError::new("short bridged PP packet"))?;
            hops.push(h);
            rest = &rest[1..];
        }
        unit_address = *rest
            .first()
            .ok_or_else(|| DecodeError::new("short bridged PP packet"))?;
        rest = &rest[1..];
        bridged = true;
        // PointToPointPacket.__init__: hops given but bridge_address <= 0
        if bridge_address == 0 {
            return Err(DecodeError::new(
                "hops were specified, but there is no bridge_address!",
            ));
        }
    }

    let mut cals = Vec::new();
    let mut d = rest;
    while !d.is_empty() {
        let (cal, cal_len) = if from_pci {
            Cal::decode_one(d)?
        } else {
            Cal::decode_one_to_pci(d)?
        };
        d = d.get(cal_len..).unwrap_or(&[]);
        cals.push(cal);
    }
    Ok(Packet::PointToPoint {
        meta: Meta::new(checksum, priority_class),
        unit_address,
        bridged,
        hops,
        cals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksummed_cal_reply_parses_in_checksum_off_session() {
        // Units emit checksummed replies even into checksum-off sessions
        // (captured from the Python fixture): the trailing checksum byte is
        // framing, and the twelve-byte IDENTIFY4 payload must decode.
        let (packet, consumed) =
            decode_packet(b"8D04FFFFFF000018A664A3B10005F7\r\n", false, true, true);
        assert_eq!(consumed, 32);
        match packet {
            Some(Packet::PointToPoint { cals, .. }) => {
                assert_eq!(cals.len(), 1);
            }
            other => panic!("expected CAL reply, got {other:?}"),
        }
    }

    #[test]
    fn specials() {
        assert_eq!(decode_packet(b"", true, true, true), (None, 0));
        assert_eq!(
            decode_packet(b"+", true, true, true),
            (Some(Packet::PowerOn), 1)
        );
        assert_eq!(
            decode_packet(b"++", true, true, true),
            (Some(Packet::PowerOn), 1)
        );
        assert_eq!(
            decode_packet(b"!", true, true, true),
            (Some(Packet::PciError), 1)
        );
        assert_eq!(
            decode_packet(b"h.", true, true, true),
            (
                Some(Packet::Confirmation {
                    code: b'h',
                    success: true
                }),
                2
            )
        );
        assert_eq!(
            decode_packet(b"g#", true, true, true),
            (
                Some(Packet::Confirmation {
                    code: b'g',
                    success: false
                }),
                2
            )
        );
        assert_eq!(
            decode_packet(b"~", false, true, false),
            (Some(Packet::Reset), 1)
        );
        assert_eq!(decode_packet(b"null", false, true, false), (None, 4));
        assert_eq!(
            decode_packet(b"|\r", false, true, false),
            (Some(Packet::SmartConnect), 2)
        );
        assert_eq!(
            decode_packet(b"||\r", false, true, false),
            (Some(Packet::SmartConnect), 3)
        );
    }

    #[test]
    fn pm_light_on_from_pci() {
        // 050138007901 + ck 48 = PM source 1, lighting app 38, on GA 1
        let (p, c) = decode_packet(b"05013800790148\r\n", true, true, true);
        assert_eq!(c, 16);
        match p.unwrap() {
            Packet::PointToMultipoint {
                meta,
                application,
                sals,
            } => {
                assert_eq!(application, 0x38);
                assert_eq!(meta.source_address, Some(1));
                assert_eq!(
                    sals,
                    vec![crate::sal::Sal::LightingOn {
                        application: 0x38,
                        group_address: 1
                    }]
                );
            }
            other => panic!("wrong packet {:?}", other),
        }
    }

    #[test]
    fn direct_cal_reply() {
        // 82 21 10 + ck 4D: reply CAL where the flags byte IS the header
        let wire = b"8221104D\r\n";
        let (p, c) = decode_packet(wire, true, true, true);
        assert_eq!(c, 10);
        match p.unwrap() {
            Packet::PointToPoint {
                meta,
                unit_address,
                cals,
                ..
            } => {
                assert_eq!(unit_address, 0);
                assert_eq!(meta.source_address, None);
                assert_eq!(meta.priority_class, 2);
                assert_eq!(
                    cals,
                    vec![crate::cal::Cal::Reply {
                        parameter: 0x21,
                        data: vec![0x10]
                    }]
                );
            }
            other => panic!("wrong packet {:?}", other),
        }
    }

    #[test]
    fn installation_mmi_requires_explicit_decode_context() {
        let wire = b"D8FF000000000001000000000000000000000000000000000028\r\n";
        let (packet, consumed) = decode_packet_install_mmi(wire, true, true, true);
        assert_eq!(consumed, wire.len());
        match packet.unwrap() {
            Packet::StandardStatus {
                application,
                block_start,
                states,
            } => {
                assert_eq!(application, 0xff);
                assert_eq!(block_start, 0);
                assert_eq!(states.len(), 88);
                assert_eq!(states[16], 1);
                assert_eq!(states.iter().filter(|state| **state != 0).count(), 1);
            }
            other => panic!("wrong packet {other:?}"),
        }
        assert!(!matches!(
            decode_packet(wire, true, true, true).0,
            Some(Packet::StandardStatus { .. })
        ));
    }

    #[test]
    fn checksummed_installation_mmi_parses_in_checksum_off_session() {
        // A checksum-off session still receives checksummed MMI blocks: the
        // trailing byte completing the checksum is framing, not state data.
        let checksummed = b"D8FF000000000001000000000000000000000000000000000028\r\n";
        let (packet, consumed) = decode_packet_install_mmi(checksummed, false, true, true);
        assert_eq!(consumed, checksummed.len());
        match packet.unwrap() {
            Packet::StandardStatus { states, .. } => {
                assert_eq!(states.len(), 88);
                assert_eq!(states[16], 1);
            }
            other => panic!("wrong packet {other:?}"),
        }
        // The bare form of the same block decodes identically.
        let bare = b"D8FF0000000000010000000000000000000000000000000000\r\n";
        let (packet, _) = decode_packet_install_mmi(bare, false, true, true);
        assert!(matches!(packet, Some(Packet::StandardStatus { .. })));
        // A trailer that does not complete the checksum is not framing.
        let corrupt = b"D8FF000000000001000000000000000000000000000000000029\r\n";
        assert!(!matches!(
            decode_packet_install_mmi(corrupt, false, true, true).0,
            Some(Packet::StandardStatus { .. })
        ));
    }
}
