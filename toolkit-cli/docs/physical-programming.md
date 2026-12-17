# Guarded physical PP programming through cmqttd

`cbus-toolkit cgate physical-pp` is the typed physical counterpart to the
generic `cgate unit` programming API. It uses the production `CGateClient` and
the native `PROJECT USE`, `PP LOCK`, `PP START`, `PP LOAD`, `PP INFO`, `PP GET`,
`PP SET`, `PP SAVE`/`PP SAVE_TO_SOURCE`, `PP END`, and `PP UNLOCK` commands. The
selected cmqttd service owns the CNI connection and resolves a database bridge
route; the Python process does not open a second PCI connection.

The workflow admits the ten methods currently declared by cmqttd:
`direct`, `paged`, `ncc`, `edlt`, `giu`, `sgiu`, `dali`, `goc`, `gocbyt`, and
`goc2`. A missing `ProgramMethod` in the native schema means `direct`, matching
the C-Gate specification behavior.

## Inspect one method

```sh
cbus-toolkit cgate --host 127.0.0.1 --port 20023 \
  physical-pp inspect //PROJECT/NETWORK/p/UNIT --method edlt

cbus-toolkit cgate --host 127.0.0.1 --port 20023 \
  physical-pp inspect //PROJECT/NETWORK/p/UNIT --method direct \
  --parameter UnitName --parameter Project
```

The command first reads `CMQTT CAPABILITIES`. It requires the cmqttd service,
physical and routed PP LOAD support, the requested method, a connected PCI, and
a `ready` programming lane. It then derives the exact `//PROJECT/NETWORK` lock,
loads the physical source, parses `PP INFO *`, and reads either every parameter
using the requested method or the explicitly selected parameters. It rejects a
method mismatch before any edit or save.

Inspection performs physical reads. It returns no persistence claim and sends
no PP save.

## Edit and verify

The new [classic DLT Indicators journey](classic-dlt-physical-workflow.md) adds
`physical-pp dlt-indicators` for one exact supported profile. Its Python
admission is implemented and fails closed on servers without loaded-session
identity; integrated acceptance awaits the centrally reviewed Rust identity
seam and rebuilt binary. Generic `apply` retains its existing behavior.

```sh
cbus-toolkit cgate --host 127.0.0.1 --port 20023 \
  physical-pp apply //PROJECT/NETWORK/p/UNIT --method direct \
  --set UnitName GARAGE --set Project GRENACHE \
  --journal journals/unit-4-attempt-1.json
```

Every apply without `--dry-run` requires `--journal PATH` (see
[Attempt journal and recovery](#attempt-journal-and-recovery)).

Omitting `--destination` selects native `PP SAVE_TO_SOURCE`. An explicit
physical destination on the same project and network lock selects `PP SAVE`:

```sh
cbus-toolkit cgate --host 127.0.0.1 --port 20023 \
  physical-pp apply //PROJECT/NETWORK/p/4 --method goc2 \
  --set ParameterName '0x12 0x34' --destination //PROJECT/NETWORK/p/5 \
  --journal journals/unit-5-attempt-1.json
```

All `--set` rows are validated for unique names and native quoting before the
capability command. After physical LOAD, every parameter must exist and use the
one selected method before the first `PP SET`. The command captures the values
before editing, stages each edit, and reads every edited parameter back from the
same PP session. It then issues exactly one save command.

After a confirmed save, the first session is ended and unlocked. A distinct
session performs another physical `PP LOAD` from the saved destination, repeats
the schema checks, and compares every edited value. Numeric comparison follows
the declared native type and array length, so spelling-only differences such as
`0x00` versus `0x0` do not cause a false failure. The schema itself must remain
identical. The successful JSON reports `saved=true`,
`staged_readback_verified=true`, and
`fresh_physical_readback_verified=true`.

`--dry-run` performs the physical load, schema checks, edits, and same-session
readback, then releases the PP session without a save or second load. It is a
hardware-reading and temporary server-session operation, not an offline plan.

## Failure and persistence boundary

The client never retries a `PP SET`, `PP SAVE`, or `PP SAVE_TO_SOURCE`. If a
save reply is rejected, lost, times out, or is interrupted, the emitted
`physical_programming_evidence` keeps `save_attempts=1`, `saved=false`, and
`save_outcome_uncertain=true`. Do not repeat that operation until the device and
server state have been independently inspected. A confirmed save followed by a
fresh-read mismatch reports `saved=true` and
`fresh_physical_readback_verified=false`; it also is not replayed.

An apply against a decoded unit specification containing any NCC parameter
additionally requires `physical_pp_routed_nvm_commit=true`, even when the
selected edit uses another method. cmqttd's native boundary is unit-wide: after
any confirmed change in that C-Bus 3 specification it performs the separate
Save-to-NVM sequence. The client checks the complete schema after physical LOAD
and refuses before the first `PP SET` when that capability is absent. Inspection
and dry-run remain available without it. The output always keeps
`power_cycle_persistence_verified=false`,
`original_toolkit_workflow_executed=false`, and
`hardware_method_matrix_accepted=false`. A fresh PP reload proves the selected
service read back the encoded value during that run. It does not prove behavior
after power loss, every device/firmware combination, a live bridge route, or
execution of the original Toolkit UI.

## Attempt journal and recovery

A save writes a durable attempt journal (`cbus-physical-pp-journal-v1`). The
client creates it with an exclusive create and fsyncs the file and its
directory before it sends the SAVE. It uses the same envelope as the
selected-serial attempt marker: `send_may_have_occurred=true` and
`read_only_recovery_only=true` from creation, because a crash at any later
point may leave the journal as the only evidence. The journal never
authorizes a replay.

The immutable `plan` holds the following. `attempt_id` is the SHA-256 of the
canonical plan.

- The unit identity: source, destination, lock, project, network and unit.
- The SHA-256 of the complete loaded schema.
- The method, the native save form and whether the unit-wide NVM commit
  applies.
- The captured cmqttd `pci_generation`.
- Each edited range in unit-specification order: parameter, logical PP
  address, byte length, and the SHA-256 of the loaded and staged bytes.

The client reads the loaded and staged bytes from cmqttd's own `PP DEBUG mem`
session rows. It also checks that the SET change map covers exactly the
extent derived from the declared layout. A disagreement refuses before the
journal is created.

Each later phase is an atomic, fsynced replacement. Before it replaces the
file, the client checks that the file still holds its previous bytes. The
phases are:

- `planned`
- `save-sent`, written before the SAVE is sent; if this write fails, no SAVE
  is sent
- `save-confirmed` or `save-uncertain`
- `readback-verified`, `readback-mismatch` or `readback-unavailable`
- `complete`

Per-range `store_state` moves from `planned` to `possible` when the SAVE is
sent, and to `confirmed` after cmqttd's 200 reply. That reply covers each
range's tagged STORE acknowledgements and its exact per-range readback. After
a failed SAVE, the client reads cmqttd's reply
`after N confirmed write(s)`. The first N planned ranges become `confirmed`,
the next becomes `uncertain`, and the rest become `not-attempted`. When the
failed reply also carries per-range continuation rows and the PCI generation
is unchanged, each planned range instead follows its row outcome: `confirmed`
stays `confirmed`, `uncertain` and `not-attempted` stay `uncertain`, and
`skipped-unchanged` becomes `skipped`. A lost
C-Gate connection or any other reply leaves every planned range `uncertain`.
`nvm_commit` follows the same rules. A failed Save-to-NVM, such as a lost
EXECUTE or a lost POLL after a running EXECUTE, is recorded as `uncertain`.

The client also rechecks cmqttd's `pci_generation` immediately before the
SAVE and after a 200 SAVE reply; `pci_generation_guard` records both reads.
A save is refused before LOAD when the preflight reports no integer
generation. A changed, missing or disconnected generation, or a failed
capability read, moves the journal to `save-uncertain` with no completion,
fresh readback or replay. Before the SAVE, nothing is sent: ranges become
`not-attempted` and `save_reply.sent=false`. After the reply, every
`possible` range and NVM commit becomes `uncertain`. Either way only
read-only `recover` can resolve the journal. A failed SAVE reply is not
rechecked; its cmqttd confirmed count already governs the states. This is
an owned safety rule, not native C-Gate behavior.

The client refuses a save before any C-Gate command in two cases:

- The selected journal path already exists.
- Another `*.json` journal in the same directory names the same destination
  unit and is neither complete nor resolved.

Keep one journal directory per site. Use a new file name for each attempt.

```sh
cbus-toolkit cgate --host 127.0.0.1 --port 20023 \
  physical-pp recover --journal journals/unit-4-attempt-1.json
```

`recover` preflights capabilities and performs a fresh physical `PP LOAD` of
the journaled destination. It never sends SET, SAVE, UNLOCK or NVM commands.
If the schema digest differs, every range is `unreadable`. Otherwise, each
range is classified by its fresh bytes:

- `expected`: the bytes match the staged digest.
- `unchanged`: the bytes match the loaded digest.
- `mixed`: the bytes match neither digest, for example after a multi-group
  range was interrupted part-way through.
- `unreadable`: the bytes could not be read.

The report outcome is `observed_expected`, `observed_unchanged`,
`observed_partial`, `observed_mixed` or `unreadable`. Recover appends each
observation to the journal. It marks the journal `resolved` only when every
range is `expected` or `unchanged`, and then exits 0. A `mixed` or
`unreadable` result exits 1 and keeps the unit's later saves refused.

A fresh LOAD cannot observe a C-Bus 3 NVM commit. When the journal does not
record a confirmed commit, `nvm_commit_uncertain=true` is reported.
`power_cycle_persistence_verified` stays false.

On a plain `--tcp` CNI drop, cmqttd reconnects in process and advances its
`pci_generation` counter through the existing generation guards instead of
exiting. Recovery therefore reports both the journaled and fresh generation,
requires that generation to remain stable while the fresh session is read,
and leaves the journal unresolved if it changes during observation. A
restarted daemon still reports its fresh counter without comparing it to the
journaled one.

## Native method and protection contract

cmqttd follows the per-method limits of C-Gate 3.4's `lP` PP codec. Every
STORE group holds at most twelve bytes (`direct`, `paged`, `ncc`, `edlt`,
`giu`, `sgiu`, `dali`), ten bytes (`goc`, `gocbyt`) or eleven bytes (`goc2`),
and `paged`/`ncc` groups also end at a 256-byte page. Page-aware methods
select the page (`39`) before the first group on each page. OEM methods
reselect the `41` pointer before each `42` data group. GIU writes its run
flag halt (`FC 03 00`) before its STOREs and resume (`FC 03 01`) after them.
DALI waits one second before its first STORE. GOC selectors and STOREs are
acknowledged as `32 FF <tag>` for `goc`/`gocbyt`, but a `goc2` unit names the
low byte of the selected or stored address (`32 <addr & FF> <tag>`), as native
`bo` requires for the `CBusGOC2Dimmer` class. Reads use the native single
request limits: twelve bytes for `direct`, `paged`, `giu`, `sgiu` and `dali`,
six for `goc`/`gocbyt`, and up to 255 for `goc2` and `ncc`; `edlt` keeps the
captured 128-byte block. A paged or NCC reply fragment must name the
parameter of its own first byte (`start + bytes received`), as native `L`
requires.

Protection follows the same save loop. `none` and `checksum` use the
identical tagged STORE; the tag is a transaction index and no checksum field
is rewritten. `lock` sends one `11` UNLOCK for each group's first parameter,
then that group's STORE. `special` fields and non-bit `factory` fields are
skipped. A `factory` field of Type `bit` is native class 14 and uses the
ordinary STORE. When `physical-pp apply` edits a skipped field, the save is
confirmed but the unit is unchanged. The fresh reload then reports
`fresh_physical_readback_verified=false` and exits with status 1.

[`pp-protection-matrix.json`](pp-protection-matrix.json) lists the
method/protection pairs that the decoded Toolkit 1.18 specifications declare.
It contains only names, declaration counts, per-type counts, source file
names, and SHA-256 digests. It never retains specification text. The 280
inputs admit 19 pairs:

- `direct` with `none`, `checksum`, `lock`, `factory` and `special`
- `paged` with `none`, `checksum`, `lock` and `factory`
- `ncc` with `checksum` and `factory`
- `sgiu` and `goc2` with `none` and `factory`
- `edlt`, `giu`, `dali` and `gocbyt` with `none` only

No specification uses `goc`. Only `direct` and `paged` declare factory bits.
To regenerate the table, or to check it with `--check`, run
`research/derive_pp_protection_matrix.py` with `CBUS_UNITSPEC_DIR`.

cmqttd keeps several documented differences from the native codec:

- It reads exact parameter extents. Native LOAD instead reads a whole
  N-byte block from each parameter start.
- It never halts a GIU during LOAD, so reads remain write-free.
- It selects the page again at the start of each paged STORE range.
- After every STORE range, it reads the complete range back.
- It writes a whole parameter when any byte changed, and skips a parameter
  whose staged bytes equal the loaded bytes. Native C-Gate writes the bytes
  a `PP SET` marked, even when the value is unchanged.
- It stores each changed parameter separately, numbering STORE tags from
  zero. Native C-Gate merges adjacent fields with the same method and
  protection, and numbers groups across the whole save.
- It sends the C-Bus 3 Save-to-NVM EXECUTE only after a changed range was
  verified. Native C-Gate ends every `SAVE_TO_SOURCE` to a C-Bus 3 unit with
  EXECUTE, including a save with no `PP SET`.
- It identifies the unit and pre-reads each changed range before SAVE. Native
  SAVE sends only the STOREs and their page, UNLOCK, run-flag and NVM
  requests.

When one parameter changes in every byte, its STORE groups, tags and UNLOCK
order match the native group plan. The extra writes and readbacks repeat
values that are already on the unit.

## Evidence

`tests/test_physical_programming.py` exercises all ten methods, both save forms,
dry-run, capability and schema refusal (including the mixed-method unit-wide NCC
preflight), uncertain save handling, fresh-read mismatch, and zero replay.
`tests/test_cli_physical_programming.py` pins the exact tagged C-Gate command
order through the production socket client.
`tests/test_cmqtt_interop.py` drives a direct-method physical write and fresh
reload through the production Python CLI, real cmqttd, and an independent
synthetic PCI. `tests/test_cmqtt_programming_methods_interop.py` extends that
real product boundary with an independent Python peer and a separately
derived expected transcript. Its module docstring cites the source of each
expectation. The peer checks the literal route, unit, checksum, parameter, tag
and count. Before every matching response, it injects valid wrong-route,
wrong-unit and stale parameter/tag frames. The tests pin the complete request
transcript of LOAD, one SAVE_TO_SOURCE and the fresh LOAD:

- All ten methods on the local network and through one bridge, with two-byte
  fields.
- All ten methods through one bridge with 23- or 25-byte fields. These cover
  three STORE groups with their offsets and tags, twelve-byte recall blocks,
  page-crossing `paged`/`ncc` ranges, fragmented NCC and eDLT replies, and
  the GIU halt/resume bracket. They also check that the DALI settle is at
  least one second.
- All ten methods through six bridges with 23- or 25-byte fields.
- Every admitted method/protection pair from the matrix, on the local
  network and through one bridge. These include lock UNLOCK counts, factory
  and special skips, and factory-bit writes.
- Unchanged fields that are pre-read but never stored or committed. These
  cover all 19 admitted method/protection pairs and the edge layouts below.
- The unit-wide NCC rule: a `direct` edit in a specification that declares
  NCC fields is followed by Save-to-NVM EXECUTE and POLL. A second profile
  pins the idle EXECUTE: the save commits with EXECUTE alone and no POLL.

The peer's `drop_on=(phase, range_index)` interrupts a two-range save at each
uncertain boundary, for all ten methods: before a STORE is applied, after a
multi-group STORE chunk is applied but before its ACK, after the final ACK
but before the exact readback, between ranges (page-crossing for `paged`),
and after the second range's STORE is applied. GIU resumes after each range
before its readback, so its between-range drop lands on that resume and
leaves range 0 unconfirmed. NCC cases also check that NVM is `not-reached`.
Separate `ncc` cases drop at NVM EXECUTE, and after a running EXECUTE but
before POLL. Each case asserts the following:

- The peer captures the journal when the first STORE arrives, and it already
  says `save-sent`.
- Per-range store states and the NVM state match cmqttd's reply.
- A restarted daemon's `recover` performs only reads on a new PCI connection
  and classifies each range from the peer's actual memory, including `mixed`
  for a partly written 25-byte range.

A further case shows that an unresolved journal refuses repeat saves before
I/O, both on the same path and on a new path in the same directory, until
recovery resolves it. Field preservation covers all 19 admitted
method/protection pairs and the edge layouts below. Each save runs with
declared neighbour fields on both sides, plus undeclared guard bytes and a
field in another memory space. The default layout crosses a page for
`paged`/`ncc`. The test snapshots the peer's complete memory, and only the
target range's bytes may change. A lock target needs one UNLOCK per STORE,
and a GIU save must halt the unit and then resume it. Factory and special
targets change no byte, and `recover` classifies them `unchanged`.

The edge layouts belong to each admitted method. For `paged` and `ncc` they
include the last byte of a page, the first byte of the next page and a
four-byte range across that boundary. Every method also gets fields of exactly
one native STORE group, one STORE group plus one byte, one RECALL block, and
one RECALL block plus one byte. The RECALL limits are 255 bytes for
`ncc`/`goc2` and 128 for eDLT. For `paged`/`ncc`, these block fields start
at a page start so a page split cannot hide a block edge. All of these cases
are scripted-PCI evidence only.

The Rust test
`stale_ack_from_retired_generation_cannot_complete_a_new_generation_store` in
`cbus-transport` shows the following sequence. An ACK and readback delivered
by a replacement PCI link before the new STORE exists do not complete it. The
new STORE times out, and its generation is retired.

Separate cases reject an over-count correlated read before any save. Others
drop the PCI after the first STORE of `direct`, `paged`, `ncc`, `giu`,
`edlt`, `gocbyt` and `goc2`. Each drop must be reported as uncertain, with
no later chunk, repeated STORE, GIU resume or NVM commit.

`research/verify_network.py --fixture key4 --backend local` runs the owned
C-Gate 3.4 service at the Clipsal access level. A 2026-09-29 run completed
native UnitName LOAD, SAVE_TO_SOURCE, restore and disk reload. Native LOAD
recalled twelve bytes (`1A2A0C`) for the six-byte field. SAVE sent one
six-byte tagged STORE (`A82A00...`). The run still reports `incomplete`
because it does not establish device checksum behavior.

`research/native_pp_method_transcripts.py` drives owned native C-Gate
3.4.0.2001 and cmqttd through the same `PP LOAD`, `GET`, `SET`,
`SAVE_TO_SOURCE` and `GET` session. The target is a research-only synthetic
unit that answers one method's memory protocol from zero-filled memory. One real
catalogue type represents each method family with a native specification:
KEY4 `direct`, WRD4F1 `paged` (page-1 field plus a page-0 `lock` field),
RELDN4A `ncc`, KEYGL5 `edlt`, PC_GIM `giu`, PC_TSA `sgiu`, PC_DAL2B `dali`,
DIMPR12 `gocbyt` and DIMAR12 `goc2`. No Toolkit 1.18 specification uses
`goc`. Each native case runs in a fresh owned daemon. A case whose synthetic
discovery stalls a PP command is repeated from the start and never resumed.
[`native_cgate_pp_method_transcripts.json`](../../rust/testdata/fixtures/native_cgate_pp_method_transcripts.json)
retains the sanitized commands, replies, per-phase requests and fixture
writes from both endpoints, plus a reviewed difference catalogue. The
captures establish these facts:

- Both endpoints leave identical memory, and their STORE, page, UNLOCK, GIU
  run-flag and NVM requests are byte-identical for `direct`, `ncc` edits,
  `giu`, `sgiu`, `dali`, `gocbyt` and `goc2`.
- Native `paged` numbers its second STORE tag `01`, while cmqttd uses `00` in
  each verified range. Native `edlt` merges two adjacent one-byte fields into
  one STORE. Both are recorded as deliberate cmqttd differences.
- Native Save-to-NVM gating (#34): RELDN4A sends `E3 81 00 04` after an NCC
  edit, after a SAVE with no SET, and after a SET that repeats the current
  value (which it also stores). cmqttd commits only the changed edit.
- Native GIU brackets GET reads, as well as SAVE, with the run flag, and
  DALI waits one second before its first SAVE request on both endpoints.
- Native accepted a `goc2` selector or STORE acknowledgement only in its
  low-address-byte form. With `32 FF <tag>` its address selection failed with
  408, and it retransmitted the STORE three times but still reported SAVE
  success. cmqttd previously required `FF` for `goc2` and failed its LOAD.
  It now correlates the native form and keeps `FF` for `goc`/`gocbyt`.

`tests/test_native_pp_method_transcripts.py` checks the committed record
offline. Under the native gate, it recaptures native C-Gate and replays cmqttd
against the committed requests and memory. The unit is a synthetic fixture.
It does not establish device firmware, checksum or persistence behavior.

The machine-readable method roster and lower Rust scripted boundary are in
`rust/testdata/fixtures/native_cgate_routed_pp_methods.json`; protection is in
`native_cgate_routed_pp_protection.json`, and the exact C-Bus 3 nonvolatile
sequence is retained in the [routed NVM commit fixture](../../rust/testdata/fixtures/native_cgate_routed_nvm_commit.json).
The Python and Rust peers are scripted transports. They explicitly do not
claim a live bridge, power-cycle persistence, original Toolkit execution, or
broad device and firmware acceptance.
