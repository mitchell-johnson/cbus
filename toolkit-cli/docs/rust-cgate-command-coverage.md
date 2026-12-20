# Rust C-Gate command coverage

The [Rust routing index](../../docs/cgate-paths.md) combines two original sources and later handler registrations.

- all **224** headings in section 4.5 of the 2024 C-Gate 3.4 manual; and
- all **268** subcommand registrations recovered from the supplied C-Gate
  bytecode, including private Toolkit families such as `PP`, `DALI`, `FILE`,
  `PROGRAMMER`, `DEPLOY_QUEUE`, `EVENT_CHANNEL`, `TRANSFORM`, `ACCESS`, and
  `REPOSITORY`.

The sources overlap in 61 places and define 431 unique paths. `ID`, `SEND`
and `START_BACKGROUND_JOB` bring the primary inventory to **434 paths**.
The 11 supplemental paths and the [Java root-name census](../../docs/cmqttd-cgate.md#java-registrations-outside-the-maintained-matrix)
are tracked separately. The
manual PDF has SHA-256
`812f84b0206b8714e6780b80ea5dfe6347357530aa899f6aecc0f7da8f44c97b`; the
audited C-Gate jar has SHA-256
`3ec483945102b1355e06163e3ec964797629eb1c5aa50a525f859e5f14ced630`.
The executable inventory is in `rust/cbus-cgate/src/manual.rs`. Tests fail if
the public count, bytecode-registration count, uniqueness, or dispatcher
coverage changes.

Core Toolkit operations have dedicated native-shaped implementations:
project and repository lifecycle, database safe and unsafe verbs, CGL,
network lifecycle and discovery, object reads and writes, XML and JSON
envelopes, calculator, event subscriptions, application levels, labels,
triggers, enables, named scenes, unit conversion, and PP locks/sessions,
catalogue reads and raw data. The standalone `cgate-mock` keeps physical patch
execution as an explicit failure; the embedded cmqttd service has the verified
manifest executor described below.
Legacy `GET`, `SHOW`, `DO`, `ON`, `OFF`,
`RAMP`, `TERMINATERAMP`, `REPORT`, `NEW`, `OID`, and macro `RUN` spellings are
also implemented.

The remaining application and private families use a declarative stateful
model. They validate the registered command and argument shape, retain state,
emit events, and implement list/delete/session behavior. This includes every
air-conditioning, audio, clock, media transport, measurement, security,
short-message, telephony, temperature, DALI, deploy-queue, programmer and event
channel registration. The private `FILE` family uses a bounded in-memory file
store with real SHA-256; database save/load and named scenes also round-trip
in memory.

This is complete command support for the Rust **in-memory C-Gate model**. It is
not a claim that a hardware-free process performed physical C-Bus operations.
Commands that inherently require serial/CNI hardware—DALI discovery and
commissioning, port probes, topology exploration, live application telegrams,
physical clock traffic and network learning—produce deterministic modeled
state and native-shaped responses without claiming a bus-side effect. Server
files, access entries, database snapshots and shutdown confirmation are also
process-local; `SHUTDOWN` confirms the modeled operation but deliberately does
not kill the test server. The separate Rust service embedded in `cmqttd`
implements the physical and durable-local routes in the
[cmqttd replacement ledger](../../docs/cmqttd-cgate.md). All 432 non-obsolete
primary inventory paths are routed there, but a routed path can still reject an
unsupported selector and cannot by itself prove a physical device effect.

The embedded service now has physical direct-network implementations for the
maintained `IDENTIFY OFF/ON/RAMP/TERMINATERAMP`, `SHORTMESSAGE REFRESH/SEND`,
and `EREPORT MESSAGE` leaves. They validate address, arity and native ranges
before I/O, send once through the shared PCI, require a correlated confirmation
and never replay an outcome-uncertain command. Incoming traffic retains source
identity on event fanout, with no invented MQTT state. Short Message SEND is a
documented compatibility repair rather than byte-for-byte vendor reproduction:
the retained C-Gate 3.4.0.2001 outbound encoder produces malformed length,
text and number/symbol flags while still reporting success, so cmqttd emits
real UTF-8 using the coherent layout accepted by the native inbound decoder.
Exact oracle evidence and vectors live in
`rust/testdata/fixtures/native_cgate_remaining_applications.json`,
`rust/testdata/fixtures/native_cgate_shortmessage_flags.json`, and the
`identify.jsonl`, `shortmessage.jsonl`, and `ereport.jsonl` vector files.

The embedded cmqttd service implements all five maintained ACCESS paths plus
native-shaped LOGIN/LOGOUT session levels. Active rows and LOAD/SAVE snapshots
are durable local state and perform no PCI I/O. Its security boundary is
intentionally safer than the vendor daemon: credentials are digest-only and
LIST-redacted, snapshot names cannot traverse the host filesystem, a missing
LOAD cannot replace the active policy, and unresolved address rows never enter
the list or poison later connections. Fresh/pre-ACCESS state remains reachable
through Docker/NAT until address admission is explicitly changed; unmatched
peers can still present a configured recovery token without gaining access to
other commands first. These differences are pinned in
`native_cgate_access.json` and the real-daemon `system_cgate_access.rs` test.

The embedded cmqttd service also implements thirteen PP
administrative/catalogue/session-memory paths and the runtime PROGRAMMER queue.
Catalogue and LOAD_FROM_FILE access is confined to `--cgate-unitspec`; raw
memory belongs to an owned staged session. START now acknowledges
asynchronously and executes TEST plus all eight retained PP/DALI instruction
types through the existing service backends. STATUS exposes the active queue
count and countdown; first failure is terminal and no physical command is
automatically replayed. `PP WRITE_PATCH` accepts a strict controlled-FILE
`cmqttd.pp-patch/v1` manifest and runs the recovered physical
disable/write/full-verify/version/enable pipeline with current-version and
live-identity checks. Manifest firmware bounds use native case-sensitive lexical
ordering, catalogue-constrained selectors require matching saved metadata, and
non-overlapping blocks occupy at most the effective 136 bytes inside ranges
114–241 and 247–254. The version parameter is `0xF2`; ordinary blocks use tag
`0x73`, `0xF7` uses its returned unlock challenge, and target `FF` is reserved
while an explicitly admitted current `FF` enables manual recovery. An
already-target unit is verified read-only when blocks/control match or receives
an enable-only repair; the third disposition is the full pipeline. SIMULATE
validates without I/O; PATCH_VERSION exposes the manifest version, or reproduces
the native missing-patchset 408 when absent.
This is the embedded cmqttd path; the standalone `cgate-mock` patch executor
remains an explicit failure. The proprietary Schneider `patchset.zip`
container is not ingested. Retained evidence is
in `rust/testdata/fixtures/native_cgate_pp_programmer.json`, with real-daemon
coverage in `system_cgate_pp_programmer.rs`.

The embedded service has a dedicated implementation for all five
`DEPLOY_QUEUE` paths. LIST, terminal DELETE and typed DELETE_ALL are local
volatile administration. ADD validates and registers an INIT task, returns
immediately and runs it through the PROGRAMMER worker. RETRY accepts only a
queued terminal task and is the sole operation that deliberately reinitializes
and re-executes it. Transitions publish `updated-entries`, `started` and
`ended`; a first fault also publishes one structured cmqttd `debug` receipt.
Exact sanitized evidence is in
`rust/testdata/fixtures/native_cgate_deploy_queue.json`; the real-daemon test
verifies asynchronous execution, first-fault/no-automatic-replay behavior,
restart volatility and MQTT continuity.

Seven maintained Identify, Short Message, and Error Reporting leaves are now
physical: `IDENTIFY` ON/OFF/RAMP/TERMINATERAMP, `SHORTMESSAGE` REFRESH/SEND,
and `EREPORT MESSAGE`. Their retained family roots remain local help endpoints.
Physical `ACCESS_CONTROL CLOSE/LOCK` validates direct application 213 plus
zone/point bounds and sends the retained SAL exactly once with correlated
confirmation; this proves interface delivery rather than controller state.

The embedded runtime also implements `NET OPEN`/`NET CLOSE` and `PROJECT
START`/`PROJECT STOP` without surrendering cmqttd's shared PCI/MQTT transport.
Direct `NET UNRAVEL`, selected-address `NET UNRAVELUNIT`, and `DO ... UNRAVEL`
use a complete known-serial inventory, independently empty destinations,
exact-once selected-serial writes, per-move checks, and a generation-guarded
final inventory. `TOPOLOGY EXPLORE` performs physical MMI discovery while
reusing the active endpoint or closing each temporary supported interface.
The retained help/runtime/class evidence is in
`native_cgate_net_lifecycle.json`; service and real-daemon tests pin transport
ownership, MQTT continuity, parser boundaries, and reconnect-safe commits.

The embedded service also implements the formerly fail-closed local catalogue
and CGL paths:
`APPLICATIONS GET_CATALOG` streams a bounded, XML-validated operator catalogue
from `--cgate-unitspec`; `CALCULATOR TEST` evaluates durable database units
against the operator-supplied `cbusunits.xml`; and CGL 1.1 JSON `IMPORT` and
`EXPORT` round-trip the modeled network/application/group/level label graph
over known database routes. These paths never read physical state or program a
controller. `REPOSITORY USE 1` is an idempotent selection of cmqttd's sole
repository, `PROJECT REPAIR` performs an atomic JSON round-trip validation, and
all five `TRANSFORM` leaves operate in the controlled FILE namespace over the
versioned `cmqttd-portable-project-v14` SQLite container. Private Schneider
schemas and arbitrary host paths remain rejected. Exact envelopes, arithmetic,
CGL rules and portable repository boundaries are pinned in
`rust/testdata/fixtures/native_cgate_repository_transform.json`.

The legacy database tranche is routed end to end. `DBADD`, recursive fresh-OID
`DBCOPY`, `DBNEW`, tags, scalar mutation, recursive delete and network rename
are durable local operations. `DBSETXML` covers scalar-field documents and
complete typed Unit, Level, NetVar, Group, Application and Network/Interface
trees: it validates before mutation, atomically replaces the old subtree, and
returns the submitted root as `301 OID=...`. The Python interop suite drives
Unit and Application/Group/Level forms through the production client. Complete
Network documents containing Unit and Application are covered by separate
Rust tests; the [owned original-service combined fixture](native-cgate-dbsetxml-combined-vm.md)
adds a narrow mapper and omitted-child oracle without establishing exact Rust
parity for unknown namespaced XML. Broader combined forms and private vendor
XML formats remain outside the retained native contract. `DBCREATE`,
`DBUPDATE`, and `DBVERIFY` first obtain a generation-guarded physical inventory,
then respectively replace, merge, or compare the durable model with atomic
commit and rollback behavior.

Fourteen family roots now reproduce the exact retained C-Gate 3.4 help
envelopes for bare, literal `?`, and `HELP` forms. Nine of those roots are in
the original 431-path inventory (`CGL`, `CLOCK`, `ENABLE`, `EREPORT`, `LIGHTING`,
`SHORTMESSAGE`, `TEMPERATURE`, `TEST_SPAM`, and `TRIGGER`). The other five
parent roots are pinned in the separate supplement. These local help endpoints
do not change any child command's capability class. Together with the NET
lifecycle, deploy-queue, remaining-application, legacy-database, catalogue,
calculator, bounded CGL, and general-object tranches, the matrix now contains
**232 physical, 200 local/session, 0 blanket fail-closed, and 2 obsolete paths**.
The obsolete rows are `NET CHECK_UNRAVEL` and `NET STATE_INTERVAL`; all 432
non-obsolete primary paths are routed, and the separate rejected class is empty.
`CMQTT CAPABILITIES` reports
`full_cgate_command_path_coverage: true` and
`full_cgate_compatibility: false`. The
separate non-inventoried supplement contains 11 rows. Help evidence is in
`rust/testdata/fixtures/native_cgate_family_help.json`.

The false full-compatibility flag preserves the remaining boundaries inside
routed commands: typed DALI/session selectors and routed mutations can refuse
before I/O; Schneider patch, repository and archive formats are private; the
ACCESS model and portable transforms deliberately differ from native storage;
and tests cannot establish every device family, bridge, adapter, timing,
power-loss or physical-persistence outcome.

Within the routed physical PP selector, `direct`, page-aware `paged`/`ncc`, OEM
`edlt`/`giu`/`sgiu`/`dali`, and `goc`/`gocbyt`/`goc2` methods use exact
Reply-Network-correlated selectors, reads, writes, and verification. The
`direct`, `paged`, and `ncc` lock paths require the exact one-byte Reply Network
challenge and PCI confirmation before their exact-once tagged STORE and
complete routed readback. A changed `ncc` session then performs the routed
C-Bus 3 Save-to-NVM EXECUTE/POLL sequence with exact route, unit, group and
operation correlation. Its availability is advertised separately as
`physical_pp_routed_nvm_commit`. This
narrows a selector boundary without changing the original 431-path command inventory or
the false full compatibility flag.

The embedded endpoint also implements the native general object and discovery
surface used by command files and inventory clients: silent untagged `#`/`//`
comments, 301 `OID`, native timestamped `BROADCAST_EVENT` fanout, the `SHOW`
alias, native-shaped
`REPORT`/`TREE`/`TREEXML`/`TREEXMLDETAIL`, and durable idempotent `NEW`
UNIT/GROUP/PHANTOM creation. Tree output combines the already observed
physical cache with durable database objects and never treats a TREE flag as
permission to run an implicit bus scan. A NEW UNIT is a database record until
an independent physical discovery observes it.

SHOW covers ordered `?`/`??` discovery and `*`/named reads across `cgate`,
projects, project C-Bus, project, network, application, group, unit, and
output-terminal objects. Native matrices pin caller-cased named reads,
canonical terminal aliases, foreign-project lookup, missing-object errors,
and application/child schemas for IDs 25, 48, 95, 172, 192, 202, 203, 205,
208, 223, 224, 228, and 238. The parser fixture distinguishes the captured
GET/SHOW trailing-token tolerance from strict XML/NET TREE flag grammar. The
NEW fixture covers address limits, unsupported application children, and the
different known- versus unknown-unit firmware-token rules. The tree fixture
pins application labels, `Groups` versus `Net Vars`, states, ordering, and XML
detail framing across the retained application classes.

Exact native evidence is in `native_cgate_general_tree.json`, the 62-command
`native_cgate_show_objects.json`, the 69-row `native_cgate_show_audit.json`,
the 78-row `native_cgate_show_appclasses.json`, the 18-row
`native_cgate_show_parser.json`, the 25-row `native_cgate_new_bounds.json`,
and the three-row `native_cgate_tree_appclasses.json`. Replay compares tagged
status, ordering, fields, and framing exactly. Process-specific host/IP/JVM
metrics and scheduled timestamps are shape-validated and then normalized only
where each fixture declares them volatile. `system_cgate_general_tree.rs`
verifies the real daemon boundary and no command-induced PCI traffic.

`BROADCAST_EVENT` is now a local/session path in both C-Gate frontends. Native
build 2001 accepts its minimal and payload forms, returns exact `200 OK.`, and
emits one timestamped level-three `703 cmdN - broadcast_event` line to eligible
EVENT subscribers without PCI, MQTT, or persistent-state effects. The optional
LOGIN gate requires authentication before cmqttd accepts the command. Exact
evidence is in
`rust/testdata/fixtures/native_cgate_broadcast_event.json`.

Current verification is:

- Rust unit, server-integration, TCP, and system tests for the modeled and
  hardware-backed paths;
- exhaustive dispatch checks for all 224 manual headings and all 268
  bytecode registrations;
- stateful tests for application/config/clock/lock commands, legacy lighting,
  named scenes, database snapshots, hidden files/SHA-256, deploy queues and
  DALI registration families;
- Python interoperability tests using the production `CGateClient` and typed
  Toolkit wrappers against freshly built Rust services; and
- warning-free `cargo clippy -p cbus-cgate --all-targets -- -D warnings` plus
  `rustfmt --check`.

The command inventory test proves that a documented or registered command can
never fall through to `400 Unknown command`. Dedicated behavior tests and the
Python suite verify the stateful paths used by this repository. Hardware
acceptance remains separate because an in-memory model cannot prove a physical
device changed state.
