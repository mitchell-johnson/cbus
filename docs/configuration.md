# cmqttd configuration

## Required connections

`cmqttd` requires an MQTT broker address and exactly one C-Bus endpoint.

For a TCP CNI:

```sh
cmqttd --broker-address mqtt.local --tcp 192.168.1.10:10001
```

For a serial bridge:

```sh
cmqttd --broker-address mqtt.local --esp32-serial /dev/ttyUSB0
```

TLS is enabled unless `--broker-disable-tls` is set. With the default port value `0`, the bridge selects port 8883 for TLS and 1883 for plain MQTT.

## Authentication and TLS

`--broker-auth FILE` expects the username on line one and password on line two. `--broker-ca` accepts a PEM file or a directory of PEM files. If it is omitted, the system trust store is used. Client-certificate authentication requires both `--broker-client-cert` and `--broker-client-key`.

## Labels and network selection

Use `--project-file project.cbz` or a bare project XML file for human-readable labels. Use `--cbus-network "Main Network"` when the project contains multiple networks. Without a project file, address-derived labels are used.

## Time and status

`--timesync SECONDS` controls periodic time synchronization; zero disables it. `--no-clock` disables replies to C-Bus clock requests. `--status-resync SECONDS` controls periodic status sweeps; zero disables them.

## Docker

Copy `.env.example` to `.env` and set at least `MQTT_SERVER` plus `CNI_ADDR` or `SERIAL_PORT`. `docker compose up --build` uses a private bridge network, with outbound access to the configured CNI and broker. C-Gate command port 20023 and default event port 20024 are published on the host's `127.0.0.1` only. Use reachable LAN addresses for the broker and CNI; container localhost is not the host's localhost.

Release builds should record the exact tested Git commit in the image:

```sh
docker build \
  --build-arg CMQTTD_REVISION="$(git rev-parse HEAD)" \
  --tag "cmqttd:$(git rev-parse --short=8 HEAD)" \
  --tag cmqttd:latest .
docker image inspect cmqttd:latest \
  --format '{{index .Config.Labels "org.opencontainers.image.revision"}}'
```

Build from a clean checkout of that commit. Site project archives and decoded
unit specifications belong only in the ignored `cmqttd_config/` build context
for that local image and must be removed from any temporary clean worktree
after the build.

### Build inputs and runtime mounts

The [Docker build filter](../.dockerignore) admits `cmqttd_config/project.cbz`,
`cmqttd_config/unitspec/` and the directory README. The [Dockerfile](../Dockerfile)
copies those inputs to `/etc/cmqttd`. Rebuild after changing a copied file.
Keep images and build caches containing site data private. A runtime mount
can replace an individual path without rebuilding.

Mount credentials read-only. The following optional `compose.override.yaml`
fragment assumes each source exists. Include only the entries needed by your
broker or listener. Use `docker compose -f docker-compose.yml -f compose.override.yaml`
consistently if using these filenames. Preserve the existing state volume.
Mounting a directory over all of `/etc/cmqttd` hides the built-in project and specs.

```yaml
services:
  cbus:
    volumes:
      - ./cmqttd_config/auth:/etc/cmqttd/auth:ro
      - ./cmqttd_config/certificates:/etc/cmqttd/certificates:ro
      - ./cmqttd_config/client.pem:/etc/cmqttd/client.pem:ro
      - ./cmqttd_config/client.key:/etc/cmqttd/client.key:ro
      - ./cmqttd_config/cgate-auth:/etc/cmqttd/cgate-auth:ro
      - ./cmqttd_config/cgate-server.pem:/etc/cmqttd/cgate-server.pem:ro
      - ./cmqttd_config/cgate-server.key:/etc/cmqttd/cgate-server.key:ro
      - ./cmqttd_config/cgate-client-ca.pem:/etc/cmqttd/cgate-client-ca.pem:ro
```

### Entrypoint settings

| Variable | Meaning when using the supplied entrypoint |
| --- | --- |
| `MQTT_SERVER`, `MQTT_PORT` | Broker host and optional port. Omit the port to select it by TLS mode |
| `MQTT_USE_TLS` | Defaults to 1. The example environment explicitly selects plaintext on 1883. For TLS change both settings or omit the port |
| `CNI_ADDR`, `SERIAL_PORT` | TCP host and port, or a serial path inside the container. Set only one. Serial takes precedence and requires a device mapping supported by the Docker host |
| `CMQTTD_CBUS_NETWORK` | Network display name. For multiple words supply a single environment value |
| `CBUS_TIMESYNC`, `CBUS_STATUS_RESYNC` | Seconds, each defaults to 300. Zero disables the corresponding periodic task |
| `CBUS_CLOCK` | 1 responds to clock requests, 0 disables responses |
| `CMQTTD_VERBOSITY`, `TZ` | Log verbosity and container time zone |
| `CMQTTD_CGATE_BIND` | Compose defaults to `0.0.0.0:20023` inside the container. Set `off` for MQTT only |
| `CMQTTD_CGATE_STATE` | Compose sets `/var/lib/cmqttd/cgate.json`. Keep the enclosing directory persistent |

See the [entrypoint](../entrypoint-cmqttd.sh) and [Docker update procedure](operations.md).
For serial deployments, setting the path alone cannot pass a host device into a
container. The supplied Compose file has no `devices` entry. Verify device
access on your Docker platform or use a reachable CNI.

The daemon runs as PID 1 so Docker stop signals reach it directly.

When `CMQTTD_CGATE_BIND` enables the embedded C-Gate listener, the container
also recognizes these mounted files:

| Purpose | Default container path | Override variable |
|---|---|---|
| Server certificate chain | `/etc/cmqttd/cgate-server.pem` | `CMQTTD_CGATE_TLS_CERT_PATH` |
| Server private key | `/etc/cmqttd/cgate-server.key` | `CMQTTD_CGATE_TLS_KEY_PATH` |
| Client CA bundle | `/etc/cmqttd/cgate-client-ca.pem` | `CMQTTD_CGATE_TLS_CLIENT_CA_PATH` |
| High-entropy LOGIN token | `/etc/cmqttd/cgate-auth` | `CMQTTD_CGATE_AUTH_PATH` |

The certificate and key must appear together. Mounting the client CA makes a
valid client certificate mandatory. A client CA without the server pair stops
startup, as does a half-configured server pair. The entrypoint passes only file
paths; it never copies credential contents into the process arguments.

## Embedded C-Gate service

`--cgate-bind ADDRESS:PORT` enables the command service and requires a project
file. `--cgate-state FILE` selects its persistent database; the default is
`cmqttd-data/cgate.json`. `--cgate-unitspec DIR` supplies optional private decoded
vendor schemas for PP INFO/defaults and physical PP LOAD. The container entrypoint
passes `/etc/cmqttd/unitspec` automatically when that directory exists. Compose enables the service when a project is present, using
`CMQTTD_CGATE_BIND=0.0.0.0:20023` inside the container and loopback-only host
ports 20023 (command) and 20024 (default event server). A saved nondefault
`CONFIG event-port` needs a corresponding Compose port mapping; socket mode
instead connects to its configured sink. The event server applies
`accept-connections-from`; enabling command TLS restricts the plaintext event
server to container loopback, making the default Compose event mapping
unreachable. Set `CMQTTD_CGATE_BIND=off` for MQTT
only. State lives in the named
`cmqttd_data` volume; do not delete that volume when recreating containers.
The embedded C-Gate CONFIG catalogue/snapshots, FILE virtual filesystem, and
ACCESS rows/snapshots also live in this atomic state file. FILE paths are
relative virtual paths and ACCESS SAVE/LOAD names are repository identities;
neither addresses files elsewhere in the container or host. ACCESS user
credentials are stored only as digests and LIST returns `<redacted>` rather
than the native daemon's plaintext password. New or pre-ACCESS repositories
receive a loopback Clipsal bootstrap row and admit existing Docker/NAT clients
at Clipsal until an operator adds, deletes, or loads interface/remote policy.
After that explicit transition, unmatched non-loopback peers receive 421. If
`--cgate-auth-file` is configured, an unmatched peer instead gets a restricted
LOGIN/LOGOUT session in which LOGIN can unlock the connection with the high-entropy
recovery token. ACCESS ADD/DELETE/LOAD/SAVE then require that token or a
Clipsal/Max ACCESS-user LOGIN.

See [C-Gate service and replacement status](cmqttd-cgate.md) for the actual
hardware operations, live eDLT label command, tests, and outstanding workflows.
