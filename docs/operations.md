# Docker operations and recovery

This runbook covers the [Compose service](../docker-compose.yml) used on the Mac mini. Run commands on the Docker host from the deployment repository root. Use the original Docker context, Compose project name, override files and working directory. A different project name can select an empty volume.

## Deployment record

The Mac mini was checked at [`bec18168`](https://github.com/mitchell-johnson/cbus/commit/bec18168ab1dea7a980d571749a9a5ec9e6caa91) from `codex/toolkit-parity-fixes`. Its previous image was `02e195b2`. The update passed the greeting, capability, DEBUG help and 45-row APIVER checks. CNI and MQTT connections returned and the state file matched the stopped backup. This record describes that deployment only. Verify the image before every change. The host checkout can be on an older revision.

| Resource | Checked layout |
| --- | --- |
| Service and container | `cbus`, image `cmqttd:latest`, restart policy `always` |
| C-Gate | `127.0.0.1:20023` for commands, `127.0.0.1:20024` for the default event server |
| Private inputs | `/etc/cmqttd/project.cbz` and `/etc/cmqttd/unitspec` |
| Durable state | Compose volume `cmqttd_data`, resolved as `cbus_cmqttd_data`, mounted at `/var/lib/cmqttd` |
| Rollback tag for that update | `cmqttd:rollback-02e195b-before-bec18168` |

## Inspect before changing anything

```sh
docker context show
docker compose config --services
docker compose ps cbus
docker port cbus
docker inspect -f '{{.Image}} {{index .Config.Labels "org.opencontainers.image.revision"}} {{.RestartCount}}' cbus
docker inspect -f '{{range .Mounts}}{{.Name}} {{.Destination}}{{println}}{{end}}' cbus
docker compose config --hash cbus
docker inspect -f '{{index .Config.Labels "com.docker.compose.config-hash"}}' cbus
```

Investigate any unexpected Compose hash, port or mount changes. Unfiltered environment, inspection and log output can contain site data. See [configuration](configuration.md) for TLS, login material and serial mappings. Use the [isolated rehearsal](deployment-rehearsal.md) to exercise rollback first.

For remote inspection set `CBUS_SSH_HOST` to an authorized SSH alias. Leave the tunnel running and use local port 21023. This preserves the loopback-only bindings.

```sh
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:21023:127.0.0.1:20023 "$CBUS_SSH_HOST"
```

## Build without interrupting service

Use a clean checkout of the reviewed revision. Verify HEAD, ignored runtime inputs and untracked changes before building. Keep the following steps in the same shell. These examples assume the Compose image name is `cmqttd`.

```sh
set -eu
umask 077
git status --short
rev=$(git rev-parse HEAD)
candidate="cmqttd:$rev-candidate"
previous=$(docker inspect -f '{{.Image}}' cbus)
rollback="cmqttd:rollback-$(date -u +%Y%m%dT%H%M%SZ)"
docker tag "$previous" "$rollback"
printf 'Previous image %s, rollback tag %s\n' "$previous" "$rollback"
docker build --build-arg CMQTTD_REVISION="$rev" -t "$candidate" .
test "$(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$candidate")" = "$rev"
docker run --rm --network none "$candidate" sh -ec 'sh -n /entrypoint-cmqttd.sh; cmqttd --help >/dev/null'
```

For an image built with both private inputs the following hashes should agree unless a project change is intentional. For runtime mounts verify the mounted inputs instead. Keep site-specific images private.

```sh
check_inputs='set -e; cd /etc/cmqttd; test -s project.cbz; test -d unitspec; find project.cbz unitspec -type f -exec sha256sum {} \; | sort | sha256sum'
docker exec cbus sh -c "$check_inputs"
docker run --rm --network none "$candidate" sh -c "$check_inputs"
```

## Back up and switch

Wait until programming, deployments, serial-address changes and database saves are idle. Broker and PCI connections briefly drop. Stop on a failed check. If the old container has only been stopped, `docker compose start cbus` starts it again.

```sh
backup=$(mktemp -d "$HOME/.cbus-backup.XXXXXX")
printf '%s\n' "$rollback" > "$backup/rollback-tag"
printf 'Backup directory %s\n' "$backup"
docker compose stop -t 25 cbus
docker cp cbus:/var/lib/cmqttd/. "$backup/data"
python3 -c 'import json,sys; json.load(open(sys.argv[1], "rb"))' "$backup/data/cgate.json"
docker tag "$candidate" cmqttd:latest
docker compose up -d --no-build --pull never --no-deps --force-recreate cbus
```

The named volume remains attached to the service. Copying the entire directory preserves adjacent journals. Protect `.env`, private mounts and the project separately. Avoid `docker compose down -v` and volume pruning. Never run two bridges against the same CNI or writable state.

## Verify the result

Repeat the inspection commands. Expect the intended revision, the same volume and a stable restart count. On the host with a plain command listener, this probe reads only metadata. Use port 21023 through the tunnel. For TLS use a client with the trusted CA and any required client certificate.

```sh
python3 - <<'PY'
import json
import socket

with socket.create_connection(("127.0.0.1", 20023), timeout=5) as sock:
    stream = sock.makefile("rb")
    assert stream.readline().startswith(b"201 ")
    for tag, command in enumerate(("CMQTT CAPABILITIES", "HELP DEBUG", "APIVER")):
        prefix = f"[{tag}] ".encode()
        sock.sendall(prefix + command.encode() + b"\r\n")
        rows = []
        while True:
            line = stream.readline(1024 * 1024)
            assert line, "closed before final reply"
            if not line.startswith(prefix):
                continue
            row = line[len(prefix):].rstrip(b"\r\n")
            assert row[:3].isdigit() and row[3:4] in (b"-", b" ")
            rows.append(row[4:])
            if row[3:4] == b" ":
                break
        print(command, int(row[:3]), len(rows))
        assert int(row[:3]) == (200, 101, 138)[tag]
        if tag == 0:
            print("Profile", json.loads(rows[0])["apiver_profile"])
        if tag == 2:
            assert len(rows) == 45
PY
```

Check retained bridge availability and listen for fresh normal traffic. Verify established CNI and MQTT connections and review local logs. On an idle system compare the state file hash to the backup. Legitimate changes after startup can change that hash. Listener readiness alone does not prove physical control. No live switching, programming or reset is needed for these checks.

## Roll back

If the previous image supports the current state format, preserve the candidate state and switch back. Use the recorded backup directory and rollback tag from the same change.

```sh
docker image inspect "$rollback" --format '{{.Id}}'
docker compose stop -t 25 cbus
docker cp cbus:/var/lib/cmqttd/. "$backup/after-candidate"
docker tag "$rollback" cmqttd:latest
docker compose up -d --no-build --pull never --no-deps --force-recreate cbus
```

Recheck the old revision and the features it supports. If a migration prevents downgrade, preserve both snapshots and rehearse recovery on a separate volume before restoring an approved checkpoint. State restoration can discard later edits. Neither an image rollback nor a file restore reverses hardware writes. Resolve uncertain operations using journals and fresh device evidence.

## Troubleshooting

| Symptom | First checks |
| --- | --- |
| Container runs but 20023 is closed | Check project input, bind setting, TLS pair, published ports and startup errors |
| 20023 works but 20024 does not | Inspect event mode, saved port, peer admission and TLS loopback restriction |
| 420 or 421 | Check peer ACCESS rules, role, programming token and live write setting |
| No discovery | Check MQTT TLS and authentication, ACLs, discovery prefix, network selection and bridge availability |
| Receipt arrives but state looks stale | Compare delivery with readback queue status and fresh level reports. Check competing controllers |
| CNI disconnect loop | Look for a second PCI client, wrong endpoint, network outage or exhausted reconnect policy |
| Restart after CONFIRM | Exit 126 requests supervisor restart. With `restart: always` a clean exit can also restart. Use Compose stop for maintenance |
| State appears empty | Verify the project, volume, mount, path and revision before making changes |

## Monitoring CNI latency

See [CNI OpenTelemetry deployment and weekly report](../deploy/cni-otel/README.md) for the optional Collector and Tempo stack.
