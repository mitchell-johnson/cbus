# Integrating C-Bus, C-Gate, MQTT and Home Assistant

Start with [architecture](architecture.md) for the components, [wire protocol](wire-protocol.md) for packet bytes, [configuration](configuration.md) for options or [operations](operations.md) for Docker. The examples here use a fictional isolated installation. Substitute real addresses only for an authorized live task.

## Choose the connection

| Client and purpose | Connect to | State that can change |
| --- | --- | --- |
| Python project editing | Local XML or CBZ | The chosen output file |
| Python `cgate` commands | C-Gate command socket | Session, repository or physical bus depending on the [command](cgate-paths.md) and target |
| Direct PCI diagnostics or commissioning | PCI/CNI serial stream | Live traffic, including programming operations |
| Home Assistant | MQTT broker | Lighting through the daemon and broker-retained messages |
| Protocol test client | `cbus-simulator` | Simulated PCI session |
| C-Gate test client | `cgate-mock` | Shared process memory |

`cmqttd` owns the PCI connection. The MQTT gateway and embedded C-Gate service share that connection and the incoming packet stream. If a CNI only permits one client, a second direct client can displace the bridge. For production clients, prefer the running command listener. Keep test brokers and simulators isolated from the installation.

```mermaid
sequenceDiagram
    participant H as Home Assistant
    participant B as MQTT broker
    participant D as cmqttd
    participant P as PCI or CNI
    participant C as C-Gate client
    H->>B: Publish light set
    B->>D: Deliver command
    D->>P: Lighting SAL and confirmation code
    alt Matching positive confirmation
        P-->>D: Confirmation
        opt No newer observation for this group
            D-->>B: Requested state echo
        end
        D-->>B: Delivery result and readback queue status
        D->>P: Level request for group block
        opt Physical report received
            P-->>D: Application, block, levels
            D-->>B: State if changed
            D-->>C: Subscribed events and cached observation
        end
    else Rejection or uncertain delivery
        D-->>B: Failure receipt without success echo
    end
    B-->>H: State updates
```

The diagram shows logical dependencies. The readback worker and MQTT publisher run independently. Subscribe before sending a command, and do not rely on the order in which separate topics arrive.

## MQTT contract

Enable MQTT discovery in Home Assistant on the same broker, using the `homeassistant` discovery prefix. The broker must permit the bridge to subscribe to `homeassistant/light/+/set` and publish the topics below. Use a separate broker or namespace translation when multiple installations reuse group addresses. Project and network names do not form part of these topic keys.

Application 56 uses the unpadded decimal group. Other lighting applications use a three-digit application, underscore and three-digit group. Examples for group 7 are `cbus_7` and `cbus_057_007`. The wire value `38` hex means application 56 decimal.

| Topic for application 56, group 7 | Direction | Contract |
| --- | --- | --- |
| `homeassistant/light/cbus_7/config` | Bridge → broker | Retained JSON discovery with name, unique ID, command and state topics |
| `homeassistant/binary_sensor/cbus_7/config` | Bridge → broker | Retained discovery for the paired binary sensor |
| `homeassistant/light/cbus_7/set` | Controller → bridge | Non-retained JSON lighting command |
| `homeassistant/light/cbus_7/state` | Bridge → broker | Retained JSON state |
| `homeassistant/binary_sensor/cbus_7/state` | Bridge → broker | Retained ON or OFF |
| `homeassistant/binary_sensor/cbus_cmqttd/state` | Bridge → broker | Retained bridge connectivity, ON or OFF |
| `cmqttd/cbus/command_result` | Bridge → broker | Non-retained JSON delivery receipt across all lighting groups |

Discovery, state and result publications use QoS 1. The subscription requests QoS 2. A broker acknowledgement only covers MQTT delivery. Never retain a set request. The bridge drops incoming set messages marked retained, but a broker can forward a live publication without that flag. Repeated publications can issue multiple commands.

### Payloads and outcomes

On a simulator, send `{"state":"ON","brightness":128,"transition":3}` to the example set topic. The lighting encoder selects a four-second ramp. The requested value in the receipt remains three seconds. An example successful receipt follows.

```json
{"application":56,"group":7,"requested_state":"ON","brightness":128,"transition":3,"delivery":"confirmed","readback":"queued"}
```

- Use only `ON` and `OFF` strings. Comparison with ON is case insensitive. **Every other string selects OFF**, including a typo. Missing or non-string state and malformed JSON are ignored. Validate requests before publishing.
- Brightness defaults to 255, truncates and clamps to 0–255. Transition defaults to zero and truncates to whole nonnegative seconds. Non-numeric values fall back to defaults except that booleans act as 0 and 1. Send JSON numbers.
- ON at 255 with zero transition uses ON. Other ON values use a ramp. OFF uses OFF regardless of the other fields. Use explicit OFF to turn off.
- A positive confirmation yields `confirmed` and `queued` or `queue-failed`. The latter means delivery succeeded but readback could not be scheduled. `rejected-before-send` covers invalid lighting applications. `rejected` indicates a negative confirmation. `uncertain` covers missing confirmation or lost transport. Failures may include `error` and use `not-requested` for skipped readback. Avoid automatic retries on uncertainty.
- A state message such as `{"state":"ON","brightness":128,"transition":3,"cbus_source_addr":null}` can be a requested-state echo. It does not update the C-Gate physical cache. An observed value can also lack a source. A source alone cannot establish freshness. Compare independent observations for the correct application and group.
- A binary ON report may lack brightness. Repeated reports are deduplicated, and a binary ON need not overwrite a known nonzero brightness. Do not expect one state message per request. Receipts lack a caller correlation ID. Serialize requests for a group when correlating them externally.

Inspect the traffic on a **local test broker** with Mosquitto clients. Run the subscriber first. The last line operates a light if used with a live broker.

```sh
mosquitto_sub -h 127.0.0.1 -p 1883 -v \
  -t 'homeassistant/light/cbus_7/#' \
  -t 'homeassistant/binary_sensor/cbus_7/#' \
  -t 'homeassistant/binary_sensor/cbus_cmqttd/state' \
  -t 'cmqttd/cbus/command_result'
```

```sh
mosquitto_pub -h 127.0.0.1 -p 1883 -q 1 \
  -t homeassistant/light/cbus_7/set \
  -m '{"state":"ON","brightness":128,"transition":3}'
```

### Startup and recovery

The selected project network supplies group names. Unlabelled observations can create discovery records lazily. At startup the daemon requests binary then level status for each configured lighting block. Group 255 is excluded when choosing blocks from project labels. With no configured lighting applications it scans the lighting range. Setting `--status-resync 0` suppresses periodic sweeps. Startup and reconnect can still generate traffic.

A broker reconnect restores subscriptions, discovery and cached retained state. A C-Bus disconnect invalidates physical data and sets bridge availability OFF. A replacement PCI connection gets a new generation, restores availability and triggers a sweep. A queued command waiting for a connection can run after recovery. A command with uncertain delivery is never silently replayed by the confirmed lighting path. Clean shutdown explicitly publishes OFF. The MQTT last will covers an unexpected disconnect.

[Topics](../rust/cbus-mqtt/src/topics.rs) · [parser](../rust/cbus-mqtt/src/command.rs) · [discovery](../rust/cbus-mqtt/src/discovery.rs) · [gateway](../rust/cmqttd/src/gateway.rs) · [recovery tests](../rust/cmqttd/tests/system_resilience.rs)

## C-Gate command clients

A plain command connection normally uses TCP 20023. The standalone mock defaults to 20033. Server TLS, optional client certificates, ACCESS policy and the optional programming token are separate controls. The broker has independent TLS and credentials. Check [listener configuration](configuration.md#embedded-c-gate-service) before connecting.

1. Read the `201` greeting. A TCP accept alone does not prove readiness.
2. Send one command line ending CRLF. Use a unique bracketed tag per in-flight command. For example, send `[17] APIVER`. The tag is text and is unrelated to a PCI confirmation character or a STORE tag.
3. Collect matching tagged replies. After the three numeric digits, a hyphen means continuation and a space means completion. Preserve the final payload too. Different commands use different success codes. Handle asynchronous events separately. A single socket read can contain fragments or several lines.
4. The embedded reader limits a line to 1 MiB and a here-document to 16 MiB. Use the command-specific reader for XML and here-documents. In particular, preserve embedded newlines in DBGETXML and respect upload delimiters. Prefer the [Python client](../toolkit-cli/src/cbus_toolkit/cgate.py) for mixed replies, errors, limits and event handling.
5. On disconnect discard connection-local assumptions. Re-establish authentication, project selection and subscriptions. Inspect issued locks, session state and persistent effects before attempting any interrupted operation.

On either Rust server, `HELP *` lists visible help and `HELP` accepts multiword topics. `APIVER` and `APIVER DETAILS` expose the compatibility profile. On the daemon, read `CMQTT CAPABILITIES` for implemented routes and limits. A syntax error for a help topic can coexist with an implemented command. See [the Java comparison](cmqttd-cgate.md#command-discovery-and-unit-identification).

### Local smoke test

From the repository root, after [installing the CLI](../toolkit-cli/README.md) and [building Rust](commands.md), start the mock in one terminal.

```sh
rust/target/release/cgate-mock --bind 127.0.0.1:20033
```

In a second terminal, use the local virtual environment. These read-only commands use separate connections.

```sh
toolkit-cli/.venv/bin/cbus-toolkit cgate --host 127.0.0.1 --port 20033 exec 'HELP DEBUG'
toolkit-cli/.venv/bin/cbus-toolkit cgate --host 127.0.0.1 --port 20033 exec 'APIVER'
```

For operations that depend on earlier commands, keep one connection open with a typed workflow or `cgate run`. The mock has its own [bounds and semantics](cgate.md). For the combined service, use the [staging rehearsal](deployment-rehearsal.md).

### Events, access and command results

| Surface | Use |
| --- | --- |
| Command socket | Tagged replies and subscribed events. Keep status and event traffic separate from the reply accumulator |
| 20024 | Default event server. CONFIG may change it, disable it or select an outgoing event socket. Command TLS restricts the plaintext event server to loopback inside the container |
| 20025 and 20026 | Optional load-change and configuration-change streams. The default Compose file does not publish them |
| `EVENT_CHANNEL`, `LOCK`, `UNLOCK` | Connection-scoped subscriptions and advisory locks. Programming locks are separate |

Use `LOGIN` to inspect the session level. Protect credentials in transit and keep them out of logs. An unmatched peer may have only recovery access. Access to a command family does not imply every selector is allowed. For example, raw byte writes require Program and the live `allow-recall-write` setting. `SAVE_TO_NVM` requires Clipsal. See [extra handlers](cmqttd-cgate.md#extra-java-handlers-in-cmqttd).

A 200 can mean delivery, a local change or acceptance into a queue. Check the operation's completion contract. A 400 can indicate bad syntax or an obsolete operation, 401 an invalid target, 408 an operation failure, 420 an access denial, 521 an unavailable unit and 522 a unit error. Preserve the exact message. A 600 asks for confirmation. A restart requires `CONFIRM` as the very next command on the same connection and causes an exit with code 126. The service supervisor handles relaunch.

### CI selector reference

The [daemon handler](../rust/cbus-cgate/src/service/legacy.rs) accepts `CI id GET selector target start count` and `CI id SET selector target start count value`. A bare network uses default application 56. A fully qualified application looks like `//DEMO/254/56`. Arguments are decimal. Count is 1–256, or at most 8 for byte reads. Use count 1 for setters. The optional programming login applies to the whole family. The minimum role is Operate, with additional checks for byte access.

For example, `[41] CI levels GET 2 254 7 2` may return `[41] 310 levels 128 0`. Here `41` is the outer C-Gate tag, `levels` is the CI identifier and the values are for groups 7 and 8. A missing target can return `311 id 0`. A 310 reply can contain negative per-item results. Check the values before using them.

| Selector | Operation | Addressing and effect |
| --- | --- | --- |
| 1 | Read error queue | Start 0 returns the global result. A bound network number consumes one queued error. The implementation covers connection loss |
| 2 | Read or set level | Group index. Missing group is −1 and a known group without a level can be −2. SET uses the stored ramp time and sends a lighting command |
| 3 | Read terminal level | Index `4 × unit + channel`. Derived from stored group assignments and observed lighting levels |
| 4 | Read packed states or switch | Up to 16 groups per integer, first group in bit 0. A positive level sets the bit. SET sends ON for a positive value, otherwise OFF |
| 5 | Read unit count | Number of physical units in the network model |
| 6 | Read group count | Number of observed levels for the application |
| 7 | Read extended terminal level | Index `16 × unit + channel` with the same assignment limitations as 3 |
| 8 | Read status | Debug role. `256 × unit + offset` selects GETSTATUS |
| 9 | Read or write parameter | Program role. Same index as 8, using RECALL or a single-byte STORE. Writes require `allow-recall-write=yes` |
| 10 | Read current sense | Index `16 × unit + channel`. Uses the cached IDENTIFY 15 sample for supported devices |
| 11 | Read device status | Catalogue-dependent result. Selected DIN Pro classes return −2 and unsupported entries return −1 |
| 12 | Read light level | Supported PE cell sample converted to integer lux with `25 × exp(raw / 52)` |
| 13 | Read temperature sample | Supported two-byte sensor value, high byte first. Divide by 256 for the fixed-point reading |
| 14 | Read unit presence | Physical 0, database-only 2, absent −1. These are model states |
| 15 | Refresh one sample | SET performs device I/O for the unit at start. The class selects status offset 153, 14 or 0, or IDENTIFY 15. Check the matching selector afterwards. GET returns 0 without a refresh |
| 16 | Read or set ramp duration | Per-group, in-memory seconds used by selector 2. Cleared on connection loss |

Byte ranges crossing offset 255 continue at offset zero of the next unit. A failed read segment contributes −1 values. A failed write may produce −2. A successful refresh request alone does not establish a fresh sample. These handlers implement a subset of vendor class behavior. For raw STORE, NVM, DEBUG and synthetic frame limits see [the daemon handler table](cmqttd-cgate.md#extra-java-handlers-in-cmqttd).

## Project, database and device boundaries

| Layer | How to verify |
| --- | --- |
| XML or CBZ input | Reopen the saved output and check project, network, unit and group identities. Keep the original separately |
| Daemon repository | Query the exact database object, verify the save, then check after reload if persistence matters |
| Live PCI observations | Check online state and the latest matching report. A database unit can exist with no hardware present |
| Programming parameters (PP) | Bind the exact network lock, unit, firmware and decoded specification. Verify with a fresh physical LOAD. A database target under `/db/` has different effects |
| Nonvolatile device memory | Check any required commit status and independently verify persistence under an approved device test |

A single project save does not atomically commit a PP write, a device reset and MQTT state. Preserve failed-operation evidence. For DALI and selected-serial work, follow the [DALI journal](cgate-dali.md) and [serial verification](rust-selected-serial-routed.md) procedures. For device-specific Toolkit workflows see [implementation status](../toolkit-cli/docs/implementation-status.md).
