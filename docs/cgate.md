# C-Gate compatibility

For [client sessions](integration.md#c-gate-command-clients), [command routing and LOGIN](cgate-paths.md) or [the five additional daemon handlers](cmqttd-cgate.md#extra-java-handlers-in-cmqttd), use the linked service references.

For the physical C-Gate service embedded in `cmqttd`, see [supported operations
and replacement status](cmqttd-cgate.md). It shares the real CNI with MQTT and
provides persistent local/session behavior plus the guarded direct and
one-to-six-bridge physical reads and writes listed
in that replacement guide. Selector, vendor-format, device and hardware
acceptance limits remain explicit. The rest of this document describes the
separate mock.

`cbus-cgate` provides a bounded, stateful C-Gate 3.4 command model. `cgate-mock` exposes that model over TCP for integration tests and local tooling.

The user-facing client is [`cbus-toolkit cgate`](../toolkit-cli/README.md#c-gate-and-pci), implemented in Python. It connects to a native C-Gate server for online workflows, or to `cgate-mock` for local tests. Set `--port 20033` explicitly when using the mock; the client's default plain TCP port is 20023. This document describes the Rust server's compatibility, while the [Toolkit feature ledger](../toolkit-cli/docs/implementation-status.md) tracks end-to-end workflow parity.

## Command coverage

The registry contains:

- 224 command headings from C-Gate manual section 4.5.
- 268 command paths recovered from the registered command inventory.
- Three additional recovered roots, `ID`, `SEND` and `START_BACKGROUND_JOB`.
- 434 unique paths after overlaps are removed.

Tests assert the inventory sizes, uniqueness, help exposure, parser reachability, and dispatch reachability. Unknown commands return an error response instead of silently succeeding.

## Stateful behavior

The model tracks projects, databases, networks, units, group levels, labels, locks, sessions, event modes, programming sessions, access entries, and a sandboxed FILE virtual filesystem. Core `PROJECT`, `DB`, `NET`, `GET`, `SET`, `LIGHTING`, `EVENT`, `PP`, the five maintained `ACCESS` paths, and all seven maintained `FILE` paths mutate and read this state. FILE supports binary base64 upload/download, SHA256, directories, deletion and replacement backups without opening host paths. `PROJECT ARCHIVE`/`RESTORE` with a non-`cmqttd:` name exchange native Schneider project archives (`.zip`, `.gz` or raw) under `Projects/archived/` in that namespace; see [cmqttd C-Gate compatibility](cmqttd-cgate.md) for the formats admitted. Application families and private registered commands have deterministic handlers so clients can exercise every command path without physical hardware.

The TCP server shares model state across connections. Project selection remains connection-local. Subscribed clients receive event fanout according to their `EVENT` mode, while command replies retain their client tag and C-Gate continuation/final-line framing.

## Wire behavior and bounds

- Default listener: `127.0.0.1:20033`.
- Tagged commands use `[tag] COMMAND ...` syntax.
- Reply continuations use a hyphen after the status/tag prefix; the final line uses a space.
- Input lines are limited to 1 MiB.
- Here-document bodies are limited to 16 MiB.
- The library event queue defaults to 4,096 entries and emits an overflow marker when it fills.
- Each TCP peer admits at most 512 complete event/reply batches and 32 MiB of active/queued wire payload. An originating command's events and complete reply form one batch, so continuation rows and documents remain contiguous. Budget exhaustion or a ten-second batch write timeout closes that peer; unrelated clients continue. A command may already have executed when its receipt is lost, so reconnection does not authorize replay.

These limits exclude allocator metadata, socket buffers, transient response
formatting, the shared model and aggregate clients. Input reading retains at
most the one MiB line limit plus one byte and drains oversized rows to their
delimiter. The [delivery vector](../rust/testdata/vectors/cgate_mock_delivery_bounds.json)
and `rust/cbus-cgate/tests/tcp_delivery_bounds.rs` cover controlled slow peers,
framing, cancellation and no replay with owned loopback sockets. Native-server
overflow semantics and hardware/load acceptance remain separate work.

## Programming and unit specifications

Programming rights are enabled by default in `cgate-mock`. Use `--deny-programming` to deny programming sessions. Pass `--unitspec DIR` to load catalogue-backed parameter metadata. The loader supports includes, ordered fields, last-definition overrides, containment checks, structural numeric validation, an eight MiB file limit, and a 128-file include limit.

Vendor unit-specification files are not included. Without them, programming sessions still operate with spec-free behavior where the model permits it.

## Compatibility boundary

The server provides complete command dispatch and stable protocol-shaped behavior for automated clients. It does not connect to a physical C-Bus network, persist its in-memory projects across restarts, or reproduce every timing characteristic and device-specific side effect of Schneider C-Gate. Hardware discovery, firmware transfer, port probing, and specialist application commands are deterministic simulations.

The separate cmqttd service persists the complete maintained ACCESS family.
Its boundary intentionally differs from the native daemon: passwords are
digest-only and redacted, LOAD/SAVE use internal snapshot identities, a missing
snapshot cannot replace the active list, and a failed hostname resolution
cannot poison future connections. Consult [the replacement ledger](cmqttd-cgate.md)
before treating mock ACCESS behavior as the deployed security contract.
