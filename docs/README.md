# Documentation

## Start here

| Task | Read first | Reference |
| --- | --- | --- |
| Understand which process owns a connection or a file | [System architecture](architecture.md) | [Configuration](configuration.md) |
| Decode a capture or follow a lighting command | [Wire protocol](wire-protocol.md) | [Application codecs and limits](protocol.md) |
| Connect MQTT, Home Assistant or a Python client | [Integration walkthrough](integration.md) | [Command-line programs](commands.md) |
| Check a C-Gate operation | [Searchable command index](cgate-paths.md) | [Daemon behavior](cmqttd-cgate.md) and [mock behavior](cgate.md) |
| Install or update Docker on the Mac mini | [Operations and recovery](operations.md) | [Staging rehearsal](deployment-rehearsal.md) |
| Commission devices or investigate failed changes | [Toolkit workflows](../toolkit-cli/README.md) | [DALI](cgate-dali.md) and [selected serial](rust-selected-serial-routed.md) |
| Check acceptance | [Status](status.md) | [Tests](testing.md) and [evidence register](../toolkit-cli/docs/parity-register.md#current-result) |

## Reading the evidence

The live guides describe the maintained code. Dated reports retain the counts and results from their own revisions. Some citations in the generated [Toolkit surface census](../toolkit-cli/docs/toolkit-surface.md) and [macro reference](../toolkit-cli/docs/macros.md) point to privately installed help pages under `toolkit-cli/research/vendor/toolkit-help/`. Those pages are absent in a public checkout. Use the committed descriptions and [implementation status](../toolkit-cli/docs/implementation-status.md) without the vendor installation.

## Detailed guides and evidence

The repository contains the Python Toolkit CLI and a Rust workspace for MQTT bridging, protocols, and testing. These documents describe how the components fit together.

- [CNI transmission window benchmark](benchmarks/cni-window.md) compares switching latency, retries and observed transitions across 120 commands.
- [Toolkit CLI guide](../toolkit-cli/README.md): installation, project editing, commissioning, and detailed command examples.
- [Toolkit feature status](../toolkit-cli/docs/implementation-status.md): completed functions, device profiles, acceptance evidence, and outstanding parity work.
- [eDLT selector callbacks](../toolkit-cli/docs/edlt-scene-selector-control.md): complete ordered choice views and explicit retained application, trigger, action and dynamic-label bindings.
- [eDLT selector database limits](../toolkit-cli/docs/edlt-scene-selector-metadata.md): actual inventories, parent Add ordering, creation timeline refusals and separate save boundaries.
- [eDLT widget control adapters](../toolkit-cli/docs/edlt-widget-control-adapters.md): six AppGroup panels and explicit Scene selection, cycle and status-text callbacks.
- [eDLT dual-key controls](../toolkit-cli/docs/edlt-dual-key-controls.md): Timer, Shutter and Room Courtesy property/binding histories inside one owning parent save.
- [Neo/NeoPro report profiles](../toolkit-cli/docs/project-documentation-neo-profiles.md): 43 exact classes, 59 factory partitions and six couplers' Bistable/group-usage behavior.
- [Large retained repositories](cgate-repository-capacity.md): bounded 256 MiB streaming storage, snapshot-free database reads and sixteen-backup restart/MQTT evidence.
- [eDLT MRA callbacks](../toolkit-cli/docs/edlt-mra-controls.md): three derived audio panels, retained static bindings, explicit Zone macro getter effects and terminal shared-global propagation.
- [MRA integration and validation](../toolkit-cli/docs/feature-batch-2026-10-03-mra-controls.md): completed parent callbacks, current source/fresh-wheel evidence, exact skips and outstanding original/physical acceptance.
- [eDLT automatic Global Programming metadata](../toolkit-cli/docs/edlt-global-image-metadata.md): exact source project/image facts, category copying and independent target preservation.
- [Functional parity register](../toolkit-cli/docs/parity-register.md): versioned source accounting, obligation/evidence schema, validation rules and evidence-derived completion semantics.
- [Toolkit executable surface](../toolkit-cli/docs/toolkit-executable-surface.json): sanitized Toolkit 1.18.0 form, control and event inventory with pinned EXE/MAP provenance.
- [Implementation review and path to 100%](parity-review-and-roadmap.md): independent review, the historical ledger areas, 59 tracked work items, the first delivery batch and explicit gates to 100% acceptance.
- [Technical findings and evidence index — 30 September 2026](technical-findings-2026-09-30.md): published and queued work, source-recovery corrections, canonical domain contracts, test evidence and remaining acceptance gaps.
- [Integrated Toolkit controls batch](../toolkit-cli/docs/feature-batch-2026-09-30-toolkit-controls.md): conversion, wireless, DLT, thermostat and documentor functions, firmware codec admission, source/wheel evidence and historical receipt corrections.
- [IOPE, templates and firmware diagnostics](../toolkit-cli/docs/feature-batch-2026-10-01-iope-templates-recovery.md): controller components, local template stages, lifecycle error projection and focused acceptance.
- [Routed commissioning and documentors](../toolkit-cli/docs/feature-batch-2026-10-01-routed-commissioning-documentors.md): Rust routed apply/verify, independently validated offline reconciliation and bounded Bytecraft/SceneModify reports.
- [Native database conversion and PP persistence](../toolkit-cli/docs/feature-batch-2026-10-01-conversion-pp.md): 30 original conversion results per Rust server, independent scalar/PP namespaces, schema-ordered saves and LOAD advisories.

- [Status](status.md): completed functionality, known limits, and remaining validation.
- [Architecture](architecture.md): data flow and crate responsibilities.
- [Commands](commands.md): installed binaries and examples.
- [C-Gate](cgate.md): command coverage, state model, wire behavior, and limits.
- [Protocol](protocol.md): packets, PCI/CNI transport, MQTT, and project files.
- [Configuration](configuration.md): `cmqttd`, TLS, Docker, and project labels.
- [Testing](testing.md): local checks, test data, CI, and adding coverage.

AI agents should start with the repository's [C-Bus CLI skill](../.agents/skills/cbus-cli/SKILL.md). Its reference set provides command selection, system context, C-Gate wire behavior, and repeatable operating and validation workflows. [AGENTS.md](../AGENTS.md) contains repository-wide agent guidance.
