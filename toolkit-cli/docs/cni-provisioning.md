# Commission a CNI2 and add a C-Bus network

Use this workflow on the same Ethernet broadcast domain as the CNI2.
It can identify a device by MAC even when its configured IP is unknown
or reported as 0.0.0.0, provided the device can answer UDP discovery.
A silent device cannot be configured through this workflow.

The [Clipsal IP Utility](https://updates.clipsal.com/ClipsalSoftwareDownload/mainsite/cis/technical/downloads/index.html)
1.5.0.3 definitions for 5500CN2 and 5100CN2 expose static IP, mask,
gateway, TCP port, description and advanced transport settings. DHCP, legacy CNIs, Wiser and
C-Bus unit addresses are outside this write path. See the
[installation instructions](https://download.se.com/files?p_Doc_Ref=CLPDOC_W0001407&p_File_Name=W0001407.PDF#page=8).
The Python workflow has been tested with a simulated device and the local
C-Gate encoder. Factory hardware acceptance is still pending.

## Inspect and plan

Use an isolated commissioning LAN. Disconnect C-Gate and other CNI clients,
close IP Utility and reserve a free address outside the DHCP pool.
Replace the example values below. Bind to a local adapter already configured
on the **target** subnet. Allow UDP 20050 in both directions.

```sh
cbus-toolkit interface inspect-cni --bind 192.0.2.3 --details
```

Check the MAC and serial against the physical label. The source IP can
differ from the stored IP. If there are no replies, check power, cabling,
VLAN, firewall and adapter selection. Try the vendor IP Utility before
assuming the device has no IP. For a known reachable CNI, use
`--destination` to select a numeric unicast address. The default is
255.255.255.255. Unicast will not detect other devices claiming the same IP.

```sh
set -- --bind 192.0.2.3 --mac 02:00:00:00:00:01 \
  --ip 192.0.2.20 --netmask 255.255.255.0 --gateway 192.0.2.1 --port 10001
cbus-toolkit interface provision-cni "$@"
```

These shell examples use positional arguments to keep all settings identical.
Use gateway 0.0.0.0 for no router. Omitting the port preserves the reported
value and skips an independent port comparison on later verification.
The CLI refuses ambiguous devices, active clients, unknown variants and
malformed replies before writing. Discovery cannot prove that the address
is free. Review `before`, `target` and `changes`. If already verified
there is no write or plan ID.

## Optional properties

Inspection reports the catalogue number and CNI firmware. Add `--details`
for description, manufacturer ID, model, PCI firmware and the transport
settings supported by the device. Missing properties are unavailable.
The standard query remains small for older units.

Add options to the same argument list before planning. Carry them through
apply and verification. For example, to label the CNI and enable keepalives:

```sh
set -- "$@" --description "Lab interface" --setting send_keepalives=1
cbus-toolkit interface provision-cni "$@"
```

Description accepts 0–127 printable ASCII characters. Repeat
`--setting NAME=VALUE` for each parameter. Values are decimal raw device
values. The following limits describe the wire format, not recommended
operating ranges. Leave timer defaults in place unless the device vendor
provides values for the installation.

| Names | Property IDs | Range |
| --- | --- | --- |
| `send_keepalives` | 17 | 0 or 1 |
| `default_rto`, `minimum_rto`, `maximum_rto` | 18–20 | 0–65535 |
| `delayed_ack_timeout`, `connection_timeout`, `fin_wait_2_timeout`, `time_wait_timeout` | 21–24 | 0–65535 |
| `keepalive_timeout`, `keepalive_retry`, `max_retransmits`, `max_keepalives` | 25–28 | 0–65535 |
| `send_delay`, `send_delimiter`, `send_length` | 31–33 | 0–255, firmware 0.1.3 or newer |

The CLI requires a successful read of every requested property and checks
each value again after applying. Unspecified fields are left alone.

## Apply once and verify

The [Python encoder](../src/cbus_toolkit/cni_t32.py) is the default.
No JDK or external C-Gate archive is required.

```sh
cbus-toolkit interface provision-cni "$@" --apply REPLACE_WITH_PLAN_ID
cbus-toolkit interface verify-cni "$@"
```

For interoperability checks, `--codec` or `CBUS_CNI_CODEC` selects an
optional Java encoder. This requires java and javac on PATH and either
the pinned C-Gate 3.4.0.2001 JAR or the original
`cbus-decompiled/archives/cgate-decompiled.tar`. The
[adapter](../src/cbus_toolkit/cni_codec.py) checks the JAR or source hash.

Enter the authorised site password at the prompt. For automation use
`--password-stdin` with one line from a secret provider. Only printable
ASCII is supported. A blank line explicitly selects an empty password.
The CLI rechecks the device and plan before sending a single write.
It waits five seconds and makes up to three discovery attempts. Readback
checks identity, settings and source address. It does not open the TCP port.

**If the outcome is uncertain, run only verify-cni.** A lost response may
mean the write succeeded. Use broadcast or the new destination, check
the adapter and allow time for restart. Inspect the same MAC again before
planning any correction. Do not loop over apply.

## Create the network

After verifying the Ethernet settings, review the project and network
plan. The first command only discovers the CNI and prints the proposed
steps. Use the **new** plan ID from this command to apply. Omit
`--new-project` for an already loaded project. Omit `--scan` to leave the
network closed. Before scanning, verify that the C-Gate host can reach the
endpoint and that cmqttd owns the intended interface.

```sh
set -- --host 127.0.0.1 --timeout 120 commission-cni TEST 254 Local \
  --mac 02:00:00:00:00:01 --cni-bind 192.0.2.3 --new-project --scan
cbus-toolkit cgate "$@"
cbus-toolkit cgate "$@" --apply REPLACE_WITH_NETWORK_PLAN_ID
```

Apply refreshes the MAC lookup and checks device identity, settings,
destination server and steps against the reviewed plan. It creates and
saves the definition. Scanning opens the network, returns unit addresses
from NET PINGU and checks NET CLOCKS for clock and burden summaries.
The network stays open. A successful inspection does not imply a healthy
clock count. Review the report before any physical configuration.

On failure check `stage`, `completed` and the server state. A network
may already exist if loading failed after creation. Resume manually at
the first missing step. No automatic rollback, retry or unit programming
is performed.

### Manual alternative

Use the following commands instead of the combined operation, skipping
any steps already completed.

```sh
cbus-toolkit cgate --host 127.0.0.1 project new TEST
cbus-toolkit cgate --host 127.0.0.1 database network-new TEST 254 Local Cni \
  mac:02:00:00:00:00:01 --cni-bind 192.0.2.3
cbus-toolkit cgate --host 127.0.0.1 network list --project TEST
cbus-toolkit cgate --host 127.0.0.1 project save TEST
```

The CLI resolves the MAC on its own LAN before contacting C-Gate.
The [closed network definition](network-definitions.md) stores the current
IP and port. It does not track later IP changes or redirect a running
cmqttd connection. Check that the server can reach that endpoint and that
the runtime is configured for the correct CNI before opening it.

```sh
cbus-toolkit cgate --host 127.0.0.1 network open //TEST/254
cbus-toolkit cgate --host 127.0.0.1 --timeout 120 network sync-new //TEST/254
cbus-toolkit cgate --host 127.0.0.1 network tree //TEST/254 --details
cbus-toolkit cgate --host 127.0.0.1 network clocks //TEST/254
```

Review the [clock report](native-clocks.md) and the
[unit commissioning workflow](known-serial-commissioning-journey.md).
Ethernet provisioning does not assign unit addresses or enable a burden.
For direct [PCI inventory](pci-full-inventory.md) and
[physical addressing](physical-addressing.md), first release the CNI from
the server and confirm model support.

## CNI2 maintenance

**Experimental, simulator tested only.** Use a spare CNI on an isolated LAN
with stable power. Save the settings and arrange a vendor recovery path
before changing anything. Close all clients. Both operations require a
provisioned device on the local subnet. They discover the MAC, verify the
source address and refuse active or ambiguous devices. Each command without
`--apply` prints a plan without sending a maintenance request. Recheck the
serial, variant and firmware against the device before applying.

### Set or change a site password

```sh
set -- --bind 192.0.2.3 --mac 02:00:00:00:00:01
cbus-toolkit interface password-cni "$@"
cbus-toolkit interface password-cni "$@" --apply REPLACE_WITH_PASSWORD_PLAN_ID
```

Enter the current authorised credential, then the new password twice. Use
an explicit empty first line only if the current password is blank. With
`--password-stdin`, provide those three lines from a secret provider.
The new password must be nonempty and fit the encrypted operand (at most
243 printable ASCII bytes). Device-specific restrictions may be narrower.
The plan identifies the operation and device. It contains no password or
password hash. Store the new value securely before applying. Other clients
and site password stores are not updated automatically.

The CLI sends one encrypted CCP command 3 to the selected MAC and checks
the encrypted acknowledgement. Acknowledgement does not confirm persistence
across a restart. If the response is missing, do not assume either password
is active. Check the device in IP Utility before taking further action.
There is no password removal, recovery or guessing facility.

### Update CNI2 firmware

Use the original CNI2 S-record image from a trusted vendor source. Compare
its SHA-256 against independently supplied release information. Record
checksums and the plan ID detect changes but cannot authenticate a release.
The CLI also needs the installed [Clipsal IP Utility 1.5.0.3](https://updates.clipsal.com/ClipsalSoftwareDownload/mainsite/cis/technical/downloads/index.html)
application executable, or its unmodified RT_RCDATA resource 2.
The installer itself is not the application executable. Python reads the
pinned loader bytes without executing the application. No vendor firmware
or loader is distributed here.

```sh
set -- --bind 192.0.2.3 --mac 02:00:00:00:00:01   --image /path/to/vendor-image.srec --loader /path/to/IPUtility.exe
cbus-toolkit interface firmware-cni "$@"
cbus-toolkit interface firmware-cni "$@" --apply REPLACE_WITH_FIRMWARE_PLAN_ID
```

Firmware application prompts for the current password or reads one line
with `--password-stdin`. The plan includes the image digest. It requires
a matching device class and variant, installed firmware at least 2.0.0
and a newer target. S-record checks cover the header, lengths, checksums,
addresses, overlaps, optional count and termination. Files are limited to
8 MiB. Updates requiring a parameter reset are refused during the handshake
before any image bytes are sent.

The [maintenance implementation](../src/cbus_toolkit/cni_maintenance.py)
requests a temporary token using encrypted CCP command 5 on UDP 20050.
The client connects from the selected adapter to TCP 20051, negotiates
protocol 1 and verifies the reported model, version and parameter format.
It transfers the original image then the pinned loader in blocks of at most
1,024 bytes, with acknowledgement checks and a five-minute transfer limit.
Keep power connected throughout transfer and restart.

A transfer receipt alone is insufficient. Success requires rediscovering
the same MAC, serial, variant and IP with the requested version. An uncertain
result includes the last stage. Do not replay, reset or power cycle during
a possible update. Allow the device to restart, inspect by MAC and use the
vendor recovery process if the version cannot be confirmed.

[Maintenance tests](../tests/test_cni_maintenance.py) use synthetic
S-records and simulated UDP and TCP peers. They do not establish compatibility
with a specific production image or prove safe physical flashing.

## Protocol and validation

The [implementation](../src/cbus_toolkit/cni_config.py) sends a CCP
read query with header `cb 80 00 00`, four sequence bytes and parameter
reads. Replies start with `cb 81 00 00` and carry the peer's sequence.
Each read result contains opcode 81 hex, parameter, status, length and
value. Both directions use CRC-CCITT seeded with 0xfa50 over the body
including the checksum instruction. The reviewed plan binds the route,
observed configuration, identity and target while excluding the transient
sequence. Apply uses the latest peer sequence, a MAC match and an encrypted
operand containing only changed parameters (7–9, 11, 14, 17–28 and 31–33). The plan ID
is a consistency check. Device authorisation uses the site password.

[Tests](../tests/test_cni_config.py) exercise packet parsing, loopback UDP,
plan changes, identity conflicts, lost replies and the C-Gate handoff.
The simulated CLI uses Python. Set CBUS_CNI_CODEC to compare it against the Java reference.
Before production use, verify a spare device from factory state, confirm
its settings after a power cycle and check a real C-Gate network open.
