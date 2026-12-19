# C-Gate and Toolkit compatibility reference

## Physical service in cmqttd

Use cmqttd's embedded listener for supported real-network operations. It shares
the CNI with MQTT; do not open a competing direct PCI connection or fall back to
Windows for live eDLT static-label reads. Read `docs/cmqttd-cgate.md` for the
current supported operations and remaining C-Gate replacement work. Query
`CMQTT CAPABILITIES` before assuming an operation is implemented. Physical reads:

The embedded service's primary matrix is complete: 434 inventoried paths split
into 232 physical, 200 local/session, no blanket fail-closed 502 paths, and the
two native-obsolete `NET CHECK_UNRAVEL` and `NET STATE_INTERVAL` paths. All 432
non-obsolete paths have a primary route. This does not make
`full_cgate_compatibility` true: selector-specific refusals, private vendor
formats, device/topology/timing behavior, and broad hardware acceptance remain
separate boundaries.

For machine-readable per-path scope, inspect
`toolkit-cli/src/cbus_toolkit/cgate-contract-inventory.json`. It covers the 434
primary and 11 supplement paths with selector, session, target, authorization,
response/event, effect/routing and implementation/acceptance axes. A resolved
routing or LOGIN-gate subaxis is not path acceptance. Preserve every
`partial` and `unresolved` reason, regenerate it with
`toolkit-cli/research/build_cgate_contract_inventory.py`, then regenerate the
parity register; do not hand-edit either generated JSON file.

```sh
cbus-toolkit cgate --host 127.0.0.1 --timeout 120 edlt-labels --network //PROJECT/254
cbus-toolkit cgate --host 127.0.0.1 --timeout 30 edlt-labels //PROJECT/254/p/UNIT
cbus-toolkit cgate --host 127.0.0.1 --timeout 120 edlt-label-audit //PROJECT/254 --baseline labels.json --mode configuration
```

Treat the shared PCI generation as the ownership boundary for volatile C-Gate
results. Guarded physical commands capture the generation and client before
I/O, then hold the generation commit guard through their cache mutation,
invalidation, or success event. If reconnect wins after confirmation but before
that commit, the command returns 408 and leaves replacement-generation physical,
level, application, and dynamic-label observations unchanged. This applies to
lighting and scene invalidation, Trigger/Enable/clock/temperature echoes,
dynamic-label append and clear, FactoryDefault label invalidation,
project-identity changes, discovery, and the final UNRAVELUNIT snapshot/events.

Use the configured endpoint and project address. The network form runs one
whole-network serial refresh (`NET SYNC` plus `NET CHECKUNIT`), reports every
fresh record and reads exact KEYGL5 5.5.00 devices in numeric address order.
Unsupported firmware, unknown or ambiguous identities and per-device failures
remain in the JSON beside successful reads. The physical configurations are
sequential rather than an atomic network snapshot. Physical IDENTIFY4 reads
bracket each selected memory snapshot. The fresh inventory identity is attached
only when both physical serials match it; a mismatch remains a per-unit error
without stale identity attachment. An incomplete report is still emitted and
the command exits nonzero.
Treat a wildcard MMI candidate with a `No units detected` CHECKUNIT result as
an unresolved identity, not proof of physical absence. The network inventory
must remain incomplete while preserving successful eDLT snapshots.

Each successful device read returns physical identity, all 64 static strings
and their widget, page and scene references, a stable-header check and CRC
evidence. The network form then requests `CMQTT LABELS` exactly once at network
scope. Its bounded current-connection SAL observations remain top-level,
network-wide, transient and recipient-unverified; they are never assigned to a
device. A unit-shaped `CMQTT LABELS` request is only a compatibility alias for
the same network ring. The nested observation document's `complete: false` and
`device_readback: false` distinguish it from an inventory of a display's
pre-existing cache. `CMQTT LABELS`, `UNIT READMEM` and `UNIT IDENTIFY` are
cmqttd extensions.

`edlt-labels` also reports saved project `Group/TagsDLT/TagDLT` rows from one
read-only network `DBGETXML` response. `project_group_labels` is network-wide
project metadata and is never attributed to a display. For cmqttd, the CLI
requires `CMQTT CAPABILITIES` to advertise
`saved_project_group_dlt_labels: true` for the requested project, regardless
of whether XML ends with 200 or 344. Native C-Gate's 344 XML is accepted only
after its Schneider service greeting and a 4xx response to that extension.
The pinned native 3.4.0.2001 capture has `400 Syntax Error.` followed by a
successful pipelined `NOOP` (`rust/testdata/fixtures/native_cgate_cmqtt_capability_vm.json`).
Keep this source separate from physical static strings,
current-connection SAL observations, and unreadable device dynamic caches.
Complete `DBSETXML` replacement also accepts a bounded unnamespaced Group
`TagsDLT` collection: omit a new TagDLT OID to have C-Gate/cmqttd issue one,
then retain that OID for edits; replace with an empty collection to remove
the labels. Original build-2001 evidence covers two language-1 text flavours,
save/load, and whole-Network replacement in
`toolkit-cli/docs/native-cgate-dbsetxml-nested-levels.md#nonempty-group-labels`.
This is saved project metadata, not a physical eDLT display-cache write.

`edlt-label-audit` adds one cached `WidgetGroups` getter per successful unit and
creates or compares a deterministic baseline. It reuses the inventory's initial
network synchronization, requires stable serial evidence and excludes transient
dynamic-label observations. Exact/configuration/labels modes separate complete
physical-image drift from decoded configuration and human-facing label drift.
See `toolkit-cli/docs/edlt-label-audit.md`.

A 502 response is a missing backend or failed device operation; never replace
it with saved project data and describe that as a live result.

### PORT discovery and probe commands

cmqttd implements every maintained C-Gate 3.4 `PORT` path:

```text
PORT
PORT LIST
PORT IFLIST
PORT CNISCAN [DESTINATION] [FAST]
PORT CNISCAN2 [INTERFACE] [DESTINATION] [FAST]
PORT PROBE serial|socket|cni|wiser|etherlite ADDRESS
PORT REFRESH
```

Use `PORT LIST` for host serial devices and `PORT IFLIST` for non-loopback
host addresses. `CNISCAN` sends native legacy discovery from UDP 30718 for
three seconds. Without `FAST`, it also attempts a three-second connection to
each advertised port. `CNISCAN2` first performs that legacy scan, then sends
the C-Gate 3.4 CCP read query from UDP 20050 and listens for five seconds. It
reports type, connected status, MAC, padded serial and C-Bus unit address.
Allow at least 10 seconds in a CLI timeout. C-Gate consumes one optional token
after the destination even when it is not `FAST`; a matched `FAST` also
consumes and ignores one following token. cmqttd preserves those parser quirks.

`PORT PROBE` never borrows the shared MQTT PCI. It refuses the configured
cmqttd endpoint with 431, opens a temporary transport, sends DC1+CR, drains,
then requires the six-byte `@2104` echo and returns the filtered serial reply
available after 500 ms. A serial probe configures 9600 8N1, software flow
control, DTR/RTS and performs the retained six-rate PCI baud-detection sequence.
EtherLite first establishes and configures the FAS serial channel. A 230 proves
the native exchange completed; 408 covers
address, type, connection, no-echo, or local port-library failure. Native build
2001 returns 408 for `PORT REFRESH` because serial enumeration is automatically
updated; that is the implemented behavior, despite the older manual's 200
success text.

With `--cgate-auth-file`, `CNISCAN`, `CNISCAN2`, `PROBE`, and `REFRESH` require
LOGIN. Help, LIST, and IFLIST remain open. Discovery can emit broadcast and
probe opens the named endpoint, so use explicit destinations when operating in
an environment where broadcast is inappropriate. Exact evidence is in
`rust/testdata/fixtures/native_cgate_port.json` and
`rust/testdata/vectors/cni_discovery.jsonl`.

### CONFIG commands

cmqttd implements all nine maintained C-Gate 3.4 CONFIG paths. Use the exact
parent command to inspect native-shaped help:

```text
CONFIG
CONFIG GET NAME|*
CONFIG INFO NAME|*
CONFIG SET NAME [VALUE]
CONFIG OBGET OBJECT NAME|*
CONFIG OBSET OBJECT NAME [VALUE]
CONFIG OBRESET OBJECT [NAME]
CONFIG LOAD global|project|all [FILENAME]
CONFIG SAVE global|project|all [FILENAME]
```

The catalogue has 148 registered names. INFO exposes metadata for 142; six
`secure.*` registrations are obsolete and return 408. `GET *` returns the 122
native-listed entries in retained order. Verbs are case-insensitive and
parameter names are case-sensitive. SET and OBSET preserve the dequoted
remaining value, including blank and multiword values. GET and INFO ignore
trailing words, matching the retained server.

Legacy GET/SET resolve global defaults and the selected project's overrides.
Object forms accept literal lowercase `global`, the selected `project`, a
project path, or a network path. Project and network values inherit upward;
resetting a project parameter also removes descendant network overrides.
`OBGET` for a parameter unavailable at that object is a deliberate cmqttd
liveness repair: native 3.4 accepts the command and never sends a response,
while cmqttd returns 408 so clients do not hang.

CONFIG state is command compatibility data in cmqttd's atomic JSON repository.
`LOAD` and `SAVE` retain native response ordering but use bounded internal
snapshots; a supplied filename is only an identity and is never opened on the
host. Ten source-captured global restart effects are implemented. The listener emits native
`761 cmdN - Command: ...` entries and, when its startup
`command.show-responses` value is `yes` (the native default), a `766`
entry for each reply line, including multiline replies and errors. Setting it
to `no` suppresses only the `766` entries after the next restart. A startup
`command.show-time=yes` also emits
`767 cmdN - commandId=<tag> time=<milliseconds>` after completed replies.
Startup `event-millis` controls whether event timestamps include `.mmm`,
and startup `event.display-oids=no` drops the `-` OID column after the source;
`heartbeat-time` starts native-shaped `700` events at the saved whole-second
cadence. A nonempty startup `project.default` selects its named durable
project for each new command session once the project exists in the model;
late project creation activates that original startup name for later sessions.
`CONFIG SET project.default` updates GET
immediately but leaves existing and newly opened sessions on the current
startup selection until the next daemon start. In the no-start native capture,
the default became active after its project loaded. With a nonempty
`project.start`, native selected the configured default even while that
project was absent from settled `PROJECT LIST`. cmqttd retains all durable
projects in its atomic JSON model, so its on-disk loaded-project lifecycle differs.
Nonempty startup `project.start` is sampled as a case-sensitive, space-separated
list of durable project names. Existing names become started in the runtime
`PROJECT LIST` view, duplicates collapse, and missing names do not block later
names. An explicitly saved empty value starts none. Manual project lifecycle commands update that view. Same-process
CONFIG SET/LOAD changes readback but cannot alter which projects were started;
the next daemon launch resamples it. The configured MQTT/PCI project remains
active independently. No vendor project file or additional hardware interface
is opened. Native startup loading is asynchronous; cmqttd builds its bounded
view before opening the listener. See
[`native_cgate_config_project_start.json`](../../../../rust/testdata/fixtures/native_cgate_config_project_start.json)
and [`cgate_config_project_start.jsonl`](../../../../rust/testdata/vectors/cgate_config_project_start.jsonl).
GET reflects SET/LOAD immediately; restart-sampled values retain their
startup settings. Native `CONFIG INFO global-event-level` says `immediate`,
but owned Java 11 captures show the valid 0–9 delivery level is sampled at
startup. For C-Gate `EVENT e+`, 0–2 admit none of the captured event families,
3–4 admit `703` broadcast events, 5–8 also admit `700` heartbeats, and 9
also admits `761/766/767` command traces. Explicit `EVENT e0`–`e9`
subscriptions use their own level independently of the startup global value.
An owned level-7/8/9 event-port receipt adds 938 startup config warnings at
level 8, and 899 debug plus 999 socket-accept diagnostics at level 9. cmqttd
classifies those exact native rows and emits the captured 999/803/899/766
sequence for admitted command connections. Startup 938 warnings and 899 debug
rows remain incomplete; `config_command_accept_diagnostics=true` and
`config_event_catalogue_complete=false` describe that boundary. NOOP returns
the native `200 OK.` reply. It emits a
766 command-greeting event at level 9, returns 400 and omits 761 for unknown
top-level verbs while retaining their 766 error response, and retains 761/766 for known
families with bad syntax. See
[`native_cgate_event_catalogue.json`](../../../../rust/testdata/fixtures/native_cgate_event_catalogue.json).
Same-process SET changes GET but not delivery. `-1` and `10` are also stored;
at startup their observed delivery matches levels 0 and 9 respectively.
Text and blank values are stored and read back, but native startup throws a
main-thread `NumberFormatException` before opening command listeners. cmqttd
leaves its optional C-Gate listener disabled with a diagnostic while MQTT and
PCI continue. Filtering applies only to those source-captured C-Gate event families;
it does not change MQTT, PCI or live C-Bus observations. See
[`native_cgate_config_global_event_level.json`](../../../../rust/testdata/fixtures/native_cgate_config_global_event_level.json).
`accept-connections-from` is a separate immediate command-admission effect
despite native INFO reporting `effective=restart`: numeric IP and resolvable
hostname lists gate new C-Gate TCP connections, and an unmatched peer stays
silent without a greeting. The original admits `LOCALHOST`, `localhost.`, a
resolved loopback DNS name, uppercase `ALL`, and the IPv4-mapped literal
`::ffff:127.0.0.1` for a 127.0.0.1 peer. A denied peer cannot complete native
mutual TLS; cmqttd applies the policy before its own TLS handshake too. The
cmqttd resolver has a two-second per-connection bound and fails closed on DNS
failure. This does not gate MQTT or PCI. Native C-Gate remained denied after
an unresolvable hostname or CIDR-like value followed by `all`; cmqttd permits
recovery by `all` rather than reproducing that failure. IPv6 peer behavior and
native hostname re-resolution timing remain unproven. See the
[original IP receipt](../../../../rust/testdata/fixtures/native_cgate_config_connection_admission.json)
and [hostname/TLS receipt](../../../../rust/testdata/fixtures/native_cgate_config_hostname_tls_admission.json).
C-Gate event entries redact credential-bearing commands and
their response payloads; native C-Gate may expose those bytes. Other
catalogue values remain stored data and do not reconfigure the listener, PCI,
MQTT, loggers, or filesystem. With the optional LOGIN gate armed, SET,
LOAD, SAVE, OBSET and OBRESET require authentication; help, GET, INFO and
OBGET remain open. CONFIG performs no PCI I/O and must not be described as
physical C-Bus state.

`CMQTT CAPABILITIES` publishes the exact command list, catalogue/wildcard
counts, `config_persistence="cmqttd-json"`,
`config_runtime_reconfiguration=false`,
`config_command_admission_numeric_ip=true`,
`config_command_admission_localhost=true`,
`config_command_admission_hostnames=true`, `config_command_admission_tls=true`,
`config_command_admission_ipv4_mapped=true`,
`config_event_transport_server=true`, `config_event_transport_socket=true`,
`config_event_server_command_admission=true`, `config_event_server_tls_loopback=true`,
`config_event_catalogue_complete=false`,
`config_restart_effects=["command.show-responses","command.show-time","event-host","event-millis","event-mode","event-port","event.display-oids","global-event-level","heartbeat-time","project.default","project.start"]`,
`config_live_effects=["accept-connections-from","access-control-file"]`,
the 148-name `config_dispositions` map with `config_disposition_counts`
(most names are `unimplemented`; see the generated table in `docs/cmqttd-cgate.md`),
and the OBGET repair flag. Ground native claims in
[`native_cgate_config.json`](../../../../rust/testdata/fixtures/native_cgate_config.json)
and the original event-listener admission bypass in
[`native_cgate_config_event_listener_admission.json`](../../../../rust/testdata/fixtures/native_cgate_config_event_listener_admission.json)
and the bounded original socket-recovery capture in
[`native_cgate_event_socket_recovery.json`](../../../../rust/testdata/fixtures/native_cgate_event_socket_recovery.json)
and the separate owned restart captures
[`native_cgate_config_command_show_time.json`](../../../../rust/testdata/fixtures/native_cgate_config_command_show_time.json)
[`native_cgate_config_command_show_responses.json`](../../../../rust/testdata/fixtures/native_cgate_config_command_show_responses.json),
[`native_cgate_config_event_millis.json`](../../../../rust/testdata/fixtures/native_cgate_config_event_millis.json),
[`native_cgate_config_heartbeat.json`](../../../../rust/testdata/fixtures/native_cgate_config_heartbeat.json),
and [`native_cgate_config_project_default.json`](../../../../rust/testdata/fixtures/native_cgate_config_project_default.json).
The real-daemon `system_cgate_config.rs` regression checks TCP framing, LOGIN,
scope/snapshot durability across restart, zero CONFIG PCI frames and MQTT
continuity. The fixture's oracle was the pinned C-Gate 3.4.0.2001 jar in a
disposable loopback-only Java container with no C-Bus endpoint.

### ACCESS and LOGIN commands

cmqttd implements all five maintained C-Gate 3.4 ACCESS paths and native
session-level authentication:

```text
LOGIN
LOGIN USERNAME PASSWORD
LOGOUT
ACCESS
ACCESS ADD user USERNAME PASSWORD LEVEL
ACCESS ADD interface ADDRESS LEVEL
ACCESS ADD remote ADDRESS LEVEL
ACCESS LIST
ACCESS DELETE LINE
ACCESS SAVE [SNAPSHOT]
ACCESS LOAD [SNAPSHOT]
```

`LOGIN` reports status 210. A matching user row returns status 211 and the
row's ordered level; credentials and usernames are case-sensitive, duplicate
rows are allowed, and the first matching user wins. `LOGOUT` re-evaluates the
connection's interface/remote rows. The ACCESS family itself requires Clipsal
or Max. LIST emits status-135 rows in insertion order, filters out rows above
the current level, and DELETE uses the resulting 1-based visible line number.

Native C-Gate exposes passwords in LIST and its saved file. cmqttd stores only
a one-way digest and renders `user NAME <redacted> LEVEL`; do not expect to
recover a credential. SAVE/LOAD operate on named snapshots in the atomic
`cmqttd-json` repository. Names with separators, traversal, `~`, or `:` are
rejected, and a missing snapshot returns 408 without replacing the active
list. This differs intentionally from native C-Gate, whose missing LOAD resets
the list and whose LOAD accepts traversal. cmqttd validates hostnames before
insertion, so the native unresolved-address row/connection-poisoning defect is
not reproduced. Fresh and pre-ACCESS repositories admit non-loopback peers at
Clipsal so Docker-published Toolkit connections remain compatible. Adding,
deleting, or loading interface/remote policy makes address admission explicit;
an unmatched non-loopback peer then receives native 421. When the independent
recovery token is configured, that peer instead receives a restricted session:
`LOGIN` can report None and `LOGIN TOKEN` can unlock it, while every command
other than `LOGOUT` returns 420, including connection-local `EVENT`/`EVENTS`
queries and setters. A loopback Clipsal recovery path remains available.
The ACCESS family's Clipsal/Max boundary is enforced, but the exact native
per-handler level table for unrelated commands is not. Check
`access_global_command_level_matrix=false` before relying on role separation
outside ACCESS and the optional mutation gate.

When `--cgate-auth-file` is configured, `LOGIN TOKEN` remains the operator
recovery form and returns 200. ADD, DELETE, LOAD and SAVE require that token or
a Clipsal/Max ACCESS-user login; LIST remains available to a Clipsal/Max
session. In this mode LOGOUT retains
the established 200 response. Never put a site password or recovery token in
logs, documentation, issue text, or test fixtures.

`CMQTT CAPABILITIES` publishes the five `access_commands`,
`access_persistence="cmqttd-json"`, `access_host_filesystem=false`, and flags
for password redaction, connection admission, unresolved-address repair,
loopback recovery, compatibility-bootstrap/explicit admission, token-only
recovery admission, and the global command-level boundary.
Ground native behavior and the deliberate differences in
[`native_cgate_access.json`](../../../../rust/testdata/fixtures/native_cgate_access.json).
The real-daemon `system_cgate_access.rs` regression covers authentication,
role filtering, durable snapshot/restart behavior, redaction, path/missing
errors, a healthy second connection after failed resolution, and zero PCI
traffic.

### FILE commands

cmqttd implements all seven maintained C-Gate 3.4 FILE paths over a durable,
sandboxed virtual root:

```text
FILE
FILE DIR [DIRECTORY]
FILE LS [DIRECTORY]
FILE MKDIR DIRECTORY
FILE DELETE PATH
FILE SHA256 PATH [PATH ...]
FILE DOWNLOAD PATH
FILE UPLOAD PATH << DELIMITER
BASE64 DATA
DELIMITER
```

`FILE` returns the exact nine-line native help. DIR and LS are aliases: a
directory header is status 304 and each child row is status 305. SHA256 accepts
multiple files and emits one status-302 digest row per path. DOWNLOAD uses the
native status-345 start, status-347 base64 rows and status-346 completion
envelope, with 76 base64 characters per data row. UPLOAD consumes a native
here-document and rejects missing or invalid base64 without desynchronizing the
connection. Replacing a file preserves the previous bytes as `PATH.0`, replacing
any older backup. MKDIR creates parent directories; DELETE removes files and
empty directories and rejects non-empty directories.

Ordinary paths are relative and reject leading `/` or `\\`, `~`, `..`, and `:`.
Contents, directories and modification times persist atomically in
`--cgate-state`; they never open an arbitrary host path. `%PROJECT%/...`
accepts its separator after a known project token and addresses a separate
virtual project namespace; it does not denote a Schneider project or archive
file.
With LOGIN armed, UPLOAD, DELETE and MKDIR require authentication; FILE help,
DIR/LS, SHA256 and DOWNLOAD remain open. FILE performs no PCI I/O.

`CMQTT CAPABILITIES` publishes the seven `file_commands`,
`file_storage="cmqttd-json"`,
`file_binary_transfer="base64-here-document-and-345-347-346-envelope"`, and
`file_host_filesystem=false`. Ground native behavior in
[`native_cgate_file.json`](../../../../rust/testdata/fixtures/native_cgate_file.json).
The real-daemon `system_cgate_file.rs` regression covers TCP framing, binary
round-trip, SHA256, listings, replacement backup, path/base64 errors, LOGIN,
restart durability, zero PCI traffic and MQTT continuity. The native oracle
was a disposable loopback-only C-Gate 3.4.0.2001 process with no C-Bus endpoint.

### AIRCON/HVAC commands

cmqttd implements every AIRCON subcommand registered by C-Gate 3.4 for its
configured network or a topology-resolved route through one to six bridges. Inspect native-shaped help with `AIRCON ?`. The
application target must resolve to application 172 (`$AC`), using either
`NETWORK/APPLICATION` or `//PROJECT/NETWORK/APPLICATION` form:

```text
AIRCON REFRESH APP WARD
AIRCON SET_WARD_OFF APP WARD
AIRCON SET_WARD_ON APP WARD
AIRCON SET_ZONE_HVAC_MODE APP WARD ZONES MODE RAW SETBACK GUARD USE_AUX TYPE LEVEL AUX_LEVEL
AIRCON SET_ZONE_HUMIDITY_MODE APP WARD ZONES MODE RAW SETBACK GUARD USE_AUX TYPE LEVEL AUX_LEVEL
AIRCON SET_HVAC_UPPER_GUARD_LIMIT APP WARD ZONES LIMIT MODE RAW
AIRCON SET_HVAC_LOWER_GUARD_LIMIT APP WARD ZONES LIMIT MODE RAW
AIRCON SET_HVAC_SETBACK_LIMIT APP WARD ZONES LIMIT MODE RAW
AIRCON SET_HUMIDITY_UPPER_GUARD_LIMIT APP WARD ZONES LIMIT MODE RAW
AIRCON SET_HUMIDITY_LOWER_GUARD_LIMIT APP WARD ZONES LIMIT MODE RAW
AIRCON SET_HUMIDITY_SETBACK_LIMIT APP WARD ZONES LIMIT MODE RAW
```

Wards are 0–255. `ZONES` is a comma-separated list of indices 0–6; duplicates
collapse and empty comma-delimited tokens are ignored, so a comma-only value
encodes an empty bitmap. HVAC modes are 0–4 and humidity modes 0–3. Boolean
flags are exactly `0` or `1`; levels and limits are 0–65535; auxiliary level is
0–255. C-Gate accepts a nonnegative signed-32-bit plant type and maps values
above 255 to byte `FF`; cmqttd retains that behavior. Every valid command is
sent as one application-`0xAC` broadcast
and waits for its correlated PCI confirmation. A 200 proves confirmed delivery
to the interface only. It does not prove HVAC-controller acceptance, resulting
mode/temperature/humidity, or persistence. Do not infer state from the command
response, and do not claim bridged-network support. When the optional LOGIN
gate is armed, authenticate before the ten state-changing AIRCON subcommands;
`REFRESH` and help stay open.

Incoming HVAC/humidity schedule entries, plant status and level reports, and
zone temperature/humidity reports are decoded as application-172 events and
fanned out to clients with `EVENT ON`. A report received while `REFRESH` is
pending remains an event; only the correlated PCI confirmation completes the
command. cmqttd does not invent an MQTT HVAC entity or state schema for these
reports.

`CMQTT CAPABILITIES` advertises `aircon_control: true`,
`aircon_application: 172`, `aircon_delivery_semantics:
"pci-confirmed-broadcast"`, the exact `aircon_commands` and `aircon_reports`
lists, `aircon_event_fanout: true`, and `aircon_mqtt_state: false`. Ground byte
claims in `rust/testdata/fixtures/native_cgate_aircon.json` and
`rust/testdata/vectors/aircon.jsonl`. The real-daemon fake-PCI test validates
all eleven commands, native parser boundaries, report fanout, NAK recovery,
authentication, pre-I/O rejection, and MQTT continuity. A transport regression
pins that a report does not consume the pending command confirmation. No live
HVAC acceptance has been performed.

### Audio commands

cmqttd implements every maintained C-Gate 3.4 `AUDIO` subcommand for Audio
application 205 (`$CD`) on its configured network or a topology-resolved route through one to six bridges. Start with `AUDIO ?`
to retrieve the native-shaped command list. Use `APP` as either
`NETWORK/205` or `//PROJECT/NETWORK/205`:

```text
AUDIO CURRENT_FEED APP MUX ZONE FEED GAIN
AUDIO DYNAMIC_1 APP MUX ZONE
AUDIO DYNAMIC_2 APP MUX ZONE
AUDIO HIGH_PRIORITY APP MUX LEVEL FEED
AUDIO MUTE APP MUX ZONE MODE
AUDIO NEXT_FEED APP MUX ZONE
AUDIO NEXT_LANGUAGE APP MUX ZONE
AUDIO OFF APP MUX ZONE FUNCTION
AUDIO ON APP MUX ZONE FUNCTION
AUDIO OUTPUT_COMMON_CONTROL APP [CONTROL]
AUDIO OUTPUT_DEVICE_STATUS_REQUEST APP [PARAMETER]
AUDIO OUTPUT_ERROR_CODE APP MUX ZONE ERROR
AUDIO PREVIOUS_FEED APP MUX ZONE
AUDIO RAMP APP MUX ZONE FUNCTION LEVEL RATE
AUDIO REQUEST_CURRENT_FEED APP MUX ZONE
AUDIO SET_FEED APP MUX ZONE FEED OPTION
AUDIO TERMINATERAMP APP MUX ZONE FUNCTION
AUDIO ZONE_DESCRIPTOR_REQUEST APP MUX ZONE
AUDIO ZONE_FEED_LABEL_REQUEST APP MUX ZONE
```

Except for `HIGH_PRIORITY`, `OUTPUT_COMMON_CONTROL`,
`OUTPUT_DEVICE_STATUS_REQUEST`, and `OUTPUT_ERROR_CODE`, replace the address
columns with `Z FUNCTION` to use native Z addressing. `MUX` is 0–2, `ZONE`
and feed/function/error values are 0–7, gain is 0–4, level is 0–255, ramp rate
is 0–15 and set-feed option is 0–1. All numeric fields accept decimal or
`$`-prefixed hexadecimal. The encoder preserves native low-bit masking for
dynamic/feed/language, mute and request operations. Z ramp values at or above
192 can collide with other native Audio opcodes on decode; command acceptance
does not imply round-trip identity.

Native 3.4 accepts mute modes 0–7 and 255. Modes 8–254 are also transmitted
but produce the native mixed 400 continuation followed by final 200; `-1` and
256 fail before I/O. An omitted or `-1` output-common-control or
output-device-status parameter encodes `FF`; only explicit zero is otherwise
accepted. Output error codes span 0–7 despite the older manual's narrower
description. Preserve these cases when generating commands or interpreting
responses.

All valid commands wait for the correlated PCI confirmation on the active
connection generation. A 200 proves interface delivery only, not
audio-controller acceptance or resulting state. A topology-resolved one-to-six-bridge target uses exact-once PPM delivery and has no application-level readback. When LOGIN is armed, authenticate for the thirteen state-changing
forms; current-feed, output status/error, request-current-feed and the two zone
metadata requests remain open.

Incoming Audio command SAL is decoded and fanned out to `EVENT ON` clients.
cmqttd also decodes evidenced A0 label/load-icon fields as an explicit repair:
the maintained native C-Gate advertises these events but suppresses every valid
frame because of an impossible byte-length versus hex-character-length check.
Do not describe that repair as native event parity. There is no Audio MQTT
state contract. `CMQTT CAPABILITIES` exposes `audio_commands`, `audio_events`,
confirmed-broadcast delivery, event fanout and `audio_mqtt_state: false`.
Ground wire behavior in `rust/testdata/fixtures/native_cgate_audio.json` and
`rust/testdata/vectors/audio.jsonl`; the real-daemon
`system_cgate_audio.rs` test covers all commands, grammar, authentication,
confirmation recovery, event fanout and MQTT continuity with fake PCI. A
service regression also replaces the PCI while an Audio confirmation is
pending and rejects the retired generation's eventual success.

### Security commands

cmqttd implements the complete maintained C-Gate 3.4 SECURITY family for
application 208 (`$D0`) on its configured network or a topology-resolved route through one to six bridges. Inspect native help
with `SECURITY ?`:

```text
SECURITY STATUS_REQUEST APP 1|2
SECURITY ARM APP away|night|day|vacation|highest
SECURITY TAMPER APP raise|drop
SECURITY RAISE_ALARM APP
SECURITY EMULATE_KEYPAD APP KEY
SECURITY DISPLAY_MESSAGE APP [MESSAGE]
SECURITY REQUEST_ZONE_NAME APP ZONE
```

`APP` accepts `NETWORK/APPLICATION` or `//PROJECT/NETWORK/APPLICATION` and
must resolve to 208. `KEY` uses C-Gate's signed-32-bit parser, including `$`
hex; values outside 0–255 encode as `FF`, matching native behavior. The
display command accepts zero or one whitespace token, decodes `\\`, `\xHH`,
`\n`, `\r`, and `\t`, and permits at most 17 encoded bytes. Encode spaces as
`\x20`. `ZONE` is 1–127. Native 3.4 crashes internally for some out-of-range
zone indices; cmqttd rejects them before I/O.

Every admitted command is one application-`0xD0` broadcast and completes only
after a positive correlated confirmation from the active shared PCI
generation. A 200 is interface-delivery evidence, not alarm-panel acceptance,
state change or persistence. With LOGIN armed, `STATUS_REQUEST` and
`REQUEST_ZONE_NAME` remain open; the five control forms require authentication.
Incoming commands and native events `0x80`–`0x98`, including fixed zone names
and the 32-/48-zone packed reports, fan out to `EVENT ON` clients. cmqttd has
no MQTT Security entity/state schema. Bridged Security routing remains
unsupported.

Ground exact behavior in `rust/testdata/fixtures/native_cgate_security.json`,
`rust/testdata/vectors/security.jsonl`, and
`rust/cmqttd/tests/system_cgate_security.rs`. A `cbus-transport` regression
also pins that an incoming Security event cannot satisfy a pending request
confirmation.

### Measurement data

cmqttd implements the complete maintained C-Gate 3.4 Measurement family on
the configured network or a topology-resolved route through one to six bridges:

```text
MEASUREMENT DATA NETWORK/228/DEVICE/CHANNEL VALUE MULTIPLIER UNITS
```

`VALUE` is signed 16-bit, `MULTIPLIER` is signed 8-bit, and units, device and
channel are bytes. Scalar integers accept C-Gate `$` hexadecimal notation.
The exact SAL order is `0E device channel units multiplier value-msb
value-lsb`. A 200 proves only correlated PCI confirmation. With the optional
LOGIN gate armed, authenticate before DATA. Routed writes are exact-once through one to six bridges and have no application-level readback. Do not claim physical sensor acceptance.

Incoming application-228 samples appear at event level 8 (for example
`EVENT e9s9c0`) as the native row
`702 //PROJECT/NETWORK/228/DEVICE/CHANNEL - [measurement] data VALUE MULTIPLIER UNITS sourceUnit=SOURCE`
plus a `#s# measurement data ...` status row.
They lazily create native-shaped dynamic objects. Query application
`State`/`Devices`, device `State`/`Channels`, and channel `State`/`Data` with
`GET`; Data is `value,multiplier,units,age-ms`. An existing channel without a
sample returns `0,0,0,-1`. cmqttd defines no MQTT Measurement state. Ground
behavior in `native_cgate_measurement.json`, `measurement.jsonl`, and
`system_cgate_measurement.rs`.

### Media Transport commands

cmqttd implements the complete maintained C-Gate 3.4 `MEDIATRANSPORT` family
for application 192 (`$C0`) on its configured network or a topology-resolved route through one to six bridges. Use
`MEDIATRANSPORT ?` for the captured native help. The grammar is:

```text
MEDIATRANSPORT STOP|PLAY|STATUS_REQUEST APP GROUP
MEDIATRANSPORT PAUSE|SHUFFLE|REPEAT|NEXT_CATEGORY|NEXT_SELECTION|NEXT_TRACK APP GROUP OPERATION
MEDIATRANSPORT FORWARD|REWIND|SOURCE_POWER APP GROUP OPERATION
MEDIATRANSPORT SET_CATEGORY APP GROUP CATEGORY
MEDIATRANSPORT SET_SELECTION APP GROUP SELECTION
MEDIATRANSPORT SET_TRACK|TOTAL_TRACKS APP GROUP VALUE
MEDIATRANSPORT ENUMERATE APP GROUP TYPE START
MEDIATRANSPORT ENUMERATION_SIZE APP GROUP TYPE START SIZE
MEDIATRANSPORT TRACK_NAME|SELECTION_NAME|CATEGORY_NAME APP GROUP WNI TOTAL INDEX [TEXT]
```

`GROUP`, byte operations and `START` are 0–255. Pause and shuffle operations
are 0 or 255; forward/rewind rates are 0, 2, 4, 6, 8, 10 or 12. Category is
0–127, selection is 0–32767, and track/count values are 0–2147483647.
Enumeration type is 0–2 and size is 0–15. WNI accepts 0, 1, 2, 5, 6 or 7;
`TOTAL` and `INDEX` are 0–3; name text is optional and at most 11 UTF-8 bytes.
Decimal, case-insensitive `0b` binary, case-insensitive `0x` hexadecimal, and
`$` hexadecimal integers use the native signed-32-bit parser. A name beginning
with a quote uses native dequoting: the last quote is removed and escaped
spaces, quotes, and backslashes are unescaped before the byte-length check.
Native C-Gate corrupts every non-ASCII UTF-8 byte in an outbound name to
`FF`; the command boundary preserves that captured quirk, while inbound SAL
and typed JSON retain the raw bytes losslessly. Inbound decoding also preserves
WNI 3 and 4 because native C-Gate accepts every packed three-bit WNI on the bus
even though its outbound command parser reserves those two values.

`STATUS_REQUEST` and `ENUMERATE` remain open when the optional LOGIN gate is
armed. Controls and bus-report injection require LOGIN. Every admitted command is sent exactly once and
waits for a positive correlated confirmation from the active shared PCI
generation. A 200 proves interface delivery only, not media-device acceptance
or resulting state. Incoming commands/reports fan out as native level-8
`702 ... - [mediatransport] NAME group=G ...` events and `#s# mediatransport` rows. cmqttd exposes no MQTT Media Transport entity or state. Topology-resolved routes through one to six bridges use exact-once PPM delivery with no media-device readback. Ground exact behavior in
`rust/testdata/fixtures/native_cgate_mediatransport.json`,
`rust/testdata/vectors/mediatransport.jsonl`, and
`rust/cmqttd/tests/system_cgate_mediatransport.rs`. `CMQTT CAPABILITIES` advertises application 192, `pci-confirmed-broadcast`, `exactly-once-no-replay`, all 21 message names, event fanout, and `mediatransport_mqtt_state: false`.

### Identify, Short Message, and Error Reporting commands

cmqttd implements the maintained physical child paths for Identify application
251 (`$FB`), Short Message application 173 (`$AD`), and Error Reporting
application 206 (`$CE`) on its configured network or a topology-resolved route through one to six bridges:

```text
IDENTIFY OFF|ON|TERMINATERAMP APP/GROUP [FORCE]
IDENTIFY RAMP APP/GROUP LEVEL [DURATION] [FORCE]
SHORTMESSAGE REFRESH APP INFO_TYPE
SHORTMESSAGE SEND APP TOTAL INDEX INFO_TYPE NUMBER|- SYMBOL|- TEXT
EREPORT MESSAGE APP TYPE CATEGORY MOST_RECENT ACKNOWLEDGED MOST_SEVERE SEVERITY UNIT [DATA1] [DATA2]
```

Identify levels are 0–255 or 0%–100%. Duration is nonnegative seconds, may
use an `s` suffix, or may use bounded minutes with `m`; the wire ramp rate is
the standard C-Bus table value. Only application 251 is admitted. Native C-Gate
can falsely return 200 without wire traffic for another dynamically accepted
application, so treat cmqttd's 402 as an intentional fail-closed correction.

Short Message total/index are 0–7, information type is 0–63, optional number
is 0–65535, optional symbol is 0–255, and text is at most 14 UTF-8 bytes.
Native C-Gate 3.4.0.2001's SEND encoder is malformed: it writes text as PCI
ASCII-hex, declares one extra body byte, swaps number/symbol flags, and can
still return 200. cmqttd instead emits the coherent layout accepted by that
build's inbound decoder: real UTF-8 bytes, exact body length, number flag
`0x40`, and symbol flag `0x80`. Do not describe this as byte-for-byte native
SEND compatibility; use `shortmessage_send_compatibility` from
`CMQTT CAPABILITIES` to report the repaired contract.

Error Reporting accepts type aliases `RECENT`, `ERROR_REPORT`/`SEVERE`, `ACK`,
and `CLEAR`, or a byte type; category is 0–1023, each flag is `y`/`n` or
`1`/`0`, severity is 0–7, and unit/data fields are bytes. Omitted data bytes
are `255`.

The seven child paths above have physical handlers. Bare `IDENTIFY`,
`SHORTMESSAGE`, and `EREPORT` are local parent-help endpoints with the exact
retained native envelopes and no PCI I/O.

All three families send once through the correlated PCI confirmation lane and
are never replayed after an uncertain outcome. Identify, SHORTMESSAGE SEND,
and EREPORT MESSAGE require LOGIN when the optional gate is armed;
SHORTMESSAGE REFRESH stays open. Incoming traffic retains the source unit and
fans out as typed C-Gate events. cmqttd defines no MQTT state for these
applications. Routed selectors and unevidenced transports fail before I/O.
Ground behavior in `native_cgate_remaining_applications.json`,
`native_cgate_shortmessage_flags.json`, `identify.jsonl`, `shortmessage.jsonl`,
`ereport.jsonl`, and `system_cgate_remaining_applications.rs`.
`CMQTT CAPABILITIES` exposes each application number, command list,
`pci-confirmed-exactly-once-no-replay` delivery semantics, event fanout, and
false MQTT-state flags. It also exposes
`shortmessage_send_compatibility: repaired-coherent-utf8-native-decoder-layout`
and `shortmessage_native_3_4_malformed_send_reproduced: false`.

### Access Control commands

`ACCESS_CONTROL CLOSE APP ZONE POINT` and `ACCESS_CONTROL LOCK APP ZONE POINT`
are physical for application 213 on the configured network or a topology-resolved route through one to six bridges. cmqttd validates byte-sized zone and
point values before I/O, encodes the retained `0x02` CLOSE or `0x0A` LOCK SAL,
sends it exactly once, and requires the correlated confirmation on the current
PCI generation. A 200 proves interface delivery only; it does not prove a door
or controller changed state or persisted it. Routed Access Control delivery is exact-once and has no controller readback. TLS-client-certificate identity mapping remains outside the evidenced scope. Inbound Access Control traffic fans out to EVENT clients as
native level-8 `702 //PROJECT/NETWORK/213 - [accesscontrol] NAME zone=Z point=P[ direction=D requester=HEX] sourceUnit=N`
rows and `#s# [# ]accesscontrol` status rows for the eight native message names; malformed or native-out-of-range SAL emits nothing and no MQTT state is published.

### Telephony commands

cmqttd implements the complete maintained C-Gate 3.4 `TELEPHONY` family for
application 224 (`$E0`) on its configured network or a topology-resolved route through one to six bridges. Inspect the exact
native help with `TELEPHONY ?`:

```text
TELEPHONY CLEAR_DIVERSION APP
TELEPHONY DIVERT APP NUMBER
TELEPHONY ISOLATE_SECONDARY_OUTLET APP normal|isolate
TELEPHONY RECALL_LAST_NUMBER_REQUEST APP in|out
TELEPHONY REJECT_INCOMING_CALL APP
```

`APP` accepts `NETWORK/224` or `//PROJECT/NETWORK/224`. The configured network and topology-resolved routes through one to six bridges are admitted; foreign, absent and unroutable paths fail before I/O.
Modes and directions are case-insensitive. `NUMBER` is exactly one literal
whitespace-delimited token with Java UTF-16 length 1–16. Do not shell-decode
quotes or backslashes: `\q` sends the two bytes `5C 71`, and `""` sends two
quote bytes. Native 3.4 has an evidenced non-ASCII defect: it counts Java
characters for the SAL prefix, converts each signed UTF-8 byte to `FF`, and
can therefore emit an undeclared trailing byte. cmqttd intentionally retains
that exact command output; do not normalize it when compatibility is required.

Every admitted command is one application-`0xE0` broadcast and completes only
after a correlated positive confirmation from the active shared PCI
generation. A 200 proves interface delivery, not telephone-unit acceptance,
call state, diversion persistence or readback. With LOGIN armed,
`RECALL_LAST_NUMBER_REQUEST` stays open; clear/divert/isolate/reject require
authentication. Incoming commands and `line_on_hook`, `line_off_hook`,
`dial_out_failure`, `dial_in_failure`, `ringing`, `last_number`, and
`internet_connection_request_made` events fan out to `EVENT ON` clients.
The owned native ACCESS probe returned 401 for missing clear-diversion and
last-number-request targets at Operate and Admin, after 420 at Monitor.
cmqttd reproduces that response order for those two complete forms and keeps
Program authorization before any physical send. The probe does not establish
whether an existing Telephony target can be controlled below Program.
The retained decoder has a formatting quirk for line-off-hook and last-number
events: it inserts a separator before a number only when that number is longer
than one byte, so single-byte values appear as `out data1` or `in1`. Preserve
that spelling when parsing native-compatible event text. These events create
no MQTT entity or state.

Ground behavior in `rust/testdata/fixtures/native_cgate_telephony.json`,
`rust/testdata/vectors/telephony.jsonl`, and
`rust/cmqttd/tests/system_cgate_telephony.rs`. A transport regression proves
that an incoming Telephony event cannot satisfy a pending send confirmation,
and a service regression rejects a confirmation from a retired PCI generation.

### DALI commands

The gateway proxy is `/cdg/extParams/proxy/`. Read
`dali_session_extended_proxy` in `CMQTT CAPABILITIES` for the exact 133 global
leaf paths, bounds and ownership. A typed gateway edit requires a fresh
`EXT_ONLY`/`FULL` baseline and an `EXT_ONLY` or `FULL` deployment. The service
serializes complete recalled families, including unchanged reserved-bit
normalization and native exclusions; its 21 global and 15 line families
have executed original-runtime byte comparisons. Physical CLI admission
currently covers globals. Whole proxy replacement, unknown recalled-family
edits, excluded requested intent and overlapping raw/typed ownership are
refused. Raw-only `EXT_ONLY` retains direct-byte behavior. Catalogue staging
does not itself configure the gateway. Scene activation requires a concrete
0..254 level; create a nullable scene slot as `{"level": N}` alongside its
membership bit. Level 255 is native removal, not activation.

Both typed and extended attempts retain durable server journals. After a
partial proxy write, recovery compares fresh values for the explicit operator
edits; matching them does not prove every implicit normalization completed.
Preserve the original incomplete attempt and never replay it.


Prefer the typed Python `cgate dali extract`, `deploy`, and `recover`
workflows for commissioning. They own a unique session, validate the selected
server capabilities and input edits, and emit `cbus-dali-commissioning-v1`
receipts. Use A/B/BOTH and repeat `--ecg` for selected short addresses.
Conditional extraction requires `--allow-address-assignment` and a new
`--journal`; deployment requires a new journal unless `--dry-run`. Dry runs
still read physical baseline data and stage local edits. The default per-command
DALI wait is 14,400 seconds; an explicit `cgate --timeout` overrides it.
Keep exclusive commissioning ownership: a unique session name does not
prevent another C-Gate client from changing the staged model, and the
review-to-write boundary is not atomic. The CLI rechecks PCI generation
before deployment and conditional address assignment.
After failure, preserve the client attempt and daemon DALI journals and use
`recover --journal PATH` for fresh read-only expected/unchanged/mixed/unreadable
comparison. Recovery never deploys, assigns addresses, resumes, or authorizes
replay. Server confirmation and gateway readback do not prove downstream
ballast state or power-cycle persistence. See
[typed DALI commissioning](../../../../toolkit-cli/docs/dali-commissioning.md).

cmqttd routes all 128 maintained DALI paths: 103 physical leaves and 25
local/help paths. Physical coverage includes all 48 retained core commands, all
14 commands below `DALI EMERGENCY`, and 41 specialized gateway,
error-reporting, measurement, or session leaves. The six group roots and 19
specialized catalogue/session/gateway-view leaves are local. Start with the
native help catalogue and address the gateway unit itself:

```text
DALI ?
DALI KNOWN EXEC //PROJECT/254/p/20 A
DALI KNOWN POLL //PROJECT/254/p/20 A
DALI EMERGENCY STATUS EXEC //PROJECT/254/p/20 A 3
DALI ERROR_REPORTING STORE_OPTION //PROJECT/254/p/20
DALI GATEWAY PAGED_RECALL //PROJECT/254/p/20 521 1
DALI SESSION NEW commissioning
```

Each command accepts an optional mode before the gateway: AUTO is the default;
EXEC/EXECUTE, POLL and CANCEL use retained extended-CAL controls. The line is
`A` or `B`. EXEC payload grammar is command-specific; POLL and CANCEL carry no
payload. Native help also advertises STATUS, but retained C-Gate 3.4 never
supplies its mandatory selector and fails before I/O. Preserve cmqttd's
`400 dali cal status must be set` rather than inventing a selector.

DALI uses priority-zero direct point-to-point CAL and has no PCI confirmation
code. Treat the source-correlated extended reply from the addressed gateway as
the completion boundary. AUTO sends EXECUTE once, waits 1.5 seconds, and polls
at most ten times while status is IN_PROGRESS or FAIL_BUSY. It never repeats
the EXECUTE. A disconnect, lost gateway reply or PCI-generation change makes
the outcome uncertain and the operation is not replayed. Native-shaped replies
include DaliCommand, Line, Payload, SendCommand, Response, ResponseStatus and
ResponsePayload rows; a NAK maps to FAIL_CATASTROPHE with a null payload.

Specialized paged reads and stores use the shared programming lane. Stores are
limited to 12 bytes per page-bounded chunk, require the tagged device reply,
and read the range back before success. `GATEWAY SET_EXTENDED_PARAMETERS` and
`SESSION SET_EXT_PARAMS` stage local bytes; `GATEWAY WRITE_EXTENDED_PARAMETERS`
and `SESSION DEPLOY ... EXT_ONLY` perform the physical write. Catalogue JSON is
loaded from `%PROJECT%/dali_catalogue/devices/*.json` in the virtual FILE
repository. Active sessions are volatile; explicit SAVE/LOAD snapshots are
keyed by gateway OID in the atomic cmqttd JSON database.

When LOGIN is armed, mutation commands in AUTO/EXEC/CANCEL mode, specialized
setters, catalogue reload, gateway mutations, and session mutations require
authentication. Read-only operations stay open. The six group roots CATALOG,
EMERGENCY, ERROR_REPORTING, GATEWAY, MEASUREMENT and SESSION return exact
retained help locally. Inspect the boundary programmatically with
`CMQTT CAPABILITIES`:

```json
{
  "dali_physical_leaf_commands": 103,
  "dali_local_help_roots": 6,
  "dali_specialized_local_leaf_commands": 19,
  "dali_specialized_physical_leaf_commands": 41,
  "dali_specialized_commands_fail_closed": 0,
  "dali_full_compatibility": false,
  "dali_session_ext_only": true,
  "dali_session_typed_device_plans": "complete-extract-and-typed-deploy",
  "dali_session_typed_extract_plans": ["DALI_ONLY", "FULL", "REFRESH_STATUS_INFO", "RETRIEVE_RECONCILE", "COND_QUICK", "COND_EXTENDED", "RESCAN_FAULT"],
  "dali_session_typed_extract_plans_remaining": [],
  "dali_session_conditional_extract_commit": "atomic-before-address-unknown-step-by-step-after",
  "dali_session_address_unknown_budget": {"max_polls": 67, "poll_interval_ms": 3000},
  "dali_session_typed_deploy_plans": ["EXT_ONLY", "DALI_ONLY", "FULL"],
  "dali_session_typed_deploy_plans_remaining": [],
  "dali_session_typed_deploy_model_validation": "complete-plan-before-io",
  "dali_session_typed_deploy_failure": "stop-at-first-fault-no-rollback-no-replay",
  "dali_session_typed_deploy_readback": "none-native",
  "dali_commissioning_journal": "cmqttd-dali-commissioning-journal-v1",
  "dali_delivery_semantics": "source-correlated-exactly-once-no-replay"
}
```

`EXT_ONLY` session extraction and deployment have exact paged-memory physical
plans. Every retained read-only typed extraction selector is implemented:
`DALI_ONLY` runs the exact 15-step line/device plan, `FULL` runs its exact
18-step plan including GTIN/serial and the complete extended map, and
`REFRESH_STATUS_INFO`/`RETRIEVE_RECONCILE` run the retained three-step/six-step
plans over known selected ECGs. The executor stages decoded masks, types,
common parameters, scenes, status, emergency, LED, GTIN, serial, and extended
bytes and commits only after the whole plan completes on the captured PCI
generation. Broken discovery retains the previous broken value and full
discovery applies its mask to both known and full-known. `COND_QUICK`,
`COND_EXTENDED`, and `RESCAN_FAULT` are mutation-bearing: they send operation
2, `ADDRESS_UNKNOWN`, once per selected line (up to 67 polls 3 s apart) after
a durable DALI journal record, merge its mask into `isAddressKnown`, and run
the conditional discovery and partial extended reads. After operation 2 a
later failure commits the model learned so far; an uncertain operation 2 is
never resent. Typed `DALI_ONLY` and `FULL` deployment validate every payload
from one snapshot before I/O, then send operations 32, 34 (all ECGs) then 35,
40 and 38, and for `FULL` the extended writer. They stop at the first fault
without rollback, replay or readback, as native does, and journal every
confirmed write. Owned native transcripts against a scripted gateway pin the
wire order; see `docs/cgate-dali.md`.

There is no MQTT DALI state contract. Ground syntax/help in
`rust/testdata/fixtures/native_cgate_dali_help.json`, specialized class hashes,
layouts, and the stop-before-mutation boundary in
`rust/testdata/fixtures/native_cgate_dali_specialized.json`, exact CAL/page
bytes in `rust/testdata/vectors/dali.jsonl`, and real-daemon fake-PCI/MQTT
behavior in `rust/cmqttd/tests/system_cgate_dali.rs` and
`rust/cmqttd/tests/system_cgate_dali_specialized.rs`. The complete operator
guide is `docs/cgate-dali.md`.

The physical service also implements lighting commands, C-Gate `DO` object
methods for lighting and direct/bridged read-only `SYNC`, Trigger Control,
Enable Control, clock date/time/refresh, Temperature Broadcast, `NET PINGU`, `NET SYNC`,
`NET CHECKUNIT`, physical `NET CLOCKS`, physical `PP LOAD`, and readback-verified physical `PP SAVE` for
`direct`, `edlt`, `paged`, `ncc`, `giu`, `sgiu`, `dali`, `goc`, `gocbyt`, and
`goc2` parameters using decoded unit specifications on the configured network.
Across a resolved route through one to six bridges, PP LOAD and
PP SAVE/SAVE_TO_SOURCE support `direct`, `paged`, `ncc`, `edlt`, `giu`, `sgiu`,
`dali`, `goc`, `gocbyt`, and `goc2` schema methods. Routed identity, page or
memory selectors, pre-read, tagged STORE acknowledgement and readback require
the exact Reply Network, remote unit, parameter, tag and count; a `goc2`
selector or STORE acknowledgement names the low address byte instead of
`0xFF`, as owned native C-Gate requires. A
lock-protected `direct`, `paged`, or `ncc` range first requires the exact
one-byte routed Unlock challenge and its allocated PCI confirmation. The
unlock and each STORE are sent once, the owned session commits only on the
captured shared PCI generation, and neither network physical cache is changed.
When a decoded C-Bus 3 specification has at least one confirmed change, SAVE
then sends the native group-0 operation-4 EXECUTE/POLL sequence through the
same route. Direct, neighbouring-route, wrong-unit, wrong-group and
wrong-operation responses cannot complete it; an incomplete result faults the
programming lane without replay. Ground the composed contracts and physical
boundary in
`rust/testdata/fixtures/native_cgate_routed_pp_protection.json`,
`rust/testdata/fixtures/native_cgate_routed_pp_methods.json`, and
`rust/testdata/fixtures/native_cgate_routed_nvm_commit.json`.


The Python client exposes this service boundary as `cgate physical-pp inspect`
and `cgate physical-pp apply`. It queries `CMQTT CAPABILITIES` before PP LOCK,
checks the selected `ProgramMethod` from `PP INFO *`, stages and reads back all
edits, sends one SAVE/SAVE_TO_SOURCE, then opens a distinct PP session and LOADs
the physical destination again. Schema-aware comparison accepts numeric
presentation changes such as `0x00` to `0x0`; a schema or value difference is a
failed verification. No state-changing command is replayed. Apply to any unit
specification containing an NCC parameter requires
`physical_pp_routed_nvm_commit=true`, including another method selected by tags;
the client learns that unit-wide requirement through physical LOAD/INFO and
refuses before PP SET. Inspect and dry-run do not require it. See
`toolkit-cli/docs/physical-programming.md` and keep its live-bridge,
device-matrix, Toolkit-workflow, and power-cycle exclusions in every report.

For one saved classic DLT Indicators plan use
`cgate physical-pp dlt-indicators TARGET --plan FILE --journal FILE`.
The admitted profile is exactly KEYML5 `2.1.00` / `5055DL`. First apply the
reviewed Indicators plan to `/db//...`, save and reopen the project, and verify
its edited result. The physical unit must still match the plan's original
baseline across all ten fields and both bytes at `0x33`/`0x34`.
The command requires exactly `UnitType`, `FirmwareVersion` and canonical
`Source` attributes on physical PP INFO; it never fills missing identity from
the database or inventory. It rechecks identity and connected generation after
staging and on a distinct fresh physical LOAD, sends one SAVE_TO_SOURCE, and
retains a durable attempt journal. An uncertain attempt must be inspected with
the existing read-only `physical-pp recover`, never replayed automatically.
The client leaves `loaded_pci_generation_binding_verified=false` because the
wire document does not expose the captured generation; internal Rust guard
tests are separate evidence. See
`toolkit-cli/docs/classic-dlt-physical-workflow.md` for the exact synthetic
WFDLT/unit-4 journey, preservation checks and remaining GUI/hardware gates.

Standard application control also uses a database-resolved route through one
to six bridges for Lighting applications 48–95 (bare, `LIGHTING`, and `DO`
ON/OFF/RAMP/STOP forms), Trigger application 202 EVENT/INDICATORKILL, and
Enable application 203 SET. The same route contract covers Lighting/Trigger/
Enable dynamic-label frames, Clock DATE/TIME/REQUEST_REFRESH, Temperature
Broadcast, and each action in a persisted cross-network named scene. It
composes the retained direct SAL with the
evidenced point-to-point-to-multipoint route envelope and sends one frame. The
only completion receipt is the exact PCI confirmation allocated to that frame;
neighbouring Reply Network traffic and direct observations remain shared-reader
fanout and cannot complete it. A positive confirmation proves only interface
acceptance. No routed application reply, Lighting status request, device state,
or persistence is inferred. State invalidation, values, and events apply only
to the addressed network on the captured PCI generation. Unsupported
applications and unresolved routes fail before I/O; Enable REMOVE remains a
local saved-value operation. A named scene resolves every target before its
first write and requests status only for direct-network actions. Routed label,
clock, and temperature sends never populate the configured-network observation
or application-state cache. Ground this scope in
`rust/testdata/fixtures/native_cgate_routed_application_control.json` and the
`en-cmqttd-routed-application-*` vectors.

Direct and page-aware
`lock` parameters use the captured unlock phase. A specification containing
`ProgramMethod=ncc` identifies the vendor C-Bus 3 families; after at least one
changed store, SAVE performs native group-0 operation-4 EXECUTE followed by
500 ms POLLs for up to 15 seconds and succeeds only on status zero. An unchanged
or tag-filtered save does not issue the NVM command.

### NET lifecycle and Network Management

Use the retained help through `NET`, `NETWORK`, `TOPOLOGY`, or `HELP NET
CREATE` style commands. cmqttd keeps a runtime definition catalogue separate
from the imported tag database, as native C-Gate does:

```text
NET CREATE LAB cni 127.0.0.1:10001 option=value
NET LIST
NET SAVE FILE
NET RENAME LAB TEST
NET DELETE TEST
NET LOAD FILE
NET FLUSH //PROJECT/254
```

Active definitions and repository state are durable atomic `cmqttd-json`
values. DB LOAD derives definitions from current numeric and exact string-addressed
tag Network rows, adds missing names and refreshes interface metadata while
retaining immutable existing shared-PCI bindings and unrelated active names.
An empty DB succeeds; removing a tag row does not delete its active definition.
Legacy snapshots cannot resurrect deleted numeric rows.
NET SAVE DB materializes active definitions into complete Network/Interface/
Property trees. Missing rows retain the exact runtime Address and get TagName
`nNAME`, NetworkNumber `0xff` and fresh OIDs. Existing Network/Interface OIDs,
TagName and NetworkNumber are preserved; each repeated SAVE regenerates Property
OIDs. Options split on whitespace and `=` into ordered sequential pairs;
duplicates stay distinct and a lone flag creates no Property. Exact `0254`,
`254`, `255`, `0xff`, `CustomA` and `Customa` addresses are independent identities,
not physical binding requests. DBGETXML/DBSETXML, DBGET/DBSET and OID mutations,
project copy/archive and restart retain the authoritative local tree. NET SAVE
DB edits the loaded database; explicit PROJECT SAVE commits its baseline.
CLOSE/LOAD discards unsaved materialization. Independent exact tag rows are
rejected before DALI gateway resolution and PP patch manifest selection can
alias the configured PCI. Modeled descendant OIDs keep their existing duplicate
selection and deletion-invalidation rules. Unrelated typed Application/Group
TagName edits preserve already admitted legacy Unit PP decorations. See the
integration corrections, materialization batch and
operator guide for captured profiles, current source/wheel evidence and remaining
native/physical acceptance. Whole-project export keeps Network creation order;
the separate cgate_project_export_order.json vector pins numeric 254 created
before 1 across original DB save and durable reload. Retain the modeled
export's selection and mutation checks; this projection is not exact whole
Installation XML parity. FILE is an internal snapshot selector and never a host path. A missing
FILE snapshot succeeds as an empty load; an existing snapshot merges and fails
with 408 before mutation if a saved name already exists. Original FILE loads can
partially add earlier entries before 408; cmqttd's atomic refusal is a documented
deviation. Original two-option FILE restoration returns 408; clean restored
Options is literal null. Native option-format parity remains unaccepted.
RENAME changes the runtime name only; do not infer that it renamed a
tag-database network or rewrote bridge references. DELETE of an operating bound
definition returns 468. CREATE records a definition but does not open another
interface. The optional fourth SAVE/LOAD project token resolves that named
project, including a project other than the connection's current selection.
A missing explicit project returns native 401. With `--cgate-auth-file`, CREATE,
DELETE, FLUSH, LOAD, RENAME, and SAVE require LOGIN; LIST and help remain open.
The typed CLI exposes these catalogue commands under `cgate network definition`
with required `--project`; see [closed setup and exact response rules](../../../../toolkit-cli/docs/network-definitions.md).
Runtime definition GET Name/Type/InterfaceAddress/Interface/Options requires an
exact `//PROJECT/NAME` path in cmqttd. Bare reserved selectors, issued `!OID`
references and other paths keep their existing generic GET dispatch; legal
colliding definition names remain allowed.

For independent named tag Networks, typed `cgate database get`, `set`, `add`,
`copy`, `delete` and `validate` accept `--project NAME`, as do the XML commands.
They validate before connection and require exact `200 PROJECT USE` on the
same client before all dependent commands. No load, save or open is implicit;
uncertain mutations are never replayed. SAFE Application/Group/NetVar/Level
construction and copy return `301 OID`; typed Level creation/copy initializes
Value to the requested byte, while raw SAFE copy retains source Value.

Unsafe independent child creation/copy uses one ordered incomplete tag graph.
Missing TagName causes XML `444` and project-save `408`; named objects without
Address can save, but a Level also requires Value. Unsafe Network copy targets
`Installation/Project`, its qualified form or the selected Project OID; a bare
project name returns `401`. It clears tagged Address/TagName, preserves
NetworkNumber, Interface/Property metadata and Values, and refreshes modeled
descendant OIDs. Copies containing Unit or OID-bearing retained XML refuse
before mutation in the new unsafe/deep-child forms. Complete external XML
admission stays strict. Project OID hierarchy/scalar operations beyond identity
and the Network-copy destination remain unsupported. Internal restart evidence
does not establish incomplete vendor archive admission. See the
[named workflow scope](../../../../toolkit-cli/docs/feature-batch-2026-10-01-named-database-workflows.md).

For an owned mock's complete named XML fixture, use
`cgate-mock --native-project-archives --bind 127.0.0.1:0` and the public FILE
upload/PROJECT RESTORE workflow. This opts into the existing supported archive
parser in process-local FILE storage; the default mock retains internal
snapshot archives. Neither mode accesses host paths or provides durable storage.
The mock's `NET SAVE DB` does not materialize runtime definitions like cmqttd.

For an existing numeric-associated tag Network renamed in a secondary project,
admitted Level ADD and Level-source COPY resolve qualified/bare paths and bare
Group/NetVar/Level OIDs through the same stable numeric database owner. Scalar or
descendant OID suffixes, Unit/retired identities, foreign associated selection,
stale Value mirrors and unsupported retained payload refuse before mutation.
Typed CLI add/copy still initializes Value to the caller's requested byte;
direct DBCOPYSAFE preserves an admitted byte source Value. Unsafe child-first ADD can complete under an
incomplete Group OID, but incomplete copy destinations remain unsupported.
Associated typed NULL getter/save remains local `342 ...=null`/`200`. Existing
associated Levels under a Group or NetVar now retain nonempty raw Value strings
through DBSET/DBSETSAFE, scalar/XML reads, explicit project SAVE/CLOSE/LOAD and
internal JSON restart. Scalar Value reads/writes through qualified/bare exact
canonical numeric paths, renamed lexical paths and the Level OID resolve one
owner; exact completed mirrors are updated together. An existing independent
numeric-looking Network keeps lexical precedence for successfully resolved objects. Bare numeric object DBGETXML
remains unsupported with local `404`; its contract stays blocked on #72.
Qualified canonical numeric object DBGETXML (`//PROJECT/NET/APP/GROUP/LEVEL`)
resolves through the exact selected associated owner: plain and completed
Group children return the issued Level OID `<Level>` snippet (`344`), and
NetVar children return `500 Internal error.`, matching the retained imported
originals. This is an owned-model inference for associated renamed owners,
not native acceptance; padded/signed lexemes keep legacy handling. See
[issue #73](https://github.com/mitchell-johnson/cbus/issues/73) and
`rust/testdata/vectors/cgate_associated_numeric_level_object_matrix.jsonl`. Byte
values keep decimal canonicalization, including `077`/`+77` becoming `77`. SAFE
recognizes an i64 in byte range and unsafe recognizes a u8; SAFE `-0` becomes `0`
while unsafe `-0` remains text. Existing tail tokenization folds whitespace to
single spaces. Literal `null` remains XML text rather than absence. Empty SAFE values and `#`
retain their validation, and XML-unrepresentable characters refuse atomically.
Raw-Level/ancestor COPY and tag-tree resynchronization return controlled local
`408` before lossy projection, including numeric aliases, multiple leading
slashes and legacy OID suffixes. Complete external DBSETXML remains strict.
These raw-copy/refusal boundaries, NULL/NetVar-parent semantics and decorated
copy remain open; see the
[raw Value scope](../../../../toolkit-cli/docs/feature-batch-2026-10-02-associated-raw-level-values.md). Associated Level COPY now admits absent or one
strict unnamespaced, attribute-free empty TagsDLT collection and its deferred
LOAD marker. It preserves source bytes, canonicalizes only the destination and
avoids duplicate collections on scoped LOAD. Nonempty labels, arbitrary
decorations and declarations/BOM remain refused. See the
[empty collection scope](../../../../toolkit-cli/docs/feature-batch-2026-10-02-empty-tags-copy.md).
Known canonical numeric COPY destination401 and unsupported retained-XML plain-Level
LOAD mutations are deferred in [issue #74](https://github.com/mitchell-johnson/cbus/issues/74).
Use the admitted renamed lexical parent or Group OID for byte copies. Missing
descendant Value-getter fallback is a source-review hypothesis, unexecuted because
fixture setup failed. Do not credit the private untested corrections or claim
unsupported payload LOAD preservation. The associated qualified numeric
object-XML split applies the retained imported-byte Group344/NetVar500 evidence
in #73 to the owned model; it does not prove the renamed original selector.
Plain legacy NetVars with an acknowledged parent
Value or retained parent/child XML extras cause atomic local `408` on tag-tree
resync instead of silent loss; this does not establish native NetVar semantics.
All configured hardware-project network renames
remain refused while the service runs. See the
[associated Level scope](../../../../toolkit-cli/docs/feature-batch-2026-10-02-associated-levels.md).

The two physical forms use the configured shared PCI, directly or through a
topology-resolved one-to-six-bridge route:

```text
NET LEARN //PROJECT/254 56 1 1
NET LEARN //PROJECT/254 56 $80 1
NETWORK LOCATE //PROJECT/254/208 UNIT 1 ON
NETWORK LOCATE //PROJECT/254/208 APP 56 2
NETWORK LOCATE //PROJECT/254/208 GROUP 56 1 OFF
NETWORK LOCATE //PROJECT/254/208 SERIAL 1 12345.67 255
```

LEARN accepts grades 1, 2, and 128–131. LOCATE requires application 208 and
supports OFF, ON, or a byte mode. Both operations serialize through the shared
command lane, send their exact SAL once, wait for correlated PCI confirmation,
reject a stale PCI generation, and never replay an uncertain write. A 200
proves delivery to the interface, not unit action. Foreign, unbound, or
unroutable definitions fail before I/O. Routed delivery uses one PPM/SAL frame
and does not invent an application reply or remote status readback. Neither family has an MQTT state schema; incoming
frames are C-Gate events and ordinary MQTT lighting remains independent.

The Python CLI exposes only the retained typed forms:

```sh
cbus-toolkit cgate network learn //PROJECT/254 56 init-relay 1
cbus-toolkit cgate network learn //PROJECT/254 56 cancel 1
cbus-toolkit cgate network locate //PROJECT/254/208 unit 1 ON
cbus-toolkit cgate network locate //PROJECT/254/208 app 56 2
cbus-toolkit cgate network locate //PROJECT/254/208 group 56 1 OFF
cbus-toolkit cgate network locate //PROJECT/254/208 serial 1 12345.67 255
```

`NativeNetworks.learn` admits exactly grades 1, 2 and 128–131, with symbolic
names for all six. `locate_unit`, `locate_application`, `locate_group` and
`locate_serial` cover every evidenced selector. Typed paths must be fully
qualified and direct; locate requires application 208, APP/GROUP targets stop
at 254, serials use bounded decimal-dot form, and modes are OFF, ON or a byte.
An exact 200 returns `cbus-cgate-network-management-v1`, with C-Gate and
interface delivery true and device action, physical readback, persistence and
automatic replay false. Rejection or an incomplete reply produces no success
receipt and `CgateClient` never replays the request. See
[the typed CLI boundary](../../../../toolkit-cli/docs/network-learning-locate.md).

`NET STATE_INTERVAL` always returns the retained obsolete 400. `NET OPEN` and
`NET CLOSE` update bound runtime state without releasing cmqttd's shared PCI;
`PROJECT START` and `PROJECT STOP` apply the same lifecycle across that project.
Direct and topology-resolved one-to-six-bridge `NET UNRAVEL`, `NET
UNRAVELUNIT`, and `DO ... UNRAVEL` use a complete route-correlated known-serial
safe planner. Each routed selected-serial write requires the exact Reply
Network, remote destination, and serial receipt, is independently read back,
and is never replayed after uncertainty. Only the target network cache/state
commits after the final inventory and PCI-generation guard. This has scripted
wire/daemon acceptance, not live bridge or power-cycle persistence acceptance.
`TOPOLOGY EXPLORE` reuses the active endpoint or
opens supported additional descriptors only for the duration of the scan.
Ground assertions in
`rust/testdata/fixtures/native_cgate_net_lifecycle.json`, packets in
`rust/testdata/vectors/network_management.jsonl`, and the daemon regression in
`rust/cmqttd/tests/system_cgate_net_lifecycle.rs`. `CMQTT CAPABILITIES` exposes
`net_catalog_commands`, `net_catalog_storage`, `net_catalog_file_storage`,
`net_learn`, `network_locate`, `network_management_routed`,
`network_management_routed_selectors`, `network_management_routed_max_hops`,
`network_management_routed_readback`, `network_management_delivery_semantics`,
`net_open_close_preserves_mqtt`, `project_runtime_start_stop`,
`net_unravel_direct_safe_planner`, `net_unravel_routed_safe_planner`,
`net_unravel_routed_max_hops`, `net_unravel_routed_state_scope`,
`net_unravel_physical_persistence_accepted`, `topology_explore_physical`, and the now-empty
`net_lifecycle_fail_closed` list.
`LIGHTING`, `TRIGGER`, and `ENABLE` label commands also use the physical bus.
They support the Toolkit CLI's raw/text, icon, language, segmented Unicode, and
dynamic bitmap forms. Enable Unicode is a native-invalid form. A 200 response
proves confirmed fragment delivery, not display rendering or persistence.
`SCENE RECORD set name` atomically persists currently observed lighting levels
from the configured network. `SCENE PLAY set name` preflights every direct or
bridged target, sends confirmed zero-time ramps, and requests status readback
only for direct actions; its success does not by itself prove the loads reached
those levels. A routed action is exact-once and is not replayed after
uncertainty. These named server snapshots are separate from
device PP scene tables.
`LABEL CLEAREDLT //PROJECT/NETWORK/p/UNIT` is hardware-backed for KEYGL5. It
sends one native clear control and requires a correlated unit ACK. Report it as
accepted, never as verified erasure or persistence; there is no dynamic-label
cache readback operation. The target may be the configured network or a
topology-resolved route through one to six bridges. A routed target requires
the exact PCI confirmation and Reply Network route/unit/tag ACK; remote success
does not clear the configured-network observation ring.

Standard native cache clear is a separate operation:

```text
LABEL CLEAR //PROJECT/NETWORK/APPLICATION UNIT
LABEL CLEAR //PROJECT/NETWORK/APPLICATION UNIT KEY
```

Use `cbus-toolkit cgate label cache-clear APPLICATION UNIT [--key KEY]` for
the typed form. Applications are 48–95, 202 or 203, units are 0–255 and keys
are 1–8. The all-key form emits `A3 FF 00 27`; the keyed form emits
`A4 FF 00 66 KEY`. cmqttd sends one point-to-point frame with no replay and
waits only for its matching PCI confirmation. Native C-Gate considers both
`.` and `#` confirmation outcomes complete. There is no unit ACK or readback,
and the native handler publishes no label-specific success event. Optional
high-verbosity audit events remain generic command/response logging. Report
`native_accepted` and `pci_confirmation_received`, while keeping delivery
outcome, erasure and persistence unverified. This is also distinct from
`cgate label clear`, which sends an empty group-label SAL.
The standard command also accepts a topology-resolved one-to-six-bridge target;
it retains the same confirmation-only boundary and leaves the local observation
ring intact.

The native KFI commands are hardware-backed on the configured network or a
topology-resolved route through one to six bridges:

```text
LABEL KFIGET //PROJECT/NETWORK/APPLICATION UNIT
LABEL KFISET //PROJECT/NETWORK/APPLICATION UNIT KFI1 KFI2 KFI3 KFI4 KFI5 KFI6 KFI7 KFI8
```

The application must be one of the label-capable native IDs 48–95, 202 or 203;
the unit is 0–255 and KFISET requires exactly eight values from 0 through 15.
The application token is a native `LabelSupportingApplication` scope/class
gate; it is not encoded into KFIGET's fixed selector `0x1c`.
KFIGET returns eight ordered `300` KFI rows from exactly one source-correlated
native reply; zero or multiple replies return 524. KFISET sends four packed
parameter-`0xFF` writes and stops at the first failed confirmation or unit ACK.
Despite the GET name, KFIGET first sends three volatile parameter-`0xFF` selector
writes. It is a programming operation behind the optional LOGIN gate and should
not be run casually on live hardware. It does not read a dynamic-label cache,
does not require a modeled KEYGL5 unit type, and has scripted rather than live
hardware acceptance.

Every KFI parameter-`0xFF` write and the GET IDENTIFY request is a
generation-safe exact-once send and never enters automatic retry. A lost
confirmation faults the programming lane until reconnect, preventing a late
confirmation or identical untagged ACK from advancing a later selector and
preventing GET replay from manufacturing response multiplicity. Routed ACKs
and IDENTIFY replies additionally require the exact Reply Network, remote unit,
parameter and payload; direct and neighbouring-route traffic is ignored.
Review `rust/testdata/fixtures/native_cgate_routed_label_management.json` for
the exact one/six-bridge composition evidence and its native-capture and
physical-acceptance limits.

`DO //PROJECT/NETWORK/p/UNIT FactoryDefault` is also hardware-backed for
KEYGL5. Use `cbus-toolkit cgate edlt-factory-default plan|request` with the
expected native serial. cmqttd sends captured control `A4 FF 43 B2 B2` exactly
once and requires PCI confirmation plus the source-correlated unit ACK. A 202
proves acceptance only; reset values, reboot, retained address, rendering and
persistence require separate verification. When the optional LOGIN gate is
armed, this destructive method requires authentication.
It also implements guarded scalar `SET //PROJECT/NETWORK/p/UNIT Address DEST`
against the configured physical network or a topology-resolved one-to-six-
bridge target. The complete route is required before I/O. Exact direct or Reply
Network IDENTIFY4 collection proves one source and an empty destination; the
native parameter-`0x20` challenge must match that route and source. The special
address STORE is sent once without replay and completes only with its allocated
PCI confirmation plus the exact destination-address ACK. The captured PCI
generation gates a target-network-only volatile-cache/event commit, while the
database unit address remains unchanged for the Toolkit workflow to verify.
[`native_cgate_routed_unit_readdress.json`](../../../../rust/testdata/fixtures/native_cgate_routed_unit_readdress.json)
records the direct native bytes, routed envelope composition, exact one/six-hop
vectors and the lack of a native routed capture, live bridge run or physical
persistence proof.
`NET UNRAVEL //PROJECT/NETWORK [MATCHDB]` and `NET UNRAVELUNIT
//PROJECT/NETWORK UNITS [MATCHDB]` use one direct or topology-resolved
one-to-six-bridge planner. It takes a complete route-correlated MMI and
known-serial identity inventory, keeps healthy singletons,
splits every unit at 255, and moves all but one deterministic keeper at other
duplicate addresses. `MATCHDB` prefers unique empty serial-matched database
addresses before the lowest free targets. Local PCI parameter 66 must be `05`.
Every target is independently proved empty on the selected route before the
first mutation; every selected-serial write is sent once, requires an exact
direct receipt or Reply Network route/remote-unit/serial receipt, and is
verified at its destination. A final route-correlated inventory and option
check must equal the exact plan before only the target network cache/state and
events commit under the PCI-generation guard. Unknown or ambiguous routes,
unknown identities, insufficient targets, transport uncertainty, and reconnects
fail safely without write replay or rollback. `DO //PROJECT/NETWORK UNRAVEL`
uses the same backend and returns 202. Query `CMQTT CAPABILITIES`;
`net_unravel_direct_safe_planner: true` and
`net_unravel_routed_safe_planner: true` denote this scripted scope. No live
physical bridge or power-cycle persistence acceptance is claimed. See
`rust/testdata/fixtures/native_cgate_routed_unravel.json`.

`DBNETWORKPATH START END [OID|COMPACT]` resolves the imported Bridge
`InterfaceAddress` graph with the standard far-side address convention. It
requires a database bridge unit for every transition, returns each crossed
network excluding START and including END, and refuses paths longer than six.
OID results are network identities and resolve with `DBGET !oid/OID` in the
selected project, including native-style project copies that share the OID.
The final `/p/<interface-unit>` component may differ from the child network;
native 3.4 accepts that address but still requires and emits the far-side
network address under its standard bridge convention. Native 3.4 continues to
resolve the path after the distinct suffix unit is deleted, so do not require
that unit for `DBNETWORKPATH`. A zero-hop request whose START equals END returns
the exact native 408 no-path response in default, OID and COMPACT forms. Only
the literal optional `COMPACT` token selects compact output; another fourth
token uses the default OID form, and later tokens are ignored like native 3.4.
The retained [native topology acceptance](../../../../toolkit-cli/research/experiments/2026-09-26/cgate-bridged-topology-native-acceptance.json)
contains the disposable C-Gate 3.4 path results and exact missing-unit 408. Its
one-hop outbound PINGU frame is explicitly a separate C-Gate 2.11.11 capture,
consistent with the published serial interface guide; no selected-version or
physical bridge reply acceptance is inferred from it. The companion
[`DBNETWORKPATH` grammar acceptance](../../../../toolkit-cli/research/experiments/2026-09-26/cgate-dbnetworkpath-grammar-native-acceptance.json)
pins the selected-version zero-hop, mode, trailing-token and missing-address
behavior.
PINGU and whole-network checks send either the direct install-MMI request or a
native PPM source route through one to six bridge unit addresses. They buffer
blocks that arrive before confirmation but accept only positively confirmed,
contiguous coverage of addresses 0–255 from the exact Reply Network. SYNC uses
the configured direct interface-unit address as a routing hint, or BASIC
discovery when that hint is unavailable; fresh MMI and route-correlated
IDENTIFY replies physically validate the result. It probes
IDENTIFY1/2 and collects all IDENTIFY4 replies for every present address, then
atomically replaces the live identity cache. Silent legacy/error addresses stay
present with unknown identity fields. Native eDLT metadata requires non-error
present MMI state one or two, exactly one raw IDENTIFY4 reply carrying a known
serial, and both the configured database type and fresh IDENTIFY1 to be KEYGL5.
Repeated identical known replies and mixed known/unknown replies are ineligible,
while the live serial cache retains its distinct-known-serial representation.
Eligible units follow retained CBusEdlt
classfile order:
parameter `0xFB` length 9 becomes the NUL-terminated volatile
`FirmwareVersion`; an address-16 selector plus parameter-1 length-2 recall
becomes decimal `Application` and `Application2`; parameter `0xFA`
length 44 becomes opaque decimal-CSV `WidgetGroups`. `Version` remains the separate
IDENTIFY2 value and the persistent database `FirmwareVersion` is unchanged.
Direct targets use the captured OEM route; topology-resolved targets through
one to six bridges use the same CAL payloads in a point-to-point source route.
Read the properties with `GET //PROJECT/NETWORK/p/UNIT PROPERTY`; these cached
`300` getters issue no bus I/O. Every request is exact-once and responses must
match the direct source or exact Reply Network/remote unit, selector tag or
parameter, and total length. A failed optional
read leaves earlier values from the same sequence fresh, invalidates the failed
and all later unrefreshed values, and does not fail an otherwise valid identity
SYNC. The programming lane remains faulted until reconnect and no request is
replayed. `WidgetGroups` is static mapping, not dynamic-label cache readback.

The [pinned Toolkit 1.18 / C-Gate 3.4 investigation](../../../../toolkit-cli/docs/edlt-dynamic-cache-boundary.md)
records the four native `LABEL` subcommands, bytecode hashes and owned
loopback rejections of candidate cache getters. Its pinned eight-class
eDLT inheritance audit also finds no constructor-registered generic `GET`
property for label/cache contents; the earlier unopened synthetic-unit `GET`
probe did not reach a live property inventory. Keep this conclusion scoped
to those exact releases and registration path; observed SAL remains incomplete
and recipient-unverified.

State three and addresses with zero or multiple raw IDENTIFY4 replies receive no
metadata traffic and expose no stale metadata. Multiple raw
replies include repeated identical known replies and mixed known/unknown
replies. Reconnect or transport loss invalidates an in-flight snapshot before
commit and returns 408 without a sync-ok event. Routed synchronization updates
only the addressed network's volatile cache and emits that network in sync and
duplicate events. Routed metadata is a bounded composition of the retained
direct payload/order and the proven point-to-point Reply Network contract; do
not describe it as a native remote capture or live physical-bridge result.
The exact one/six-bridge requests, scripted correlation and evidence boundary
are recorded in
`rust/testdata/fixtures/native_cgate_routed_edlt_metadata.json`.
CHECKUNIT actively collects direct or route-correlated IDENTIFY4
replies through the native two-second quiet interval; it does not infer duplicate count from the
two-bit MMI state. Use `GET //PROJECT/NETWORK Units` and unit `Type`, `Version`,
`SerialNumber`, `Address`, and `State` getters for the resulting live snapshot.
For Rust commissioning work that must preserve duplicates rather than populate
the service cache, use `cbus_transport::inventory::collect_full_inventory`. It
requires complete contiguous MMI coverage, retains raw IDENTIFY4 replies with
multiplicity, bounds each address and the full collection, and marks silent or
malformed identities partial. Its observations are sequential and are not an
atomic network snapshot.
`NET SYNCNEW //PROJECT/NETWORK [unit]` is hardware-backed for direct networks
and through one to six bridges. It merges five complete MMI passes. Both
optional targeted forms reject an already-modeled address before bus I/O, run
native duplicate challenges `0x80`, `0x81`, and `0x82`, then read
IDENTIFY1/2/4. Routed duplicate and identity replies must match the first
bridge, remaining Reply Network, source unit and parameter. Each challenge is
sent exactly once and succeeds only after a positive confirmation and bounded
quiet window; an incomplete exchange retires the PCI generation without replay
or commit. All forms commit staged cache and event changes only if the shared
PCI generation is still current. Results update only the addressed network's
volatile physical cache and retain native progress/result codes (`120`, `303`,
`408`); they do not create persistent database units. No retained native routed
target completion or live physical-bridge acceptance is claimed. See the
[retained C-Gate 3.4 classfile and routed-wire evidence](../../../../toolkit-cli/research/experiments/2026-09-26/cgate-bridged-syncnew-readonly-evidence.json).
`NET PROJECT_IDENTIFY TYPE@ADDRESS` is hardware-backed for the one interface
already shared with MQTT. It runs one complete MMI, counts every nonzero state,
skips address zero while scanning candidates, and returns the first readable
six-byte parameter-35 identity as native `305 Project=... UnitCount=...`. It
does not update the project cache. A different valid interface returns 502;
cmqttd never opens a second PCI/CNI for this command. See the retained
[C-Gate 3.4 native acceptance](../../../../toolkit-cli/research/experiments/2026-09-26/cgate-project-identify-native-acceptance.json)
for exact grammar, bytecode and scripted wire evidence.
`NET SET_PROJECT_IDENTIFY //PROJECT/NETWORK NAME` is also hardware-backed for
the direct network and resolved paths through one to six bridges. It packs the
uppercased 1–8 character native six-bit identity, selects the first unit in
non-error present MMI state one or two with valid route-correlated IDENTIFY1
data and exactly one valid known IDENTIFY4 serial reply over the complete quiet
window, then sends one parameter-35 STORE with fixed tag `0x46`. The ACK and
verified RECALL readback must match the selected Reply Network, unit, parameter,
and tag; direct and neighbouring-route replies cannot complete a routed
operation. A failed or uncertain write invalidates only that target network's
older cached `ProjectName`. The verified update or same-generation invalidation
commits only while the captured shared PCI generation and pointer remain
current; an incomplete exchange retires that generation without replay. The
typed CLI mK-quotes spaces, quotes and backslashes; the cached `ProjectName` is decoded
from verified bytes so the native `?`/space alias stays canonical. It updates
only the volatile physical snapshot and does not rename or persist a project.
This is distinct from the read-only interface discovery performed by
`NET PROJECT_IDENTIFY`. The selected C-Gate class path, retained original route
matrices, exact one/six-bridge vectors, and hardware boundary are recorded in
[`native_cgate_routed_project_identity.json`](../../../../rust/testdata/fixtures/native_cgate_routed_project_identity.json).
Query `CMQTT CAPABILITIES`; `unit_readdress: true` denotes the direct readdress
path. `unit_readdress_routed: true`, `unit_readdress_routed_max_hops: 6`, and
the delivery/state/persistence fields denote the bounded routed protocol
composition and its volatile acceptance boundary. `physical_pp_save_cbus3_nvm: true` denotes the NVM commit path,
`physical_pp_save_cbus3_nvm: true` denotes the NVM commit path,
`dynamic_labels: true` denotes the label sender,
`dynamic_label_observation: true` denotes the volatile network-wide observed
SAL ring (including unit-shaped compatibility aliases with no verified
recipient), while
`dynamic_label_device_readback: false` preserves the unsupported device-query boundary,
`edlt_label_clear: true` denotes the one-shot KEYGL5 clear control,
`label_clear: true` denotes the standard physical all-key/one-key cache-clear
command above,
`label_kfi: true` denotes the native physical KFIGET/KFISET sequences above,
`label_management_routed: true` and its command/max-hop/delivery fields denote
the routed standard clear, CLEAREDLT, KFIGET, KFISET and FactoryDefault slice,
`edlt_extended_firmware: true` denotes OEM-routed parameter-`0xFB` physical
firmware readback during KEYGL5 NET SYNC,
`edlt_applications: true` denotes the native OEM address-16
Application/Application2 readback,
`edlt_widget_groups: true` denotes the bounded KEYGL5 static mapping populated
by NET SYNC,
`edlt_sync_metadata_routed: true` plus its fields/max-hop/delivery entries
denotes route-correlated firmware, applications and WidgetGroups enrichment,
`cgate_auth: true` denotes the armed opt-in LOGIN gate (`false` dormant
default): with `--cgate-auth-file` configured, each connection needs
`LOGIN <token>` before programming verbs, AIRCON mutations, Security control
forms, Telephony clear/divert/isolate/reject, `MEASUREMENT DATA`, Identify
controls, `SHORTMESSAGE SEND`, and `EREPORT MESSAGE` while reads,
`SHORTMESSAGE REFRESH`, the Telephony last-number request, and
other bus control stay open; failures answer `420 LOGIN required` / `420 LOGIN failed` (malformed
`LOGIN` with no token is 400 and also clears the flag), never `401`.
This is not exact native `access.txt` handler/access-level parity.
`access_native_handler_probe_levels` lists 398 command entry floors captured
against owned C-Gate 3.4 at all nine ACCESS levels. The second capture adds
58 project, database, network, file, repository, session and application
invocations; `TRIGGER EVENT` and `EVENT_CHANNEL LIST` enter at Program, while
`TREE`/`TREEXML` and `GETSTATE` enter at Monitor. These checks run before
mutation or PCI dispatch, including `DBSETXML` documents; `EVENTS` follows the
captured `EVENT` Monitor floor. `ACCESS` retains its Clipsal/Max family check.
All 398 initial, expansion, programming, media/security, administrative, application, DALI, remaining-selector and utility/transform observations appear in the Toolkit
CLI's C-Gate contract inventory as source-bound known facts for exact invocations; their handler-role
subaxes remain unresolved and do not count as functional acceptance.
The DALI capture adds 126 paths and repeats 66 with the native `poll` mode;
all observed forms enter at Program before object lookup. It does not prove
later object-specific permission or a successful DALI device operation.
The remaining-selector capture adds 31 entry paths: four PORT leaves at
Program, three ACCESS leaves at Clipsal, four IDENTIFY leaves at Operate,
legacy database and DBGETJSON selectors, network/utility commands and
`APPLICATIONS GET_CATALOG`. These are exact invocation observations against
an owned loopback child; absent project objects and local-only discovery do
not establish later object permission or physical delivery. See
`rust/testdata/fixtures/native_cgate_remaining_authorization_probe.json`.
The next owned capture adds 22 exact paths: ACCESS ADD and LOG EXTRACT at
Clipsal, CALCULATOR TEST, DBNEW and all five TRANSFORM leaves at Admin, NET
CHECK_UNRAVEL/STATE_INTERVAL and TEST_SPAM LIST/STOP at Program, REPORT at
Monitor, and NEW, ON/OFF/RAMP/TERMINATERAMP, OID, RUN and STOP at Operate.
It pins one useful invocation of each to all nine roles without establishing
later object checks or physical success. See
`rust/testdata/fixtures/native_cgate_unprobed_authorization_probe.json`.
ACCESS LOAD needs a separate per-role child because it can replace the live
credential table. ACCESS_CONTROL and UNIT extensions were rejected by the
original parser before a role gate.
A third owned native capture adds 27 PP leaves at Clipsal and all eight
PROGRAMMER/five DEPLOY_QUEUE leaves at Program. The PP family therefore
requires Clipsal even for its catalogues and session reads. A Program login
can manage a programmer queue but cannot alter or end its previously owned
PP session until the connection regains Clipsal. Denial preserves ownership
and state; another connection cannot adopt a PP session through role alone.
The capture uses absent programming objects with no physical endpoint; it
does not establish successful hardware permission or broader TLS admission.
The fourth owned native capture adds 18 Audio, six Security and 20 Media
Transport leaves. All 44 are denied below Operate and reach a later handler
stage at Operate for an absent project path. This does not establish bus send
success or object-specific authorization.
The sixth owned capture adds 24 application paths: all ten Aircon setters,
Clock DATE/REQUEST_REFRESH, Enable LABEL/REMOVE, Lighting
UNICODELABEL/TERMINATERAMP, Short Message SEND, all five Telephony leaves and
Trigger LABEL/UNICODELABEL. Twenty-two enter at Operate and the two Trigger
label paths at Program. Absent Telephony targets resolve at Operate; existing
targets retain a later cmqttd Program guard until native delivery permission
is independently established.
See `rust/testdata/fixtures/native_cgate_programming_authorization_probe.json`.
The remaining object-specific and command-level rules are unresolved, so
`access_global_command_level_matrix` stays false. The C-Gate listener can
require mutual TLS with `--cgate-tls-client-ca <bundle.pem>` in addition to its
server certificate and key. That rejects an untrusted or certificate-less
peer before the greeting, independently of ACCESS/LOGIN. In one owned native
profile, a trusted certificate subject matching an Admin ACCESS username
still began at the socket's Clipsal interface level; user LOGIN raised it, and
LOGOUT or reconnect restored Clipsal. Other certificate-name rules remain
unproven. See `rust/testdata/fixtures/native_cgate_authorization_probe.json`,
`native_cgate_authorization_expansion_probe.json`, and
`native_cgate_tls_authorization_probe.json`; the role probes establish handler
entry thresholds for their exact invocations, not successful physical sends;
`pci_generation`, `pci_connected`, and `programming_lane_state` expose the
current shared transport generation. `reconnect-required` means an incomplete
source-correlated programming exchange retired that generation; do not retry or
resume the failed request. Wait for a fresh connected generation, then restart
the whole read or explicitly reviewed write workflow;
`named_scenes: true` denotes hardware-backed named-scene playback,
and `do_methods: ["factorydefault", "lighting", "sync", "unravel"]` denotes the physical object-method aliases,
`network_clocks: true` denotes IDENTIFY16 inspection plus schema-backed target
count and gateway recovery,
`network_syncnew: true` denotes the five-pass direct backend and optional target,
`bridged_syncnew_general: true` denotes routed general discovery; routed
optional-target support is listed by the `NET SYNCNEW` capability-matrix row,
`bridged_read_only_discovery: true` denotes `DBNETWORKPATH` plus routed
`NET PINGU`, `NET SYNC`, general and targeted `NET SYNCNEW`, `DO ... SYNC`, and
`NET CHECKUNIT`,
`bridged_network_max_hops: 6` is the proven source-route bound,
`network_set_project_identify: true` denotes the verified direct/routed
parameter-35 write,
`bridged_project_identity_write: true`, `physical_pp_routed_load: true`, and
`physical_pp_routed_save: true`
expose the bounded routed programming slice.
`physical_pp_routed_nvm_commit: true` and its delivery-semantics field denote
the exact Reply Network/unit/group/operation-correlated C-Bus 3 EXECUTE/POLL
commit after one or more verified supported routed changes.
`physical_application_routed_control: true` exposes the
Lighting/Trigger/Enable-SET, dynamic-label, Clock, Temperature,
named-scene-playback, network-management, and specialist application slices; inspect its family,
command, delivery, state-scope, and readback fields before using it.
`bridged_mutation_commands` lists `LIGHTING`, `DO lighting`, `TRIGGER`,
`ENABLE SET`, routed label families, `CLOCK`, `TEMPERATURE BROADCAST`,
`SCENE PLAY`, standard label management, KEYGL5 FactoryDefault, `NET LEARN`,
`NETWORK LOCATE`, the specialist application families, `NET SET_PROJECT_IDENTIFY`, `PP SAVE`, and `PP SAVE_TO_SOURCE`; the PP-specific
method/protection/lock/NVM fields preserve its narrower scope rather than
implying support for other routed writes,
`pp_reset_to_defaults: true` denotes specification-backed staged
`PP RESET_TO_DEFAULTS` behavior,
`document_framing: true` denotes bounded, synchronized here-document transport;
`file_commands`, `file_storage`, `file_binary_transfer`, and
`file_host_filesystem` describe the complete FILE family and its sandboxed
cmqttd repository boundary;
`database_documents: true` and
`database_document_scope: ["scalar-field", "typed-unit", "typed-level",
"typed-netvar", "typed-group", "typed-application", "typed-network",
"typed-network-with-unit"]` records
the bounded DBSETXML surface. Complete forms validate the selected path/OID,
whole submitted tree, Unit scalar/PP ownership and modeled identity/address
conflicts before an atomic durable replacement and `301 OID=...` root receipt.
Owned build-2001 captures establish that an Application and Unit, two Units,
two to four leaf Applications, or two Applications with independent Group or
NetVar children at different addresses may share an OID and
retain separate addressed readback through save/reload. cmqttd keeps
address-keyed Unit metadata and path-distinct pending Application records for
these shapes. The [order/count extension](../../../../toolkit-cli/docs/native-cgate-dbsetxml-application-shapes.md)
pins reversed pairs, triples and quadruples: Network XML preserves submission
order, while OID reads, TagName mutations and OID-targeted XML replacement
select the final submitted Application. Direct-path replacement preserves
its siblings and that selection across repository restart.
The [nested-Application capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-nested-applications.md)
pins independent Group and NetVar children beneath repeated-OID Applications,
their exact XML readback, same-address direct replacement, and save/reload.
The [Level-grandchild capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-nested-levels.md)
adds distinct Levels under those children. A saved tree gains `<TagsDLT/>` on
`PROJECT LOAD`, while immediate post-save XML does not. Direct Group/Level
`DBGETXML` succeeds; direct NetVar/Level returns native 500 even though Level
OID lookup succeeds. A later single-Application capture shows the same
load-time materialization, so Rust covers saved nested Levels in both shapes.
The [post-load roundtrip capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-nested-levels.md#post-load-xml-roundtrip)
pins `301` replacement and exact readback for Network, Group, direct
Group/Level, NetVar, and NetVar/Level-by-OID XML containing generated empty
Level `<TagsDLT/>`. Rust preserves that child across another save/load and JSON
restart. A [nonempty Level capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-nested-levels.md#nonempty-level-labels)
pins a generated TagDLT OID, an explicit-OID text edit, save/load and
whole-Network XML roundtrip. Other label shapes remain unverified.
Descendant OID collisions are not admitted by this evidence. An
[owned 89-request mutation capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-duplicate-oids.md#oid-targeted-mutations-of-two-units),
[229-request three-/four-Unit extension](../../../../toolkit-cli/docs/native-cgate-dbsetxml-duplicate-oids.md#three--and-four-unit-oid-targeted-mutations),
[289-request five-/six-Unit capture](../../../../toolkit-cli/docs/native-cgate-five-plus-unit-oid-mutations.md),
the [1,551-request seven-/eight-Unit and cross-Network capture](../../../../toolkit-cli/docs/native-cgate-large-cross-network-oid.md),
and the [409-request nine-/ten-Unit capture](../../../../toolkit-cli/docs/native-cgate-nine-ten-unit-oid-mutations.md),
establish that `DBSETSAFE`, `DBSET`, `DBSETXML`, `DBCOPYSAFE` and `DBDELETE`
through a shared OID select the final submitted Unit in one Network, even
when that Unit has a lower address than an earlier sibling. The copy receives
a new OID and retains the source `UnitName` and PP `UnitAddress`; OID-targeted
deletion invalidates the shared OID lookup until `PROJECT LOAD`, while the
surviving addressed Units remain readable. Rust admits these two- through
ten-Unit one-Network shapes. The
[184-request cross-kind capture](../../../../toolkit-cli/docs/native-cgate-cross-kind-oid-mutations.md)
also establishes that one Application and one Unit with a shared OID select
the Unit for all five mutations in either submission order; after OID
deletion, reload selects the surviving Application. The later cross-Network
capture admits one shared-OID object in each of Networks 253 and 254: Unit/Unit
with either address order, or a Unit and leaf Application in either Network.
OID reads and all five mutations select Network 253's object, independent of
the two Networks' document insertion order; 253 was created after 254, and the
general rule selects the later-created Network. Delete returns 401 for the OID until load,
when the Network 254 survivor resolves. Rust retains both addressed records and
guards same-address Units across Networks because their metadata keys would
collide. The general native rule (last registered object wins; Applications
and descendants before Units, per Network in creation order) lets any number of
same-Network Units, with at most one leaf Application, share an OID; see
`toolkit-cli/docs/native-cgate-oid-index-rule.md`. Wider cross-Network and
Group/Level descendant collisions, duplicate-Application fields/deletes and
repeated-Application-plus-Unit shapes remain refused until their lossless
representation exists.
`database_document_network_units: true` denotes the composed complete Network
and Unit tree. `database_document_configured_network:
"same-address-same-interface-binding"` means the running Network can receive
that database replacement only while its configured address, interface type
and interface address stay fixed; physical observations and live levels are
preserved and `database_document_physical_io: false` remains authoritative.
The complete Network and Unit contracts are separately retained. One owned
native combined Network/Application/Unit replacement capture pins the `301`
root receipt, plain Unit readback, and a missing-`UnitName` `446` without
mutation (`rust/testdata/fixtures/native_cgate_dbsetxml_combined.json`). The
[later owned original capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-replacement-edges.md)
pins discarded comments, processing instructions, namespaced additions,
omitted optional Unit fields and PP, the loss of an unknown plain Unit child,
save/reload identity, and the duplicate-OID cases. The Unit mapper retains its
supported native scalar fields and arbitrary PP parameters, including reload
defaults DeviceName and GroupNumber; a durable no-PCI regression checks this
unknown-child omission. The [owned duplicate-OID capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-duplicate-oids.md)
pins separate Unit identity, OID lookup precedence and durable direct mutation.
The [leaf Application pair capture](../../../../toolkit-cli/docs/native-cgate-dbsetxml-duplicate-applications.md)
pins both persisted paths, later-Application OID selection and the two captured
TagName mutation forms.
Other combined forms and private vendor XML/repository formats
remain unverified.

`project_archive_restore: "cmqttd-internal"` denotes durable snapshot keys in
the cmqttd JSON repository (never vendor archive files). Internal snapshots
retain modeled typed-object and Unit scalar/PP ownership. Fresh DBSETXML
replacements omit the captured comments, processing instructions and unknown
namespaced additions; older cmqttd snapshots can still contain legacy extras,
`project_rename_secondary: true` denotes rename support except for the running
hardware-bound project,
`project_copy: "cmqttd-internal"` denotes an OID-preserving durable copy inside
the loaded cmqttd JSON model, and
`project_delete_secondary: "cmqttd-internal"` denotes durable deletion of a
secondary project while protecting the configured hardware project,
`repository_list: true` and `repository_type: "cmqttd-json"` denote the one
read-only repository descriptor,
`cgl_import: true`, `cgl_export: true`, and
`cgl_scope: "native-cgl-1.1-label-graph-bridge-unit-routes"` denote the CGL
1.1 label graph over database bridge-Unit routes while
`cgl_controller_side_effects: false` and `cgl_pci_traffic: false` record that
an import neither programs a controller nor sends PCI traffic,
`cgl_application_export_order: "tracked-creation-with-unknown-legacy-prefix"`
and `cgl_group_level_export_order: "address-order-native-order-unverified"`
distinguish recorded Application chronology from the remaining Group/Level
disposition. Legacy snapshots and foreign XML/SQLite archives have unknown
prior chronology; internal cmqttd snapshots retain the durable order field,
`applications_catalog: "configured-unitspec-directory-applications.xml"`
denotes the operator-supplied XML source,
`network_calculator: "configured-cbusunits-database-records"` and
`network_calculator_physical_measurement: false` denote local catalogue
arithmetic; `repository_use: true` and `project_repair: true` denote the bounded
single-repository operations; `portable_repository_transforms` lists all five
implemented leaves over `cmqttd-portable-project-v14`; and
`vendor_repository_transforms: false` preserves the private Schneider-format
boundary. `full_cgate_command_path_coverage: true` accompanies
`cgate_inventory_paths: 434`, `cgate_non_obsolete_paths: 432`,
`cgate_physical_paths: 232`, `cgate_local_session_paths: 200`,
`cgate_fail_closed_paths: 0`, `cgate_obsolete_paths: 2`, and
`cgate_rejected_paths: 0`.
`full_cgate_compatibility` remains false while selector, native-format,
device/topology/timing, security-policy and hardware-acceptance requirements
remain incomplete.

For read-only local inventory, bare `PROJECT` returns the retained command
help and `PROJECT DIRFULL` returns native 123 project/description rows from the
atomic cmqttd repository. `DBGETJSON NAC_OBJECTS_LIST UNIT`,
`NAC_ROUTING_TABLE UNIT`, and `NAC_TAGMAP UNIT` require an existing durable
unit. cmqttd does not retain vendor NACObjectList definitions, so the first two
documents are explicitly empty; TAGMAP contains the modeled local network,
supported applications, groups and levels. Check
`database_json_nac_object_definitions` and `database_json_tagmap_scope` in
`CMQTT CAPABILITIES`; never describe these documents as physical discovery.

`EVENT_CHANNEL LIST` returns the four native deploy-queue channel types.
SUB/UNSUB is per command connection, returns native added/already/removed
status, and needs LOGIN when the optional gate is armed. Implemented local
queue transitions publish `deploy-queue.updated-entries`,
`deploy-queue.started`, and `deploy-queue.ended` only to sessions subscribed to
that exact channel, independently of ordinary EVENT mode. The debug channel is
silent without a deployment worker; do not invent diagnostics.
Advisory `LOCK OBJECT` and `UNLOCK OBJECT` are also connection-owned local
state. They resolve durable objects, conflict across sessions, and are released
on successful credential-changing LOGIN, LOGOUT, disconnect, or owning
UNLOCK. They are distinct from `PP LOCK` and never touch the C-Bus network.
Native evidence is in
`rust/testdata/fixtures/native_cgate_local_admin.json`.

For local project administration, `PROJECT ARCHIVE NAME cmqttd:KEY` stores a
database snapshot under an opaque key inside `--cgate-state`; it does not open
the key as a path. `PROJECT RESTORE NAME cmqttd:KEY` restores the modeled
project/network/unit records and unit fields without physical presence,
observed levels or network runtime state. Opaque auxiliary database maps are
outside this snapshot contract. `PROJECT RENAME OLD NEW`
atomically migrates a secondary project's path-keyed fields and follows that
connection's current selection. Renaming the configured PCI/MQTT project
returns 408 while cmqttd is running. All three use the retained native success
text `200 OK.`, are covered by the optional LOGIN gate, persist atomically and
roll memory back if the state-file commit fails.
Archive tokens outside the explicit `cmqttd:` namespace return 408, preserving
the unsupported Schneider ZIP/GZ/DB file-format boundary.

`PROJECT COPY SOURCE DESTINATION` preserves durable database OIDs, project
records, fields and level definitions, but clears copied physical presence,
observed levels and network runtime state. The source remains selected. The
destination must use the native evidenced maximum of eight ASCII project-name
characters. Copied OIDs resolve and mutate only when their source or destination
is the effective selected project; an unrelated selection returns 401 rather
than falling back to another loaded project. A cmqttd connection with no
explicit selection uses its configured hardware project. The command
`PROJECT DELETE NAME` is limited to secondary projects, removes only that
project's durable records and clears the deleting connection's selection.
Deleting the configured PCI/MQTT project returns 408. Both commands use the
`200 OK.` envelope, optional LOGIN gating, atomic persistence and failed-write
rollback. Native C-Gate keeps repository files separate from already loaded
projects; cmqttd has one loaded atomic model, so a copy is immediately
selectable and a delete is immediate. Do not infer Schneider file-repository
parity from these commands. Retained disposable-native evidence is in
`rust/testdata/fixtures/native_cgate_project_copy_delete.json`.

The legacy database lifecycle is implemented end to end. `DBADD` creates a
durable typed record with a fresh OID before compulsory fields exist; read the
null fields through `DBGET !oid/field`, then populate them with `DBSET`.
`DBCOPY` recursively assigns new OIDs. Within one project it clears Address and
TagName throughout the copied subtree; across projects it preserves those
fields and materializes the copied tree. `DBNEW` leaves a blank selected
Installation/Project and survives restart. These local operations, DBTAGLIST,
unsafe scalar DBSET, complete typed-Unit DBSETXML, and secondary-project
DBRENAMENET variants commit atomically and send no PCI traffic. DBSETXML validates
the selected existing Unit and its required fields before replacement, returns
`301 OID=...`, and retains a normalized scalar/PP projection template. The
captured comments, processing instructions and unknown namespaced additions
are accepted then discarded; nested decoration on known Unit scalar fields
reduces to direct text or an empty scalar. Complete typed replacements for
the bounded Level/NetVar/Group/Application/Network families are implemented
separately; private Schneider XML formats are not imported.

`DBCREATE`, `DBUPDATE` and `DBVERIFY` are physical inventory operations for the
configured project. They run the normal generation-guarded NET SYNC first.
DBCREATE replaces the database from the resulting physical cache with fresh
OIDs and `[default]` names where needed. DBUPDATE accepts a network or unit and
an optional exact `UnitDelete`; it preserves existing database OIDs/names and
only removes absent units when requested. DBVERIFY compares presence and
nonblank type, firmware and serial identity, returning 345 Difference rows and
a counted 408 when unequal. A failed refresh or state-file commit leaves the
durable database unchanged. See
`rust/testdata/fixtures/native_cgate_legacy_database.json`.

`REPOSITORY LIST` returns exactly one native-grammar 123 row for the configured
state file with type `cmqttd-json` and `current=yes`. Treat the type literally:
it is not Schneider SQLite, XML `file`, or `db` storage. `REPOSITORY USE 1` is
an idempotent local selection of that sole repository; another numeric index is
408 and malformed input is 400. `PROJECT REPAIR NAME` serializes, parses and
restores cmqttd's complete atomic JSON repository, preserves runtime physical
caches, commits atomically and rolls back on failure. Neither operation opens a
host path or implies vendor repository-file parity.

`APPLICATIONS GET_CATALOG` reads only a bounded, containment-checked,
XML-validated `applications.xml` from `--cgate-unitspec` and streams the native
343/347/344 envelope. It never bundles or reconstructs the proprietary vendor
catalogue. `CALCULATOR TEST` combines durable database unit records with the
operator-supplied `cbusunits.xml` and returns the retained 134 arithmetic
envelope; it is catalogue arithmetic, not a bus measurement, and sends no PCI
traffic.

`CGL IMPORT` and `CGL EXPORT` implement a bounded CGL 1.1 JSON label graph for
known database routes. Import preserves existing application/group/level
names, creates missing labels in captured input order, persists them in `cmqttd-json`, and
uses the retained incomplete 380 result for skipped networks. Export supports
network/application filters and keeps a selected network shell even when no
application matches. Applications retain tracked creation order, even when
a selected filter is numeric. Successful prefixes before a native-shaped 408
remain applied; callers must not replay an uncertain import. New typed CLI
imports validate the entire document before transmission. Missing legacy order
uses an explicit unknown numeric prefix followed by later recorded creations.
Group/Level chronology remains unverified. See
`toolkit-cli/docs/cgl-application-order.md`. Do not infer automation-controller programming or
round-trip preservation of unknown vendor metadata.

All five `TRANSFORM` leaves are local operations inside the controlled FILE
namespace. `XML_TO_SQL` creates a real versioned
`cmqttd-portable-project-v14` SQLite container after bounded XML validation;
`SQL_TO_XML` and `SQL_TO_XML_CGATE2` integrity-check that exact schema and
recover its byte-preserved XML; `MIGRATE_SQL` upgrades the portable schema with
a `.0` backup; and `PROJECT` maps its default operation to cmqttd-json repair or
runs bounded non-networked XSLT. DTDs, `document()`, include/import and extension
elements are rejected, and `--test` validates without writing. Private
Schneider SQLite/XML schemas and arbitrary host paths remain rejected. The exact
native evidence and portable boundaries are in
`rust/testdata/fixtures/native_cgate_repository_transform.json`.

The service has exact retained parent help for `APPLICATIONS`, `CALCULATOR`,
`CGL`, `CLOCK`, `ENABLE`, `EREPORT`, `IDENTIFY`, `LIGHTING`, `REPOSITORY`,
`SHORTMESSAGE`, `TEMPERATURE`, `TEST_SPAM`, `TRANSFORM`, and `TRIGGER`.
The bare, literal `?`, and `HELP` forms are equivalent and perform no PCI I/O.
Do not infer child support from a help listing: consult `CMQTT CAPABILITIES`
and the executable capability matrix for the individual child path.

cmqttd recognizes `[tag] COMMAND << DELIMITER`, followed by a body and the exact
delimiter on its own line. It limits individual lines to 1 MiB and the document
to 16 MiB, drains an oversized body before returning tagged 400, and closes
after a tagged 400 if EOF arrives before the delimiter. `CGL IMPORT` accepts
only the bounded CGL 1.1 model above. `DBSETXML` accepts scalar-field documents
and complete typed `Unit`, `Level`, `NetVar`, `Group`, `Application` and
`Network`/`Interface` replacements, including a Network with complete Unit and
Application children. It validates the selected-project target, required
fields and sibling identities before one durable database replacement, returns
`301 OID=...` for the submitted root, and performs no physical I/O. The
captured comments, processing instructions and unknown namespaced additions
are accepted then omitted on readback in the tested combined and direct Unit
cases. Nested decoration on Unit `Description` and `CatalogNumber` becomes direct
text or an empty scalar. Application and Group admit one optional text-only
`<Description>` (at most 1,024 characters, no control characters, duplicate
`400`, empty stored as absent); it shares the scalar Description store and is
exported after `Address`. That order is an owned-model choice: native
placement and Application XML acceptance remain open in issue 75. The captured Application/Unit and two-Unit duplicate
OIDs are accepted without sharing Unit scalar/PP metadata; other duplicate
shapes remain a 409 model-safety boundary.
Successful single-row `DBGETXML` replies use the original `343/347/344` TCP envelope, including an LF-only XML declaration row; errors remain ordinary status replies. The [fresh original framing capture](../../../../toolkit-cli/docs/native-cgate-dbgetxml-framing-vm.md) and scoped two-server differential pin address/OID reads and pipelined transport. This does not establish multiline XML payloads, broader XML variants, or private Schneider repository formats.

Command connections also provide native-shaped `SESSION_ID`, `SESSION_ID ALL`
and one-shot `SESSION_ID TAG` state, including live TCP/TLS peer and connection
time fields. `EVENT` and its `EVENTS` alias default to `e0s0c0` on a new cmqttd
connection. `QUIT` and `EXIT` flush `204 Closing connection.` before closing the
stream, even when extra words follow the verb. These operations are volatile
and perform no PCI or persistent database I/O. The global
`heartbeat-time` CONFIG value is sampled at listener startup: a positive
whole-second value up to one day emits native-shaped
`700 cgate - Heartbeat.` events, and zero disables them. SET/GET changes
readback immediately while the running cadence persists until restart; the
owned native capture is `native_cgate_config_heartbeat.json`. Both Rust servers
include a native-shaped internal `cmd1` Console row in `SESSION_ID ALL`; it is a
compatibility row in cmqttd, which has no interactive console.
For the captured loopback `SESSION_ID` profile, use the
[nine-case differential runner](../../../../toolkit-cli/docs/cgate-session-differential.md).
It tests query, ALL, one-shot TAG, errors and ignored ALL trailing words
against the pinned original capture through both a fresh `cgate-mock` process
and a separately provisioned offline `cmqttd --cgate-bind` listener. The
runner normalizes only queried session numbers, validated peer ports and
connection times. It compares the Console row and native CRLF line endings.
Check `result`, `executed`, `failed` and `skipped` in each artifact-specific
receipt before claiming a scoped differential pass. Native tag-prefix lines
were stripped in the retained capture, and this receipt does not establish
physical, TLS, authorization-policy or broader session acceptance.

The native `EVENT`/`EVENTS` setter consumes its first mode token and ignores
later words. `ON`/`OFF` and
the `e`/`s`/`c` markers are case-insensitive; the three levels accept `+` for
events and decimal digits 0–9 for the other positions. A bare query echoes the
normalized mode. The parser applies each component as it reads it: an invalid
later component returns 408 while retaining earlier changes on that connection.
For example, from `e9s1c1`, `EVENT e10s1c1` returns 408 but leaves `e1s1c1`.
The service reproduces this observed session-local behavior; no physical or
persistent state changes. Native loopback fanout confirms that `s1`, `s2` and
`s9` all admit the same status line while `s0` blocks it. Pinned BA/BG bytecode
shows all nonzero config digits use direct sink fanout, though a native
config-change trigger has not yet been captured. Uncaptured malformed strings
remain open. Exact tagged cases, repeat trials,
normalization and pinned original hashes are in
`rust/testdata/fixtures/native_cgate_session_selectors.json`.

`BROADCAST_EVENT event-class [event-text]` is also local command traffic. In
retained help, `SP` denotes the required whitespace before `event-class`; it is
not a separate argument. C-Gate 3.4 build 2001 accepts arbitrary event-class
tokens, including the minimal `BROADCAST_EVENT SP` invocation where `SP` is the
event class and the event text is empty. Quoted event text follows native mK
dequoting for escaped spaces, quotes, and backslashes.
cmqttd returns exact `200 OK.` and fans out both
`#e# YYYYMMDD-HHMMSS.mmm 703 cmdN - broadcast_event ...` and an untimed
`#s# broadcast_event ...` status line; the minimal form has a trailing space.
Code 703 is reporting level 3, so use `EVENT e3s0c0` or a higher event level
for the event. Any nonzero `s` level admits the status line. It sends no PCI
packet, publishes no MQTT state, persists nothing, and requires LOGIN when the
optional command gate is armed. See
`rust/testdata/fixtures/native_cgate_broadcast_event.json` and
`rust/testdata/fixtures/native_cgate_event_fanout.json`.

### Application SAFE copy and identity edits (owned profile)

For an admitted complete numeric or unique-OID Application, typed
`cbus-toolkit cgate database copy SOURCE NETWORK ADDRESS NAME --project PROJECT`
reads source XML and sends one `DBCOPYSAFE`. Copy stages the complete admitted
Group/NetVar/Level subtree, preserves scalar fields and admitted TagsDLT content,
assigns fresh OIDs throughout, and appends once to the destination Network's
recorded order. Both projects must be loaded for a cross-project copy. An
occupied or orphan-bearing destination, ambiguous/incomplete source, associated
raw Level values or unclassified metadata refuses before commit; unsupported
children are never silently dropped. Scalar references outside the subtree
remain literal. This does not establish arbitrary XML or native archive parity.

`database set APPLICATION/Address DECIMAL --project PROJECT` sends one
`DBSETSAFE` and stages an identity-preserving move within that selected project's
Network. It refuses a destination Address already assigned to an incomplete
sibling Application, even before that sibling has a TagName/path. It preserves
descendant OIDs, recorded order, existing opaque/missing Level values, unrelated
Unit PP and physical observations. A retained Address lexeme such as `070` uses
canonical Application path `70` for SAFE Application and Group scalar delegation;
derive actual indexed positions from fresh data. Copied NULL Levels retain their
absent Value and fresh OID, with the matching typed-owner null getter. A deferred
empty TagsDLT child materializes on LOAD after SAVE only for the relevant pending
copy; compare explicit whole-graph phases rather than pruning empty labels. TagName refuses blank
or duplicate sibling names. Existing Unit/shared-OID resolution and raw DBSET
routes remain under their original owners. SAFE names retain existing single-space
word joining. Target 3.4.0.2001 HELP* indices 58/70 document business rules; they
do not prove native Address mutation replies or case/no-op/whitespace behavior.
Neither typed command saves a project or retries uncertain writes. Read back,
then explicitly save the changed project. See
[`application-database-safe.md`](../../../../toolkit-cli/docs/application-database-safe.md)
for selectors, refusal scopes, persistence and the still-open native boundaries.

An incomplete raw Application can reserve a sibling TagName before it has an
Address/path. SAFE Application rename and copy refuse that same-project,
same-Network name before mutation/allocation, including the exact retained
Network-OID parent representation. Unrelated Network/project reservations do
not block the target, and the current target's exact path remains excluded.
Raw constructor and Network-OID retained-state evidence are distinct. Exact
native name/no-op/case/whitespace/error behavior remains unproved.

At the original Application feature checkpoint, the Application scalar owner
did not supply ordinary numeric Level Value support.
[Issue 131](https://github.com/mitchell-johnson/cbus/issues/131) recorded an ordinary
unassociated typed Network where numeric `DBSETSAFE .../Value` acknowledged
`200` without changing authoritative Level XML. The byte-edit workaround at that
checkpoint was a fresh unique issued Level OID, followed by both the `342`
scalar and full XML readback. That OID-only guidance is historical; the
now-adopted numeric byte owner below defines current admission.
The public creation result has `lines`, `final` and `status` with `301 OID=UUID`,
not a top-level `oid` field. Raw Values require the existing admitted associated
owner and matching typed/pending identity; a generic numeric alias or opaque
field row is not that proof. The explicit public Languages association fixture
and its Value-only whole-graph/342 checks must be qualified to actual execution.
That checkpoint's source 59 and separate installed mock 28/daemon 31 selections
passed with no failures or skips; native issues 124/125 stay open. Its configured
full interop roster and then-open ordinary numeric Level Value gap were separate
scopes. Never relabel the issue 131 false-success captures as fixture errors.

The separate full source offline repeat passed with 1,714 provisioning skips.
The pre-matrix full source interop gate passed all 1,050 required IDs (519 mock,
531 daemon) plus seven whole core modules, with exactly two optional UnitSpec
skips. Later matrix/serial/metadata composition requires its separate checks.
These source results do not establish native or hardware acceptance. Issue 131
was unadopted and had no public/installed acceptance at that Application feature
checkpoint; its later consistency proof is separate.

For the now-adopted ordinary numeric byte Value fix, read
`toolkit-cli/docs/ordinary-level-value.md`. Its adopted branch separately passed
exact source 12 and fresh installed mock 6/daemon 6 cases with the current
runner. The separate resilience checkpoint at
`toolkit-cli/docs/acceptance/2026-10-05-ordinary-level-resilience/report.md` passed
source five and fresh installed mock two/daemon three cases for public NetVar
child-Level edits, lost successful Value/save receipts and disk-backed restart.
Issue 131 remains open pending merge/required CI at that checkpoint. Earlier
isolated 13 library/source 12/installed mock 6/daemon 6 and four Rust gates remain
distinct epochs. These focused proofs do not execute the full configured 1,067
explicit identities plus seven whole modules. Canonical numeric DBGET/DBSETSAFE Value validates
one complete selected-project typed owner and coherent parent/pending/mirrors
before staging the existing issued-OID byte initializer. Numeric/OID/whole-XML
readbacks must agree. A conflicting global OID cache is tolerated only if a
present coherent loaded unassociated owner with that OID explains its exact
byte; this is not historical-writer provenance. Stale/competing ownership
refuses without repair. Unsafe DBSET, Unit/shared-OID and associated raw owners
retain their existing dispatch. Owned byte/raw/NULL policy is source-backed;
new native execution is not its closure precondition. Exact native equivalence
remains separate. Never relabel the retained numeric false-success capture as a
fixture error.

### PP administration and PROGRAMMER queues

cmqttd implements the maintained local PP administrative surface against the
configured unit-specification directory and owned in-memory session:

```text
PP CATALOG_INFO
PP GET_UNIT_CATALOG
PP GET_UNIT_SPEC UNITTYPE.xml
PP LIST_CATALOG_NUMBERS UNITTYPE FIRMWARE
PP RELOAD_CATALOG
PP LIST_LOCK
PP UNITS
PP CANCEL_LOCK //PROJECT/NETWORK
PP LOAD_FROM_FILE SESSION UNITTYPE.xml
PP GET_RAW_DATA SESSION DECIMAL_START DECIMAL_COUNT
PP SET_RAW_DATA SESSION DECIMAL_START HEXBYTES
PP DEBUG mem SESSION HEX_START
PP PATCH_VERSION
```

`cbusunits.xml` and every selected `.xml` must be inside `--cgate-unitspec`;
never pass or construct a host path. Catalogue/spec queries use native 133 and
343/347/344 envelopes. `LIST_LOCK` and `UNITS` use 121 rows or an empty 122.
Cancelling by address leaves an existing session visible at `address=null` so
it can be ended cleanly. Raw data is staged session memory: `??` means unread,
NEW and LOAD_FROM_FILE construct a concrete default image, SET_RAW_DATA accepts
one even-length hex token, and DEBUG returns the native nine 199 rows. These
operations do not touch the PCI. A later physical PP SAVE is a separate action.

Without an uploaded manifest, PATCH_VERSION deliberately retains the native
missing-`patchset.zip` 408 and WRITE_PATCH returns 408 before PCI I/O. Upload a
strict `cmqttd.pp-patch/v1` manifest through FILE at
`%PROJECT%/patchsets/cmqttd-patches.json` (or the global fallback) to enable
the portable executor. PATCH_VERSION then returns its version as status 301.
`PP PATCH_VERSION DEBUG` consumes only its first optional token, case
insensitively, and projects each manifest selector as a synthetic
`%PROJECT%/...#N` patch name plus native-shaped type/start/byte rows. cmqttd
keeps manifest order and supplies a deterministic terminal 347 row; native
prints archive filenames, uses unspecified HashMap order, and has an awkward
continuation-only terminal framing quirk.

WRITE_PATCH selects by exact unit type, native case-sensitive lexical inclusive
firmware range, optional catalogue and requested hexadecimal version. cmqttd is
deliberately stricter than native when `catalogNumber` is present: missing saved
catalogue metadata rejects the selector. A normal run requires an admitted
current version. An already-target recovery requires every block to match and
then verifies control parameter `0x70`, repairing enable only when needed. The
physical preflight requires exactly one live type reply and exactly one live
firmware reply. The executor performs the recovered disable/write/full second
verification/version/enable pipeline under one programming lane and reads back
every mutation. Ordinary blocks use STORE tag `0x73`; parameter `0xF7` uses the
returned unlock challenge as its STORE tag.

`SIMULATE` is point-in-time validation with no physical I/O. Its progress
includes the raw manifest SHA-256. To bind execution to that review, issue
`PP WRITE_PATCH //PROJECT/NETWORK/p/UNIT VERSION EXPECT_SHA256=<64hex>`.
`SIMULATE` is true only when token 5 is `SIMULATE`; its digest option may follow
as token 6. `EXPECT_SHA256` is cmqttd's deliberate extension to native's
otherwise ignored trailing tokens, and a mismatch fails before identity or PCI
I/O. Version spellings accept plain hex, `$`, `0x`, `0b` and a Java-style
leading `+`; syntax and `-1` return 400, while parsed non-byte values return
408. Never retry a failed physical patch through another endpoint; an
incomplete transaction requires PCI reconnect. The proprietary Schneider
`patchset.zip` container is not accepted.

The controlled manifest is JSON. Keep every block within one native patch
range, use distinct parameter bytes, and retain the recovered version parameter
`0xF2`:

```json
{
  "schema": "cmqttd.pp-patch/v1",
  "version": "site-2026-09-27",
  "patches": [{
    "unitType": "KEYGL5",
    "minFirmware": "5.5.0",
    "maxFirmware": "5.5.99",
    "patchVersion": "01",
    "currentPatchVersions": ["00"],
    "patchVersionParameter": 242,
    "blocks": [{"parameter": 114, "dataHex": "A55A", "unlock": false}]
  }]
}
```

Firmware strings use native Java `String.compareTo` ordering, so `10.0` sorts
below `9.9`.
Blocks contain 1..12 bytes, start and finish wholly within `114..241` or
`247..254`, and may not overlap. `patchVersionParameter` defaults to and must
equal decimal 242 (`0xF2`), the C-Gate 3.4 `CBusUnit.N()` address; the document,
selected patch and block counts also have hard size limits. Non-overlap across
the two native ranges limits a selected patch to 136 bytes. Target version
`FF` is reserved as the interrupted-write sentinel; it may appear only in
`currentPatchVersions` for explicit recovery. A non-SIMULATE
failure after the first
physical write faults the programming lane and may have left the unit disabled
or on temporary version `FF`. Record the error, reconnect the PCI, inspect the
unit independently, then issue a new explicitly reviewed command. Recovery
from `FF` requires the same reviewed manifest to deliberately include `FF` in
`currentPatchVersions`; this reruns the entire verified pipeline and is not an
automatic bypass. Do not automatically retry, and do not edit the durable
database to imply completion. When a retry finds the target version and every
block already present, it recalls `0x70`; an enabled `9D40` result is read-only,
while any other value is repaired and verified before success. A successful
commit rechecks both the stable unit record and selected manifest digest, then
stores decimal `PatchVersion`, `PatchManifestSha256` and
`PatchManifestVersion` atomically. A concurrent replacement returns 409 and
does not attach provenance to the wrong database state.

The runtime PROGRAMMER queue supports:

```text
PROGRAMMER CREATE NAME "TASK NAME" "DISPLAY ROUTE"
PROGRAMMER LIST
PROGRAMMER STATUS NAME
PROGRAMMER TEST NAME TEXT...
PROGRAMMER ADD_INSTRUCTION NAME [priority=FIRST|LAST|DEFAULT|INTEGER] TYPE ARGS...
PROGRAMMER CANCEL_INSTRUCTION NAME ID
PROGRAMMER TRIGGER NAME START|PAUSE|RESUME|STOP|ERROR
PROGRAMMER DELETE NAME
```

Instruction TYPE is one of `PP_COPY`, `PP_SAVE`, `PP_SET`, `PP_END`,
`PP_UNLOCK`, `DALI_READ`, `DALI_PROGRAM`, or `DALI`. DALI_READ and DALI_PROGRAM
take one gateway target. DALI retains the public grammar after its type: the
subcommand comes first, followed by the normal mode/gateway/line/payload tail.
LIST/STATUS return native status-130 JSON. Programmer names match
case-insensitively and LIST preserves creation order. Cancellation retains the
total history and removes its remaining duration. Queues are process-local and
disappear on restart.

START validates INIT, returns `200 OK: triggered` after registration, and runs
asynchronously. TEST uses the retained three-second countdown. PP and DALI
instructions enter the same owned-session and physical backends as interactive
commands, using the PP ownership of the connection that added each instruction;
PP_COPY owns and cleans up one temporary session. The next instruction is taken
from the live queue, so work added while RUNNING executes. As in native C-Gate,
each executed PP/DALI reply is echoed to the ADD_INSTRUCTION connection under
that command's tag; clients must tolerate those unsolicited tagged lines.
STATUS excludes the active and failed instructions from `queueCount` and the
remaining estimate and retains them in `totalCount`. PAUSE/RESUME/STOP/ERROR are observed between
instructions and during TEST. The first failed receipt leaves ERROR and stops
the worker. START cannot replay terminal work, and an uncertain physical
command is never automatically retried. With the optional LOGIN gate, PP
mutations and PROGRAMMER create/delete/add/cancel/test/trigger require
authentication; catalogue, inventory, LIST and STATUS reads remain open.

The separate volatile deployment queue supports all retained command paths:

```text
DEPLOY_QUEUE ADD NAME
DEPLOY_QUEUE DELETE NAME
DEPLOY_QUEUE DELETE_ALL [ALL|PENDING|FAILED|COMPLETED]
DEPLOY_QUEUE LIST
DEPLOY_QUEUE RETRY NAME
```

LIST returns native status-130 TaskGroupSummary JSON with `progName`,
`progState`, `taskName`, `taskRoute`, `createdTime`, `startedTime`, `endedTime`,
and `remainingSeconds` in that order, listing failed, completed, active and
pending entries. DELETE removes a pending or finished entry (the active one
returns 502) and its PROGRAMMER registry entry. DELETE_ALL defaults to ALL
(pending, failed, completed; never active) and emits ordered 120/501 per-entry
rows followed by `200 OK: done`. These operations are local and never access
PCI.

ADD registers a pending entry, returns `200 OK: added` and emits updated. One
queue worker runs task groups in order: it emits started and executes an INIT
entry, waits for a directly started one, and files an already STOPPED/ERROR
programmer without execution. Completion emits ended with STOPPED. The first
fault emits one structured cmqttd debug receipt and ended with ERROR; the
worker does not claim native diagnostic-string equivalence. RETRY is accepted
only for a STOPPED/ERROR programmer in the failed/completed collections (INIT
is `502 illegal state`, unqueued is `501 failed: could not retry programmer`),
emits removeTaskGroup/addTaskGroup, reinitializes every instruction including
cancelled ones, returns `200 OK: retry added`, and deliberately executes the
whole task group again. RETRY is the only replay operation; a
fault never causes an automatic retry. ADD, DELETE, DELETE_ALL and RETRY require
LOGIN when the optional gate is armed; LIST and help remain open. PROGRAMMER
and DEPLOY_QUEUE state is process-local and empty after restart.

Ground exact claims in
`rust/testdata/fixtures/native_cgate_pp_programmer.json`,
`rust/testdata/fixtures/native_cgate_deploy_queue.json` and
`rust/testdata/fixtures/native_cgate_programmer_lifecycle.json`; the real-daemon
regressions are `rust/cmqttd/tests/system_cgate_pp_programmer.rs` and the
native differential `rust/cmqttd/tests/system_cgate_programmer_lifecycle.rs`.
Its deliberate deviations are listed in `docs/cmqttd-cgate.md`.

`PP RESET_TO_DEFAULTS SESSION` replaces the loaded session values with exactly
the `DefaultValue` fields from its decoded unit specification. The change is
staged: it performs no PCI or database write until a later `PP SAVE` or
`PP SAVE_TO_SOURCE`. A missing or malformed exact specification returns 408
without changing the session.

Run `NET SYNC` before `NET CLOCKS`; clock operations use the synchronized
physical inventory. Query mode reports native `120-address=...` rows. A target
of 1..10 and recovery `R` change `ClockGenEnable` only when the live unit has a
decoded direct schema, preserving neighbouring bits and requiring physical
readback. Inspect the response lines because native behavior can report a
per-unit failure before final status 200.

### Native HELP census

For original-runtime census work, the Toolkit repository retains a HELP-only
431-path differential between the existing owned Windows guest service
(C-Gate 2.11.10 build 3342) and the target C-Gate 3.4.0 build 2001 oracle. Use
[`native-cgate-help-differential.md`](../../../../toolkit-cli/docs/native-cgate-help-differential.md)
and `research/native_cgate_help_census.py`. The capture sends only
`HELP <path>` and `HELP *`; it does not establish Toolkit GUI execution,
command access at another login level, routed delivery, mutation, persistence
or any strict-ledger slot.

## General objects and inventory trees

The embedded cmqttd endpoint consumes untagged `#` and `//` command-file
comments without replying. Tagged markers are command text and retain the
captured syntax-error behavior. `OID` returns a fresh 301 RFC 4122 version-1
UUID, but that UUID is a factory result and does not resolve through DBGET.
`BROADCAST_EVENT EVENT-CLASS [EVENT-TEXT]` publishes the caller-supplied event to C-Gate
event subscribers without sending C-Bus traffic. `SHOW` provides native ordered
`?` parameter lists, `??` descriptions, `*` values, and named-property reads
for `cgate`, projects, project C-Bus, project, network, application, group,
unit, and output-terminal objects. Output aliases resolve to the native
canonical object path. Named fields match case-insensitively and retain the
caller's spelling in the response. The application and child schemas cover the
retained classes represented by IDs 25, 48, 95, 172, 192, 202, 203, 205, 208,
223, 224, 228, and 238. Foreign projects, missing objects and the captured
GET/SHOW trailing-token grammar are explicitly tested. A durable unit remains
distinguishable from a physically observed unit; SHOW itself never sends PCI
traffic.

`REPORT`, `TREE`, `TREEXML`, and `TREEXMLDETAIL` render the already observed
physical inventory together with durable database units and groups. The plain
form uses native 320 hierarchy framing; XML uses 343/347/344 framing and
escapes every retained text value. The application tree pins native labels,
`Groups` versus `Net Vars`, state, ordering, and detailed XML fields. Plain
TREE/REPORT tolerate the captured trailing tokens; XML and `NET TREE` accept
only their captured flag grammar. WITHSYNC/WITHPSYNC/WITHQSYNC never cause an
implicit physical scan. Run the explicit NET discovery operation when current
bus evidence is required.

`NEW UNIT`, `NEW GROUP`, and `NEW PHANTOM` create idempotent durable database
records under an existing selected network. NEW UNIT requires type and firmware
tokens and may attach an exact configured catalogue number. Known unit types
apply their captured firmware-token grammar; unknown types retain an opaque
nonempty token. The native matrix also pins address limits and application
children that return object-not-found or address-unsupported. A created unit
remains absent from physical presence and the TREE unit count until independent
discovery observes it. PHANTOM requires its initial byte, retains that byte as
metadata, and reports current level zero like retained C-Gate 3.4. With the
optional authentication gate armed, every NEW form requires LOGIN.

Ground exact claims in `rust/testdata/fixtures/native_cgate_general_tree.json`,
`native_cgate_show_objects.json` (62 commands),
`native_cgate_show_audit.json` (69 rows),
`native_cgate_show_appclasses.json` (78 rows),
`native_cgate_show_parser.json` (18 rows),
`native_cgate_new_bounds.json` (25 rows), and
`native_cgate_tree_appclasses.json` (three rows). Tagged status, ordering,
fields, and framing are compared exactly. Runtime host/IP/JVM metrics and
scheduled timestamps are shape-validated and normalized only when the fixture
declares them volatile. The real-daemon boundary is
`rust/cmqttd/tests/system_cgate_general_tree.rs`.

`DO //PROJECT/NETWORK/APPLICATION/GROUP ON|OFF|RAMP|TERMINATERAMP` uses the
same confirmed SAL path as the corresponding lighting command. On the direct
network, a nonzero-duration RAMP schedules an additional physical level-status
request after the table-snapped native duration plus 500 ms. A first status
report can show an intermediate level; only a later received report can update
the cached level to the physical result. A later confirmed direct command for
the same application/group cancels its pending final request; different groups
keep independent deadlines even when they share a status block. The deferred
request is skipped after an observed PCI replacement and never targets the
replacement transport;
reconnect racing just after the check may still receive that read-only request
on the captured old PCI. Immediate ramps and routed commands do not schedule
this additional readback. `DO
//PROJECT/NETWORK SYNC` runs the same physical identity-populating direct or
bridged read-only synchronization as `NET SYNC` and returns native `202 Done:
object` framing.
`DO //PROJECT/NETWORK UNRAVEL` runs the generation-bound physical planner used
by whole-network NET UNRAVEL and returns `202 Done: object` only after its final
inventory proof. Treat that as verified address inventory for the current PCI
generation; persistence and later power-cycle state still require observation.

## Mock service

The user-facing CLI is Python `cbus-toolkit cgate`; see [toolkit.md](toolkit.md) for installation, typed workflows, and JSON output. This reference describes its Rust test server. Connect the CLI with `--host 127.0.0.1 --port 20033` for the default mock listener; native plain TCP defaults to 20023.

## What is supported

The maintained registry combines 224 public headings from C-Gate manual section 4.5 with 268 registered bytecode command paths and three recovered Toolkit roots, producing 434 unique paths after overlap removal. Tests assert inventory sizes, uniqueness, help visibility, parser reachability, and dispatch reachability. Unknown commands return an error.

Core project, database, network, unit, group-level, label, lock, session, event, repository, and PP programming flows use shared in-memory state. Specialist application and hardware-facing commands have deterministic handlers so a client can exercise every registered path without Schneider services or physical equipment.

The Rust mock supports CLI clients and C-Gate command traffic. It does not provide persistent project storage, physical C-Bus access, firmware transfer, real port discovery, or exact device timing and side effects. The Python Toolkit CLI has its own native-server and physical-device workflows with separate limits and acceptance evidence. Full Toolkit parity remains unfinished.

## Start and connect

```sh
rust/target/release/cgate-mock --bind 127.0.0.1:0
```

Read the printed address, then connect with a line-oriented TCP client. For a fixed development port:

```sh
nc 127.0.0.1 20033
```

Commands may be untagged or tagged. A tag is written before the command:

```text
APIVER
[1] PROJECT LIST
[2] EVENT ON
```

Tagged replies retain the client tag. Multiline replies use a hyphen after the status/tag prefix for continuation lines and a space for the final line. Events may appear before a command's final response and can arrive asynchronously on subscribed clients, so clients must parse reply framing rather than assume one input line produces one output line.

## Addresses and stateful examples

C-Gate addresses use forms such as `//PROJECT/NETWORK/APPLICATION/GROUP`. The tests use examples like:

```text
[1] PROJECT LIST
[2] PROJECT USE TEST
[3] LIGHTING ON //TEST/254/56/1
[4] LIGHTING RAMP //TEST/254/56/1 128 20
[5] LIGHTING OFF //TEST/254/56/1
```

These commands require suitable model state; a fresh mock may return a not-found response for an address that has not been created. Use `HELP` and the repository command inventory for discovery, and construct a project/network/application/group before testing level changes.

Programming sessions are lock-gated:

```text
[10] PP LOCK L //TEST/254
[11] PP START S L
[12] PP NEW S KEY1 1.2.67
[13] PP SET S Example value
[14] PP GET S *
[15] PP END S
[16] PP UNLOCK L
```

Run with `--deny-programming` when testing access denial. Supply `--unitspec DIR` when catalogue-backed parameter schemas are required. Without vendor specifications, the model still supports the spec-free programming behavior allowed by the command.

With a synthetic `cbusunits.xml` and specs in that directory, the mock exposes
the same bounded CATALOG_INFO/GET_UNIT_CATALOG/GET_UNIT_SPEC/catalog-number,
LOAD_FROM_FILE and raw-memory operations as cmqttd. Its PROGRAMMER queues are
also runtime-only and deliberately do not run physical instructions. Its
DEPLOY_QUEUE models native lifecycle, summaries, events, deletion and explicit
retry without claiming bus effects. The embedded cmqttd service is the endpoint
whose START/ADD/RETRY worker executes admitted PP/DALI instructions through the
shared PCI. Use only synthetic or privately owned catalogue data; the repository
intentionally contains no vendor specs.

## Sessions and events

The server model is shared across TCP connections. Each connection keeps its own selected project and event mode. `EVENT ON`, `EVENT OFF`, or a detailed `e[+0-9]s[0-9]c[0-9]` mode controls delivery. Subscribed clients receive cross-client events; the originating client receives eligible command events in order before its reply. The mock keeps its documented `e+s0c0` initial mode, whereas an embedded cmqttd connection starts at native `e0s0c0`.

`BROADCAST_EVENT` uses the native timestamped `703 cmdN - broadcast_event`
envelope in both `cgate-mock` and cmqttd. It is a level-three event: `e2...`
filters it, while `e3...`, higher numeric modes and `e+...` deliver it. The
first argument is preserved and need not literally be `SP`; an empty command
is 400 and any accepted form is one volatile fanout event plus `200 OK.`.

The embedded cmqttd service now delivers subscribed events while its serial
command awaits programming, using its existing 512-entry bounded broadcast
receiver. Owner-only programmer replies and event filters remain in effect.
Continuous events cannot starve a ready command; a finite queued prefix drains
before its terminal response. Each stalled event write has a 10-second timeout;
this is not an aggregate command deadline. Overflow for subscribed delivery
fails explicitly and dropping incomplete programming retires its PCI generation.
Later command input remains under TCP backpressure without a detached task.
The separate mock TCP fanout now bounds each peer's whole batches and active
wire payload as described below. See
`docs/cmqttd-cgate.md` and
`toolkit-cli/docs/feature-batch-2026-10-02-conversion-csv-liveness.md` for owned
software tests and outstanding native/hardware acceptance.

## Resource bounds

The real cmqttd service admits a 256 MiB serialized version-one JSON repository.
Its startup and atomic commit paths stream through independent byte limits.
`DBGET`/`DBGETXML` preserve their existing admission/selection behavior without
whole-repository rollback snapshots. Inspect `repository_max_bytes`,
`repository_storage` and `repository_snapshot_free_reads`; this is a bounded
cmqttd profile, not a native capacity claim. Sixteen simultaneous large backups
have complete restart/readback/MQTT evidence on owned fixtures. Mutation clones
and original capacity comparison remain open. A post-rename directory-sync
failure now retains the replaced durable model and returns the exact local
`500 Database commit applied; durability unconfirmed; do not retry` reply.
Inspect `repository_commit_uncertainty`. The Python transport closes on that
exact reply; parent/SceneManager recovery suppresses inverse writes even on a
still-connected supplied client. Ordinary complete 500 errors keep their
existing behavior. Reconnect explicitly for read-only inspection; no automatic
retry, restore, project CLOSE/LOAD or power-loss durability claim is permitted.
All 19 save callers and eight deterministic fault tests are distinct from broad
OS or hardware acceptance. Read `docs/cgate-repository-capacity.md`.


- Input line: 1 MiB maximum.
- Here-document body: 16 MiB maximum.
- CGL import: 10,000 modeled application/group/level objects maximum.
- Library event queue: 4,096 entries by default, with an overflow marker.
- Mock TCP peer delivery: at most 512 admitted whole batches and 32 MiB of active/queued wire payload. Origin-filtered events and the complete reply/document are admitted atomically; continuation count is not the batch count. Overflow or a ten-second batch write timeout closes that peer. A lost receipt may follow execution; never replay based on reconnection. Model, aggregate clients, transient formatting, allocator metadata and socket buffers are outside these bounds.
- Unit-spec file: 8 MiB maximum; include traversal is capped at 128 files and checked for directory containment.

Use loopback and an ephemeral port in automated work. Stop the child process after the check. Do not expose the mock listener beyond the intended test environment.

`DBGETXML //PROJECT` reads an existing loaded project's modeled
Installation/Project wrapper and all modeled Network subtrees without changing
session selection or accessing PCI. Networks are emitted in numeric address
order. This enables the Toolkit database CSV single-unit/network/project
snapshot workflows. Unmodeled native wrapper metadata is omitted; do not use
this view as a lossless Schneider archive or infer original Toolkit manager
order. See `docs/cmqttd-cgate.md` and the CSV profile restrictions.


### Database conversion and independent PP names

The maintained Rust servers keep scalar Unit identity separate from PP values,
including colliding UnitType, UnitName, UnitAddress and OID names. Prefer complete
Unit XML when importing a known PP image; never reconstruct a missing colliding
PP from scalar metadata. Spec-backed database PP LOAD selects the schema by
scalar identity, validates staged input and preserves the previous session on
failure. Database SAVE replaces the declared PP list in specification order;
this does not establish native byte-memory GET/SAVE normalization.

CONVERTUNIT catalogue/move database results match thirty fresh original cases
in each Rust server for ordered PP, selected identity, channel metadata and
local save/load preservation. Use the existing typed cgate conversion commands
with their reviewed backups and explicit targets. Native LOAD200 and GET315/408
are separate facts: short arrays can load and still fail GET. The Python client
retains a successful native PP LOAD462 reset-to-default advisory in its reply;
other errors remain fatal. No hardware or full Toolkit conversion acceptance
follows from those database comparisons. See
[batch evidence and remaining work](../../../../toolkit-cli/docs/feature-batch-2026-10-01-conversion-pp.md).

For a reviewed RELDN4 → RELDN4A database move, use `conversion plan-move`
with private specs, a distinct absent backup, `--exclusive-project` and a new
`--output` file. Review the complete binding, then use `apply-move --plan FILE
--journal NEW_FILE`; it verifies the backup, converts once, saves, reopens and
checks the full project and fresh PP. Every project network must be closed and
idle. Keep journals together under exclusive project ownership. After any
uncertain failure use `conversion recover --journal FILE` on the same endpoint.
Recovery reads the current model and backup without conversion, save, reopen
or restore; a converted loaded model alone cannot prove an uncertain project
save. Require the complete apply result before claiming database persistence.
This bounded workflow is separate from Toolkit client-side tweakers and
physical programming. See the [operator guide](../../../../toolkit-cli/docs/conversion.md#reviewed-move-with-save-reopen-and-recovery).


## Network language objects

cmqttd and the owned mock implement the Toolkit Network language collection
commands independently from Group/Level TagsDLT. `DBADD !NETWORK_OID Languages`
creates a singleton collection; `DBADD !NETWORK_OID/Languages Language` creates
an initially incomplete row. Require one301 issued UUID, then set/read its
`ID` and `TagValue` through that exact OID. Scalar reads use342, setters/deletes
use200. `DBGET !NETWORK_OID/Languages`, `DBGETXML` and `DBDELETE !ROW_OID` use
owned local database state. No PCI command is sent. Complete Network XML admits
complete unnamespaced language rows with nonconflicting OIDs. IDs use signed
i32; XML1.0-unrepresentable text refuses atomically. Existing row order,
custom names, duplicate real IDs and default ID0 remain retained. Project
save/reload and service JSON restart preserve identities. Legacy numeric
startup import validates Languages separately without re-admitting incomplete
Units or requiring a previously absent Interface/NetworkNumber. A successful
language mutation installs an owned overlay; read-only access does not.

Original serializer position, native callback save count, GUI/physical language
switching and Schneider SQLite interchange remain unaccepted. Standalone
language copying is refused. Read `docs/cgate-network-languages.md` and query
`database_network_languages`, `database_network_language_operations` and
`database_network_language_physical_io` in CMQTT CAPABILITIES. Never replay a
mutation after an uncertain receipt.


## Toolkit image FILE spelling and TLS event flush

The maintained virtual FILE service recognizes exact uppercase
`%PROJ%/PROJECT/…` when PROJECT exists and there is no existing project named
PROJ. In that named flat-repository profile it shares canonical
`%PROJECT%/PROJECT/…` storage. Existing PROJ project namespace behavior is
preserved. It never grants host filesystem access, and is not universal native
repository-template equivalence or a `%PROJ%` root directory implementation.

While a command awaits programming, subscribed event delivery now bounds
write_all and flush together by the same ten-second deadline. Actual rustls
tests show encrypted output reaches the same socket before the command finishes;
stalled/failed flush cancels the command without replay. Owned daemon tests
exercise pending programming alongside MQTT. Native/physical timing acceptance
and broader aggregate resource guarantees remain separate.
