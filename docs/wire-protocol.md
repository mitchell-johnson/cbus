# C-Bus wire protocol

This guide describes the serial interface implemented in this repository. It covers the application packets the host can send and receive through a PCI or a TCP CNI. Bus electrical signalling, arbitration inside the interface and undocumented vendor firmware lie outside that interface. See [application families](protocol.md), [C-Gate sessions and MQTT](integration.md) and [the command index](cgate-paths.md) for the layers above it.

## Follow one light

Take group 1 on application 56. In an isolated test, a controller asks for ON. A client can issue a tagged C-Gate command or publish a JSON command to MQTT. Both end up using the same daemon connection to the interface. The two clients have independent replies.

| Layer | Example | Meaning |
| --- | --- | --- |
| MQTT | `homeassistant/light/cbus_1/set` with `{"state":"ON"}` | Request the default lighting application |
| C-Gate alternative | `[42] ON //DEMO/254/56/1` | Project DEMO, network 254, application 56, group 1 |
| Direct packet | `05 38 00 79 01` | Multipoint, application 38 hex, direct route, ON, group 1 |
| Host line with checksum and example code | `\053800790149h` then CR | ASCII hex, checksum 49, confirmation character h |
| PCI reply | `h.` | The interface confirmed the matching transmission |
| Separate observed packet | `05013800790148` then CR LF | Source unit 1 sent ON for that group |
| Group state | `homeassistant/light/cbus_1/state` | The bridge publishes the level and source it observed |

The source unit in this example happens to be 1 too. It occupies a different byte and can be any sending unit. A local transmission need not cause a matching inbound packet. Another controller can issue a command at any point. The receipt and the observed state answer different questions.

Run both directions offline from the repository root after a [release build](commands.md). Single quotes preserve the leading backslash in a POSIX shell. The decoder appends line termination.

```sh
rust/target/release/cbus-tools decode --client '\053800790149h'
rust/target/release/cbus-tools decode 05013800790148
```

The first result has no source address and confirmation 104 (ASCII `h`). The second has source 1 and no confirmation. Both decode to `PointToMultipoint` and a lighting ON. This is a decoder exercise. Do not paste test frames into a deployed CNI.

## From stream to packet

A PCI is the C-Bus interface. A CNI exposes the interface over a network connection. TCP and serial reads can split a line anywhere or contain several lines. C-Gate text and MQTT JSON never go on the PCI socket.

1. At startup the daemon sends three resets (`~`), smart connect (`|`) and four device management writes in order. The unchecksummed packet bodies are `A32100FF`, `A32200FF`, `A342000E` and `A3300079`. See [pci_reset_frames](../rust/cbus-transport/src/pci.rs).
2. For an ordinary addressed host command, encode the packet bytes, optionally append the checksum, uppercase-hex encode, prefix `\`, append any confirmation character and terminate with CR (`0D`). Management and control forms have their own framing. Check the mode in a trace before removing a final byte.
3. For a checksummed packet, compute `(-sum(bytes)) & 255` over the binary bytes before the checksum. The resulting sum including the checksum must be zero modulo 256. In the example the sum is `B7` and the checksum is `49`. Including source 1 changes the checksum to `48`. Exclude the slash, text digits, confirmation and line endings.
4. The normal PCI receive buffer is bounded at 256 bytes. The decoder handles CR, LF and CRLF, including a split pair. Control tokens such as `++` (power on), `!` (interface congestion), `h.` (success) and `h#` (rejection) can be recognized without a full hex line. Confirmation characters are allocated from `h` through `z` then `g`. Match the character to its pending command.
5. The stream decoder returns a packet and a consumed count. Zero consumed means it needs more input. A consumed invalid frame must advance the cursor. The reader distributes decoded packets to transaction waiters and typed observations to the bridge and C-Gate. One waiter cannot take ownership of the socket.

[Framing](../rust/cbus-transport/src/framing.rs) · [decoder](../rust/cbus-protocol/src/decode.rs) · [constants](../rust/cbus-protocol/src/common.rs) · [both directions](../rust/testdata/vectors/decode_to_pci.jsonl) · [PCI responses](../rust/testdata/vectors/decode_from_pci.jsonl)

## Addresses and routes

Use decimal for numeric C-Gate addresses. The tables below use hexadecimal for bytes. A project name and network number select a route in software. A physical unit, an application group and a database object ID (OID) are distinct identities. `//DEMO/254/p/5` selects unit 5. `//DEMO/254/56/5` selects group 5 in application 56.

The normal addressed header uses bits 7–6 for priority class, bit 5 for the device-management flag and bits 2–0 for destination type. The encoder clears bits 4–3. Status and special packets have other layouts. The encoder inserts a source byte after the flags when a source is present. Use the correct decode direction.

| Packet | Body after flags and optional source |
| --- | --- |
| Direct point-to-multipoint, type `05` | application, `00`, one or more application commands |
| Direct point-to-point, type `06` | target unit, `00`, CAL bytes |
| Routed point-to-point, type `06` | first bridge, stack byte, other bridges, target unit, CAL bytes |
| Routed point-to-point-to-multipoint, type `03` | first bridge, stack byte, other bridges, application, application commands |
| Interface management, commonly `A3` | parameter, `00`, value |

Routes are nearest bridge first. The forward stack byte is `9 × bridge count` for one to six bridges (`09 12 1B 24 2D 36`). A one-bridge request through unit 253 for unit 5's type has body `46 FD 09 05 21 01` before any checksum. Reply Network uses a return count `01`–`06`. Validate direction, bridge path and terminal unit. A matching parameter from an adjacent network is unrelated. Selected-serial commissioning also binds the reviewed topology and serial evidence. See [packet layouts](../rust/cbus-protocol/src/packet.rs), [routed vectors](../rust/testdata/vectors/routed_cal.jsonl) and [selected-serial recovery](rust-selected-serial-routed.md).

## SAL and lighting

The application address determines how to interpret application (SAL) data. Decode every command in order using its application-specific lengths. A byte that starts a label in one application can mean something else in another.

| Operation | SAL bytes | Example |
| --- | --- | --- |
| Off | `01 group` | `01 01` |
| On | `79 group` | `79 01` |
| Ramp | `rate group level` | `0A 01 80` requests level 128 over four seconds |
| Terminate ramp | `09 group` | `09 01` |

Lighting applications are `30`–`5F`. Levels are bytes (0–255). The encoder rounds a duration up to the next supported duration and saturates at 1,020 seconds.

```text
opcode   02  0A  12  1A  22  2A  32  3A  42   4A   52   5A   62   6A   72    7A
seconds   0   4   8  12  20  30  40  60  90  120  180  300  420  600  900  1020
```

### Application map

| Decimal | Hex | Decoder and role |
| --- | --- | --- |
| 25 | 19 | Temperature broadcast |
| 48–95 | 30–5F | Lighting, including default 56 (`38`) |
| 172, 173 | AC, AD | Air conditioning and short messages |
| 192 | C0 | Media transport |
| 202, 203 | CA, CB | Trigger events and indicator kill, enable variables |
| 205, 206 | CD, CE | Audio and error reporting |
| 208, 213 | D0, D5 | Security and access control |
| 223, 224 | DF, E0 | Clock and telephony |
| 228 | E4 | Measurement |
| 251 | FB | Identify application, distinct from unit IDENTIFY |
| 255 | FF | Status requests, including installation discovery |

Network management, learn mode and dynamic labels have specialized dispatch. See the [SAL modules](../rust/cbus-protocol/src/sal), [family-specific constraints and examples](protocol.md), [DALI gateway guide](cgate-dali.md) and [exact packet vectors](../rust/testdata/vectors/encode.jsonl). The presence of a codec does not imply an MQTT entity or a verified physical target.

### Trigger and enable examples

Trigger application `CA` uses `02 group selector` for an explicit event, `01 group` and `79 group` for minimum and maximum, and `09 group` to clear indicators. Enable application `CB` uses `02 variable value`. Compare `02 01 80` under applications `38`, `CA` and `CB`. The same bytes represent an immediate ramp to 128, a trigger action with selector 128 or a network variable set to 128. Decode the application before interpreting the opcode.

### Clock, temperature and measurement

The same opcode can carry different data on different applications. These examples show just the SAL body.

| Application | Example bytes | Decode |
| --- | --- | --- |
| Clock `DF` | `11 03` | Request a clock refresh |
| Clock `DF` | `0D 01 0E 1E 00 FF` | Time 14:30:00, with the encoder's trailing DST byte |
| Clock `DF` | `0E 02 07 EA 01 01 03` | Year 2026 in big-endian order, January 1, Thursday. Monday is zero |
| Temperature `19` | `02 07 5A` | Group 7 at 22.5 °C. The unsigned byte is in quarters of a degree, from 0 to 63.75 °C |
| Measurement `E4` | `0E 03 02 00 FF 00 E1` | Device 3, channel 2, unit code 0, exponent −1, mantissa 225. The scaled reading is 22.5 |

A measurement uses a signed one-byte exponent and a signed big-endian 16-bit mantissa. Compute `mantissa × 10^exponent` and keep the unit code with it. A temperature broadcast and a measurement with the same numerical value are independent observations. The [clock decoder](../rust/cbus-protocol/src/sal/clock.rs) validates calendar and time fields but ignores received weekday and DST when constructing the typed value. See [measurement vectors](../rust/testdata/vectors/measurement.jsonl).

### Dynamic labels

The [label codec](../rust/cbus-protocol/src/sal/label.rs) accepts lighting, Trigger and Enable targets. Preserve application, group, optional action selector, language and variant (0–3). The opcode's low five bits give the number of following bytes.

- A standard `A0`-family fragment contains group, options with variant bits, optional selector, language and up to 14 data bytes.
- A Unicode `C0`-family fragment adds a control byte after the group. Its options byte sets bit 7 when a selector follows. The encoder splits data into up to 18 fragments of 13 bytes each, or 12 with a selector. Keep the sequence and first, middle, last or single-fragment state together.
- A live label observation does not establish the device's persistent label image. The separate [KFI codec](../rust/cbus-protocol/src/kfi.rs) and [label observations](../rust/testdata/vectors/observed_dynamic_labels.jsonl) cover different operations. Check device support and readback before treating a display as updated.

### Status and discovery

For a group `g` use `g & 0xE0` to get the start of its 32-group block. With outer application `FF`, a binary request uses `7A app start` and a level request uses `73 07 app start`. For group 37 of application 56 these are `7A 38 20` and `73 07 38 20`. The installation MMI request uses `FA FF 00`. Installation replies can be ambiguous with addressed packets, so use the installation decoder only while expecting that transaction.

The standalone standard status packet carries a `C0` length prefix, application, starting group and packed data. For extended status the CAL encoder combines `E0` with the body length, followed by coding, child application, block start and data. The low three coding bits select binary (0) or level (7), and bit `40` denotes external initiation.

Binary reports pack four two-bit entries into one byte, lowest pair first. Values 0, 1, 2 and 3 indicate missing, on, off and error. For example `E4` as a packed data byte represents those four values in order. Level reports use two bytes per group. Read the low then high nibble of each byte, mapping `A 9 6 5` to `0 1 2 3` respectively. Reassemble the four two-bit values least significant first. `AA AA` means zero, `55 55` means 255 and an invalid nibble means unknown. Never map a missing level to OFF. A report releases a pending status probe only for the corresponding application, block and kind. See [report codec](../rust/cbus-protocol/src/report.rs) and [status requests](../rust/cbus-protocol/src/sal/status_request.rs).

## CAL and programming

An addressed CAL command exchanges data with a particular device. These examples show CAL bytes alone. They omit the packet header, route, checksum and serial framing. Writes below explain captures and must not be used as commissioning instructions.

| Request or response | Bytes | Interpretation |
| --- | --- | --- |
| IDENTIFY | `21 attribute` | Attributes 0, 1 and 2 select manufacturer, unit type and firmware |
| RECALL | `1A offset count` | Read parameter bytes |
| GETSTATUS | `2A offset count` | Read live status bytes |
| Reply | `(80 OR (1+n)) parameter data…` | The encoded length includes the parameter. `83 20 0A FE` returns two bytes |
| STORE | `(A0 OR (2+n)) parameter tag data…` | A tagged write with n data bytes |
| Positive acknowledgement | `32 parameter tag` | Match the exact unit, route, parameter and tag |
| Negative acknowledgement | `3B parameter tag …` | Rejection for a matching exchange. Special readdress forms have their own decoder |
| Unlock, select page, paged read | `11 parameter`, `39 page`, `1B page offset count` | Method-specific operations, subject to catalogue and protection checks |
| Extended CAL | Length prefix then `81`, `82`, `83` or `84` | Execute, poll, status or cancel with group and operation |

A unit read of two bytes from parameter `20` uses `1A 20 02`. The matching reply above renders as `recall=$a(10),$fe(254)`. Raw `STORE` uses the offset itself as its tag and accepts 1–8 data bytes within the page. Its success proves only the correlated ACK. PP SAVE has a distinct programming sequence with allocated tags, any required protection steps, and readback. Do not assume that a database PP edit programmed hardware.

A changed unit with an NCC specification can require a separate nonvolatile commit. Save-to-NVM uses `E3 81 00 04`. Status `E4 83 00 04 00` completes the operation. Initial status 1 starts polling with `E3 82 00 04`, and initial status 2 means busy. Check the final result before reporting completion. Power-cycle persistence needs separate evidence.

## Flow control and lost replies

After initialization, the [flow controller](../rust/cbus-transport/src/flow.rs) queues user commands ahead of background sweeps, with FIFO order within a class. The default send window starts at two slots and ranges from one to four. A correlated confirmation, the first matching report or a short hold for a silent operation releases a slot. The default gap is at least 30 ms. The controller estimates response latency and bounds a slot timeout to 500 ms–2 s. These scheduling limits are separate from a transaction deadline.

An interface `!` pauses sends for 250 ms and shrinks the window to one. Two consecutive slot timeouts also shrink it to one. Ten clean acknowledgements grow it by one up to the maximum. A released slot gives permission to schedule more traffic. It does not prove command success.

The ordinary transport retry table and the single-attempt programming path have different rules. The former allows three total attempts for eligible frames. A stateful operation with lost confirmation or ambiguous delivery must be treated as uncertain. Preserve the journal and inspect fresh state before deciding what to do. The shared programming lane can require a reconnect after an incomplete exchange. A reconnect changes the PCI generation and prevents an old reply from committing new state.

[CAL codec](../rust/cbus-protocol/src/cal.rs) · [transaction implementation](../rust/cbus-transport/src/pci/programming.rs) · [DALI](cgate-dali.md) · [physical command limits](cmqttd-cgate.md) · [testing](testing.md)
