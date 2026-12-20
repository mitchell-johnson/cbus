# Architecture

The repository has two application stacks. The Python `cbus-toolkit` CLI handles project editing and commissioning workflows. The Rust workspace supplies the MQTT bridge, reusable protocol libraries, inspection tools, and test servers.

## Toolkit CLI

`toolkit-cli/src/cbus_toolkit/cli.py` exposes the Python command-line interface. Offline commands use project-file editors and device-specific planning modules. Online `cgate` commands use the Python C-Gate client and typed workflow wrappers; direct `pci` commands use the Python PCI transport. These clients can address vendor software or explicitly selected test servers.

The CLI can connect to the Rust `cgate-mock` over TCP. The interop suite drives that server through the same Python client and typed wrappers used in production. The CLI does not require the Rust binaries for offline project work or connections to a native C-Gate server. Its detailed functions and compatibility limits are documented in the [Toolkit guide](../toolkit-cli/README.md).

## Rust workspace

The workspace separates pure protocol behavior from I/O and applications. This keeps packet rules testable without a network and lets the same codec serve the bridge, tools, simulator, and C-Gate test server.

```mermaid
flowchart LR
    Bus[C-Bus network] <--> Endpoint[PCI or CNI]
    Endpoint <--> PCI[Shared PCI client]
    subgraph cmqttd
        PCI --> Pump[Typed observation stream]
        Pump --> Gateway[MQTT gateway]
        Pump --> Service[C-Gate service]
        Gateway --> PCI
        Service --> PCI
    end
    Gateway <--> Broker[MQTT broker]
    Broker <--> HA[Home Assistant]
    Input[Project XML or CBZ] --> Gateway
    Input --> Service
    Service <--> DB[Durable JSON and journals]
    Specs[Decoded unit specifications] --> Service
    Toolkit[Python Toolkit CLI] <--> Service
    Toolkit <--> Input
    Toolkit -. test connection .-> Mock[cgate-mock]
```

The arrows show runtime data paths. `cbus-protocol` and `cbus-mqtt` are libraries.
The embedded service and gateway run inside one daemon. The standalone mock
and simulator run as separate processes and speak different protocols.

## Connection and state ownership

| Boundary | Owner | Lifetime |
| --- | --- | --- |
| TCP CNI, serial bridge or discovered ESP32 | [Transport](../rust/cbus-transport/src/conn.rs) and [daemon setup](../rust/cmqttd/src/setup.rs) | One active connection per bridge. Replacement creates a new PCI generation |
| Confirmation codes, programming and flow control | [PCI client](../rust/cbus-transport/src/pci.rs) | Current connection. Programming replies must match the expected unit and route |
| MQTT discovery, command and readback workers | [Gateway](../rust/cmqttd/src/gateway.rs) | Daemon process. The broker also holds retained publications |
| Selection, subscriptions and advisory locks | [C-Gate service](../rust/cbus-cgate/src/service.rs) | Client connection. Check programming lock ownership separately |
| Database trees, CONFIG, ACCESS and virtual FILE objects | [Repository](../rust/cbus-cgate/src/service/repository_io.rs) | Persistent state on the configured volume. Live bus caches are separate |
| Plans, exports, receipts and client journals | [Python Toolkit](../toolkit-cli/src/cbus_toolkit) or [Rust tools](../rust/cbus-tools/src) | Explicit files and caller-owned output |

## What happens during startup and recovery

1. The daemon parses the broker, one bus endpoint, optional project and listener options. The MQTT label reader selects a network from the input. An embedded C-Gate listener requires a project. Its working database and the input archive are separate resources.
2. The PCI client initializes the interface. MQTT connection handling installs subscriptions, publishes discovery and schedules status probes. Time synchronization and clock replies have independent controls. A running container alone does not prove any peer is ready.
3. The [event pump](../rust/cmqttd/src/main.rs) delivers typed observations to C-Gate and queues work for the MQTT worker. The gateway queue is unbounded. A long broker outage can grow memory usage even while PCI traffic continues. Monitoring should include memory, broker reconnections and command outcomes.
4. The C-Gate service shares the physical client. Its command handlers check access and targets, release database locks for bus I/O where required and validate the current generation before applying physical results. Stateful writes use a separate serialized programming path.
5. Bus loss invalidates live observations. On reconnection both consumers use the replacement client, and status is refreshed. A broker outage follows a separate reconnect path. Neither automatically confirms a pending physical write.
6. A clean stop queues bridge OFF and disconnects MQTT. A container restart loses connection-local state. Reopen sessions and verify the repository and live network independently.

See [wire framing](wire-protocol.md), [integration and delivery semantics](integration.md),
[Docker recovery](operations.md) and [large repository limits](cgate-repository-capacity.md).

## Runtime layers

`cbus-protocol` owns C-Bus values and byte-level encoding. It has no sockets or asynchronous runtime. Packet decoding produces typed packet, CAL, SAL, and report values; the JSON module provides a stable representation for tools and test vectors.

`cbus-transport` owns byte-stream framing and PCI/CNI lifecycle. It opens TCP or serial endpoints, performs PCI initialization, tracks confirmation codes, retries unconfirmed frames, reconnects when configured, and schedules command and status traffic through the flow controller. Its selected-serial layer validates strict plans, performs bounded read-only verification, and gates a one-shot apply behind fresh preconditions and a durable exclusive recovery journal. The `cbus-tools` apply path also reserves a durable canonical-plan marker before sending. By default the marker is beside the journal; `--attempt-store` places it in one operator-selected directory so cooperating processes refuse the same plan across journal directories. This does not exclude independent controllers or prove physical bus ownership.

`cbus-mqtt` owns pure MQTT behavior: topic naming, inbound command parsing, Home Assistant discovery payloads, and project-label extraction. `cmqttd` combines it with `rumqttc` and `cbus-transport`.

`cbus-cgate` contains a synchronous command model and the physical service embedded in cmqttd. That service adds persistent database storage, bounded TCP connections, per-client sessions, and source-correlated device reads using the bridge's existing PCI client. Imported Bridge interfaces form a bounded topology graph; supported discovery, application control, label, programming, and commissioning reads and exact-once writes can route across one to six bridges while direct and remote caches remain separate on the one shared CNI connection. Only capability-admitted physical operations reach the bus; unsupported selector forms return errors before I/O. The separate `cgate-mock` binary retains deterministic in-memory behavior for client tests. See [service status](cmqttd-cgate.md).

## Test layers

`cbus-golden-tests` generates one Rust test per compatibility vector and also generates exhaustive finite-domain cases. `cbus-test-support` supplies a small MQTT broker, fake PCI, child-process handling, and polling utilities. `cmqttd` system tests run the real binary against those components.

Committed fixtures and vectors live under `rust/testdata`; no external migration harness is required.
