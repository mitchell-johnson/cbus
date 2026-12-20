# Implementation status

[Command index](cgate-paths.md) · [Current evidence register](../toolkit-cli/docs/parity-register.md#current-result) · [Deployment record](operations.md#deployment-record)

The 434 primary paths and 11 supplements cover 445 contracts. Each still has a partial implementation-acceptance axis. The separate Java registration check covers 108 literal roots. The daemon recognizes them all, including the [five additional handlers](cmqttd-cgate.md#extra-java-handlers-in-cmqttd). Neither count certifies behavior on every device. The historical 431-topic HELP capture and 431 handler-role observations measure different properties.

## Maintained scope

The maintained applications are the Python Toolkit CLI in `toolkit-cli/` and the Rust workspace in `rust/`. The older Python MQTT/protocol implementation, migration harness, and standalone ESP32 firmware are retired.

## Toolkit CLI

`cbus-toolkit` targets Toolkit 1.18.0.2754 / C-Gate 3.4.0.2001. It provides offline XML/CBZ project editing, C-Gate and PCI clients, native project and unit workflows, commissioning, scenes, and supported keypad, sensor, and eDLT configuration. It also includes JSON output, compatibility evidence, and a feature ledger.

Full Toolkit parity remains unfinished. The ledger records 42 feature areas: 18 implemented, 22 in progress, and 2 pending. The simple implemented-row ratio is **18/42 = 42.86%**; it is not an estimate of Toolkit functionality. The machine-readable report still has `complete: false` and `census_complete: false`. See [Toolkit implementation status](../toolkit-cli/docs/implementation-status.md) for per-feature behavior and limits. `cbus-toolkit coverage --require-complete` returns nonzero while completion requirements remain unmet.

## Rust functionality

| Area | State | Notes |
| --- | --- | --- |
| C-Bus wire codec | Complete for the supported packet families | Checksums, PM, PP, DM, CAL including DALI extended controls/replies, SAL, reset, confirmation, error, status reports, JSON conversion, strict and lenient decoding |
| SAL applications | Implemented | Lighting, AIRCON/HVAC, Audio, Security, Measurement, Media Transport, Telephony, Identify, Short Message, Error Reporting, Network Management locate, learn mode, clock, enable control, temperature broadcast, and status request |
| PCI/CNI transport | Implemented | TCP and serial endpoints, framing, initialization, confirmations, retries, reconnection, and adaptive flow control |
| CNI interface discovery | Implemented for the captured IPv4 UDP profile | Exact query and strict CNI2/Wiser reply codec, bounded collection, hidden-product policy, malformed evidence, deterministic JSON in `cbus-tools`; discovery does not prove absence, reachability or physical-network identity |
| MQTT bridge | Implemented | Light commands and state, Home Assistant discovery, binary sensors, time synchronization, status resync, TLS, authentication, and project labels |
| Project backups | Implemented | One-file `.cbz` archives and bare project XML; network selection; application, group, unit, and channel metadata export |
| Unit interrogation | Implemented | Unit discovery and CAL identify/recall queries over a TCP CNI |
| Selected-serial plan verify/apply | Implemented for the strict two-known-serial source-255 scope | Read-only classification plus fresh-before/option-66 gated one-shot apply on one shared PCI connection, durable exclusive recovery journal, no automatic address-command replay within an attempt, and independent post-send verify. The canonical fingerprint is process-local; cross-process safety depends on preserving one stable exclusive journal path, and different paths are not globally deduplicated. Confirmed read probes may retry. Scripted loopback evidence does not establish hardware compatibility, movement cause, or persistence |
| PCI simulator | Implemented as a development test double | Connection startup, local echo, interface options, confirmations, selected SAL handling, and status responses |
| C-Gate command surface | Complete inventory coverage | 224 manual headings and 268 registrations overlap in 61 places. Three more recovered names give 434 unique primary paths |
| C-Gate core state | Stateful | Project, database, network, unit, level, event, lock, session, and programming-session workflows |
| C-Gate specialist families | Deterministic model | All registered commands dispatch; specialist or hardware-facing operations return stable in-memory results rather than controlling physical equipment |
| Embedded physical C-Gate | All primary inventory paths routed; compatibility acceptance in progress | The 434-row matrix is **232 physical, 200 local/session, 0 blanket fail-closed 502, and 2 native-obsolete**; all **432/432 non-obsolete** paths have a primary route (100% command-path routing). Persistent database and confirmed application/DALI/network paths share MQTT's interface; PROGRAMMER and DEPLOY_QUEUE execute PP/DALI work with first-fault termination and explicit-only retry. PP WRITE_PATCH executes the strict controlled-FILE manifest. Repository selection/repair, portable transforms, ACCESS_CONTROL and exact parent help are implemented. `full_cgate_compatibility` stays false for selector-specific refusals, private vendor formats, device/topology/timing limits, and incomplete hardware acceptance. |
| Test infrastructure | Implemented | Compatibility vectors, generated per-vector tests, property tests, in-process MQTT broker, scripted PCI, full-system tests, formatting and lint gates |
| Container image | Implemented | Builds and ships `cmqttd`, `cbus-tools`, `cbus-simulator`, and `cgate-mock` |

## Current limits and outstanding work

The [implementation review and path to full parity](parity-review-and-roadmap.md)
turns the remaining scope into 59 tracked work items across 12 packages, with
a first delivery batch and explicit acceptance gates through deployment. It also explains why category counts and command routing
cannot establish a percentage of full Toolkit functionality.

The [NET SAVE DB milestone](../toolkit-cli/docs/feature-batch-2026-10-01-net-save-db-materialization.md)
adds complete runtime-to-tag materialization, exact named Network addresses,
current database/OID editing and project/repository persistence. The Python CLI
can edit those XML/CBZ rows offline and upload a bounded file through FILE.
Its acceptance remains a closed model workflow; interface opening, native
FILE option restoration, physical results and the complete Toolkit workflow
denominator remain separate work.

- `cgate-mock` is an in-memory compatibility server. The separate C-Gate service embedded in `cmqttd` persists its database and routes every non-obsolete primary inventory path as listed in [its replacement ledger](cmqttd-cgate.md).
- Complete primary routing means every maintained inventory path has a physical or local/session handler. Selector-specific unsupported forms can still refuse before I/O, and this does not establish every native format, device-specific side effect, timing characteristic, topology, or physical result.
- The PCI simulator models the protocol behavior needed by the workspace and test suite. It is not a complete electrical or timing simulation of every C-Bus unit.
- Real-site validation remains necessary for unusual topologies, serial adapters, broker policies, and device families not represented by the committed fixtures.
- Unit specifications must be supplied to `cgate-mock --unitspec DIR` when tests require catalogue-backed programming parameters. The repository does not distribute vendor catalogue files.

Toolkit workflow parity and Rust C-Gate command coverage are separate measures. A mock handler or passing simulator test alone does not establish compatibility with every Toolkit workflow or physical unit.
