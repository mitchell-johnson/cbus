# Optional cmqttd files

The build includes only this README, `project.cbz` and `unitspec/` from this directory. Other files must be mounted at runtime. See the [read-only mount example](../docs/configuration.md#build-inputs-and-runtime-mounts) and [release procedure](../docs/operations.md). Never commit site files or push an image containing them to a public registry.

- `project.cbz`: optional C-Bus project backup used for network, application, and group labels.
- `auth` (mount): optional MQTT username on the first line and password on the second line.
- `certificates/` (mount): optional PEM CA certificates for the MQTT broker.
- `client.pem` and `client.key` (mount): optional MQTT client certificate and private key.
- `unitspec/`: optional private decoded C-Gate unit specifications for PP INFO, physical PP LOAD/SAVE and NCC identification.
- `cgate-auth`, `cgate-server.pem`, `cgate-server.key` and `cgate-client-ca.pem` (mount) configure optional command login and TLS.

Without a project file, `cmqttd` generates labels from C-Bus addresses. Without custom CA files, TLS uses the operating system trust store.
