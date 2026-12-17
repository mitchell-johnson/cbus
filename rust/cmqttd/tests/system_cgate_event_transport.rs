//! The real daemon keeps MQTT/PCI alive while the native CONFIG event
//! transport switches between a read-only server and an outbound socket.

mod util;

use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use util::*;

async fn command(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    tag: &str,
    body: &str,
) -> String {
    writer
        .write_all(format!("[{tag}] {body}\r\n").as_bytes())
        .await
        .unwrap();
    let mut reply = String::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert!(line.starts_with(&format!("[{tag}] ")), "{line:?}");
        reply.push_str(&line);
        if line.as_bytes().get(tag.len() + 6) == Some(&b' ') {
            return reply;
        }
    }
}

async fn command_session(
    sys: &System,
) -> (
    BufReader<tokio::net::tcp::OwnedReadHalf>,
    tokio::net::tcp::OwnedWriteHalf,
) {
    require(STARTUP, "C-Gate command listener", || {
        sys.daemon.stderr().contains("C-Gate service listening on ")
    })
    .await;
    let address = sys
        .daemon
        .stderr()
        .lines()
        .find_map(|line| line.split_once("C-Gate service listening on "))
        .map(|(_, address)| address.trim().to_string())
        .unwrap();
    let stream = TcpStream::connect(address).await.unwrap();
    let (reader, writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let mut greeting = String::new();
    reader.read_line(&mut greeting).await.unwrap();
    assert_eq!(greeting, "201 cmqttd C-Gate service ready\r\n");
    (reader, writer)
}

async fn next_event(reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>) -> String {
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
        .await
        .expect("event stream stalled")
        .unwrap();
    assert!(line.ends_with("\r\n"), "{line:?}");
    assert!(!line.starts_with("#e#"), "{line:?}");
    line
}

fn options(state: &std::path::Path) -> Options {
    Options {
        extra: vec![
            "--cgate-bind".into(),
            "127.0.0.1:0".into(),
            "--cgate-state".into(),
            state.to_string_lossy().into_owned(),
        ],
        ..Default::default()
    }
}

#[tokio::test]
async fn level_nine_event_server_omits_unknown_command_entry_but_keeps_response() {
    let native: serde_json::Value = serde_json::from_str(include_str!(
        "../../testdata/fixtures/native_cgate_event_catalogue.json"
    ))
    .unwrap();
    let exchanges = native["cases"]["9"]["exchanges"].as_array().unwrap();
    let known = exchanges.iter().find(|row| row["tag"] == "known").unwrap();
    let unknown = exchanges
        .iter()
        .find(|row| row["tag"] == "unknown")
        .unwrap();
    let native_accepted = native["cases"]["9"]["accepted_event_rows"]
        .as_array()
        .unwrap();
    assert_eq!(
        native_accepted
            .iter()
            .map(|row| row.as_str().unwrap().split_whitespace().nth(1).unwrap())
            .collect::<Vec<_>>(),
        ["999", "803", "899", "766"]
    );
    assert_eq!(known["reply"][0], "[known] 400 Syntax Error.");
    assert_eq!(unknown["reply"][0], "[unknown] 400 Syntax Error.");
    assert!(known["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row.as_str().unwrap().contains(" 761 ")));
    assert!(!unknown["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row.as_str().unwrap().contains(" 761 ")));

    let state = cbus_test_support::proc::temp_path("cgate-event-catalogue.json");
    let first = start_with(options(&state)).await;
    wait_started(&first).await;
    let (mut reader, mut writer) = command_session(&first).await;
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "level",
            "CONFIG SET global-event-level 9"
        )
        .await,
        "[level] 200 OK.\r\n"
    );
    drop((reader, writer, first));

    let second = start_with(options(&state)).await;
    wait_started(&second).await;
    require(STARTUP, "C-Gate event listener", || {
        second
            .daemon
            .stderr()
            .contains("C-Gate event service listening on ")
    })
    .await;
    let event_address = second
        .daemon
        .stderr()
        .lines()
        .find_map(|line| line.split_once("C-Gate event service listening on "))
        .map(|(_, address)| address.trim().to_string())
        .unwrap();
    let event = TcpStream::connect(&event_address).await.unwrap();
    let (event_reader, event_writer) = event.into_split();
    let mut event_reader = BufReader::new(event_reader);
    let (mut reader, mut writer) = command_session(&second).await;
    for expected in native_accepted {
        let expected = expected.as_str().unwrap().split_once(' ').unwrap().1;
        let observed = next_event(&mut event_reader).await;
        let observed = observed.trim_end().split_once(' ').unwrap().1;
        if expected.starts_with("803 ") {
            // Only the allocated client port is volatile on this loopback case.
            let (expected, _) = expected.rsplit_once(" from port: ").unwrap();
            let (observed, port) = observed.rsplit_once(" from port: ").unwrap();
            assert_eq!(observed, expected);
            port.parse::<u16>().unwrap();
        } else if expected.starts_with("766 ") {
            // Keep cmqttd's product identity while pinning the native envelope.
            assert_eq!(
                observed,
                expected.replace(
                    native["cases"]["9"]["greeting"].as_str().unwrap(),
                    "201 cmqttd C-Gate service ready"
                )
            );
        } else {
            assert_eq!(observed, expected);
        }
    }
    let noop = exchanges
        .iter()
        .find(|row| row["command"] == "NOOP")
        .unwrap();
    assert_eq!(
        command(&mut reader, &mut writer, "noop", "NOOP").await,
        format!("{}\r\n", noop["reply"][0].as_str().unwrap())
    );
    for expected in noop["events"].as_array().unwrap() {
        let native_payload = expected.as_str().unwrap().split_once(' ').unwrap().1;
        assert!(next_event(&mut event_reader)
            .await
            .ends_with(&format!(" {native_payload}\r\n")));
    }

    assert_eq!(
        command(&mut reader, &mut writer, "known", "CONFIG BOGUS").await,
        "[known] 400 Syntax Error.\r\n"
    );
    assert!(next_event(&mut event_reader)
        .await
        .ends_with(" 761 cmd3 - Command: [known] CONFIG BOGUS\r\n"));
    assert!(next_event(&mut event_reader)
        .await
        .ends_with(" 766 cmd3 - Response: [known] 400 Syntax Error.\r\n"));

    assert_eq!(
        command(&mut reader, &mut writer, "unknown", "UNKNOWN_CMD").await,
        "[unknown] 400 Syntax Error.\r\n"
    );
    assert!(next_event(&mut event_reader)
        .await
        .ends_with(" 766 cmd3 - Response: [unknown] 400 Syntax Error.\r\n"));
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "read",
            "CONFIG GET global-event-level"
        )
        .await,
        "[read] 303 global-event-level=9\r\n"
    );
    assert!(next_event(&mut event_reader)
        .await
        .ends_with(" 761 cmd3 - Command: [read] CONFIG GET global-event-level\r\n"));
    assert!(next_event(&mut event_reader)
        .await
        .ends_with(" 766 cmd3 - Response: [read] 303 global-event-level=9\r\n"));
    assert!(second.broker.has_subscription("homeassistant/light/+/set"));
    drop((event_reader, event_writer, reader, writer, second));
    std::fs::remove_file(state).unwrap();
}

#[tokio::test]
async fn tls_command_listener_keeps_plaintext_event_server_on_loopback() {
    let state = cbus_test_support::proc::temp_path("cgate-event-tls-boundary.json");
    let cert = testdata_dir().join("fixtures/cgate-tls-test-cert.pem");
    let key = testdata_dir().join("fixtures/cgate-tls-test-key.pem");
    let sys = start_with(Options {
        extra: vec![
            "--cgate-bind".into(),
            "0.0.0.0:0".into(),
            "--cgate-state".into(),
            state.to_string_lossy().into_owned(),
            "--cgate-tls-cert".into(),
            cert.to_string_lossy().into_owned(),
            "--cgate-tls-key".into(),
            key.to_string_lossy().into_owned(),
            "--cgate-tls-client-ca".into(),
            cert.to_string_lossy().into_owned(),
        ],
        ..Default::default()
    })
    .await;
    wait_started(&sys).await;
    require(STARTUP, "C-Gate TLS event listener", || {
        sys.daemon
            .stderr()
            .contains("C-Gate event service listening on ")
    })
    .await;
    let stderr = sys.daemon.stderr();
    assert!(stderr
        .contains("C-Gate event server restricted to loopback because command TLS is enabled"));
    assert!(stderr.contains("C-Gate event service listening on 127.0.0.1:"));
    assert!(sys.broker.has_subscription("homeassistant/light/+/set"));
    drop(sys);
    std::fs::remove_file(state).unwrap();
}

#[tokio::test]
async fn config_event_server_and_outbound_socket_stream_without_interrupting_mqtt() {
    let native: serde_json::Value = serde_json::from_str(include_str!(
        "../../testdata/fixtures/native_cgate_config_event_transport.json"
    ))
    .unwrap();
    assert_eq!(native["oracle"]["physical_endpoint"], false);
    assert_eq!(
        native["server"]["5"]["same_process_config"]["old_event_port_still_accepts"],
        true
    );
    assert_eq!(
        native["server"]["5"]["same_process_config"]["new_event_port_unbound"],
        true
    );
    assert_eq!(native["socket"]["sink_peer_ip"], "127.0.0.1");
    let state = cbus_test_support::proc::temp_path("cgate-event-transport.json");
    let first = start_with(options(&state)).await;
    wait_started(&first).await;
    require(STARTUP, "C-Gate event listener", || {
        first
            .daemon
            .stderr()
            .contains("C-Gate event service listening on ")
    })
    .await;
    let event_address = first
        .daemon
        .stderr()
        .lines()
        .find_map(|line| line.split_once("C-Gate event service listening on "))
        .map(|(_, address)| address.trim().to_string())
        .unwrap();
    let event_stream = TcpStream::connect(&event_address).await.unwrap();
    let (event_reader, event_writer) = event_stream.into_split();
    let mut event_reader = BufReader::new(event_reader);
    let mut blank = String::new();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            event_reader.read_line(&mut blank)
        )
        .await
        .is_err(),
        "unexpected initial event: {blank:?}; daemon: {}",
        first.daemon.stderr()
    );

    let (mut reader, mut writer) = command_session(&first).await;
    let opened = next_event(&mut event_reader).await;
    assert!(opened.contains(" 803 cmd3 - Host:/127.0.0.1 opened command interface from port: "));
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "b",
            "BROADCAST_EVENT SP class server"
        )
        .await,
        "[b] 200 OK.\r\n"
    );
    let broadcast = next_event(&mut event_reader).await;
    assert!(broadcast.ends_with(" 703 cmd3 - broadcast_event SP class server\r\n"));

    // The original event port can still admit a peer denied by the command
    // allowlist. cmqttd deliberately closes that disclosure path while the
    // already-admitted command and event sessions continue to work.
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "deny",
            "CONFIG SET accept-connections-from 192.0.2.55"
        )
        .await,
        "[deny] 200 OK.\r\n"
    );
    let denied = TcpStream::connect(&event_address).await.unwrap();
    let (denied_reader, denied_writer) = denied.into_split();
    let mut denied_reader = BufReader::new(denied_reader);
    let mut denied_line = String::new();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(150),
            denied_reader.read_line(&mut denied_line)
        )
        .await
        .is_err(),
        "denied event peer received {denied_line:?}"
    );
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "while-denied",
            "BROADCAST_EVENT SP class existing-event-session"
        )
        .await,
        "[while-denied] 200 OK.\r\n"
    );
    assert!(next_event(&mut event_reader)
        .await
        .ends_with(" 703 cmd3 - broadcast_event SP class existing-event-session\r\n"));
    assert!(
        tokio::time::timeout(
            Duration::from_millis(150),
            denied_reader.read_line(&mut denied_line)
        )
        .await
        .is_err(),
        "denied event peer received {denied_line:?}"
    );
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "allow",
            "CONFIG SET accept-connections-from all"
        )
        .await,
        "[allow] 200 OK.\r\n"
    );
    drop((denied_reader, denied_writer));

    let sink = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sink_port = sink.local_addr().unwrap().port();
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "mode",
            "CONFIG SET event-mode socket"
        )
        .await,
        "[mode] 200 OK.\r\n"
    );
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "host",
            "CONFIG SET event-host 127.0.0.1"
        )
        .await,
        "[host] 200 OK.\r\n"
    );
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "port",
            &format!("CONFIG SET event-port {sink_port}")
        )
        .await,
        "[port] 200 OK.\r\n"
    );
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "still",
            "BROADCAST_EVENT SP class still-server"
        )
        .await,
        "[still] 200 OK.\r\n"
    );
    let still_server = next_event(&mut event_reader).await;
    assert!(still_server.ends_with(" 703 cmd3 - broadcast_event SP class still-server\r\n"));
    assert!(first.broker.has_subscription("homeassistant/light/+/set"));
    drop((event_reader, event_writer, reader, writer, first));

    let second = start_with(options(&state)).await;
    wait_started(&second).await;
    let (stream, _) = tokio::time::timeout(STARTUP, sink.accept())
        .await
        .expect("cmqttd did not connect to configured event socket")
        .unwrap();
    let (event_reader, event_writer) = stream.into_split();
    let mut event_reader = BufReader::new(event_reader);
    let startup = next_event(&mut event_reader).await;
    assert!(startup.ends_with(" 800 cgate - C-Gate started.\r\n"));
    let (mut reader, mut writer) = command_session(&second).await;
    let opened = next_event(&mut event_reader).await;
    assert!(opened.contains(" 803 cmd3 - Host:/127.0.0.1 opened command interface from port: "));
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "b",
            "BROADCAST_EVENT SP class socket"
        )
        .await,
        "[b] 200 OK.\r\n"
    );
    let broadcast = next_event(&mut event_reader).await;
    assert!(broadcast.ends_with(" 703 cmd3 - broadcast_event SP class socket\r\n"));
    assert!(second.broker.has_subscription("homeassistant/light/+/set"));

    // cmqttd intentionally restores an outbound event connection after a
    // sink disconnect. The retained original C-Gate probe saw no reconnect
    // within sixty seconds; this availability extension never replays rows.
    drop((event_reader, event_writer));
    let (reconnected, _) = tokio::time::timeout(Duration::from_secs(8), sink.accept())
        .await
        .expect("cmqttd did not retry its event socket")
        .unwrap();
    let (reconnected_reader, reconnected_writer) = reconnected.into_split();
    let mut reconnected_reader = BufReader::new(reconnected_reader);
    let mut replay = String::new();
    assert!(
        tokio::time::timeout(
            Duration::from_millis(150),
            reconnected_reader.read_line(&mut replay)
        )
        .await
        .is_err(),
        "event socket replayed {replay:?}"
    );
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "after-reconnect",
            "BROADCAST_EVENT SP class socket-recovered"
        )
        .await,
        "[after-reconnect] 200 OK.\r\n"
    );
    assert!(next_event(&mut reconnected_reader)
        .await
        .ends_with(" 703 cmd3 - broadcast_event SP class socket-recovered\r\n"));
    assert!(second.broker.has_subscription("homeassistant/light/+/set"));
    drop((
        reconnected_reader,
        reconnected_writer,
        reader,
        writer,
        second,
        sink,
    ));
    std::fs::remove_file(state).unwrap();
}

// Startup load-change-port and config-change-port defaults bind ephemeral
// loopback ports when --cgate-bind uses port 0, as this test exercises.
#[tokio::test]
async fn load_and_config_change_ports_stream_native_rows() {
    let state = cbus_test_support::proc::temp_path("cgate-change-ports.json");
    let sys = start_with(options(&state)).await;
    wait_started(&sys).await;
    require(STARTUP, "C-Gate load change listener", || {
        sys.daemon
            .stderr()
            .contains("C-Gate load change service listening on ")
    })
    .await;
    require(STARTUP, "C-Gate config change listener", || {
        sys.daemon
            .stderr()
            .contains("C-Gate config change service listening on ")
    })
    .await;
    let address_of = |prefix: &str| {
        sys.daemon
            .stderr()
            .lines()
            .find_map(|line| line.split_once(prefix))
            .map(|(_, address)| address.trim().to_string())
            .unwrap()
    };
    let load_address = address_of("C-Gate load change service listening on ");
    let config_address = address_of("C-Gate config change service listening on ");

    let load_stream = TcpStream::connect(&load_address).await.unwrap();
    let config_stream = TcpStream::connect(&config_address).await.unwrap();
    let mut load_reader = BufReader::new(load_stream);
    let mut config_reader = BufReader::new(config_stream);
    let (mut reader, mut writer) = command_session(&sys).await;

    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "bcast",
            "BROADCAST_EVENT SP class change-port"
        )
        .await,
        "[bcast] 200 OK.\r\n"
    );
    let mut load_row = String::new();
    tokio::time::timeout(Duration::from_secs(5), load_reader.read_line(&mut load_row))
        .await
        .expect("load-change row stalled")
        .unwrap();
    assert_eq!(load_row, "broadcast_event SP class change-port\r\n");

    assert_eq!(
        command(&mut reader, &mut writer, "close", "NET CLOSE //HARNESS/254").await,
        "[close] 200 OK: //HARNESS/254\r\n"
    );
    let mut closed_state = String::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        config_reader.read_line(&mut closed_state),
    )
    .await
    .expect("config-change state row stalled")
    .unwrap();
    assert!(
        closed_state.starts_with("//HARNESS/254 #State=closed"),
        "{closed_state:?}"
    );
    let mut closed_interface = String::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        config_reader.read_line(&mut closed_interface),
    )
    .await
    .expect("config-change interface row stalled")
    .unwrap();
    assert!(
        closed_interface.starts_with("//HARNESS/254 #InterfaceState=closed"),
        "{closed_interface:?}"
    );

    let open_reply = command(&mut reader, &mut writer, "open", "NET OPEN //HARNESS/254").await;
    assert!(
        open_reply.ends_with("[open] 200 OK: //HARNESS/254\r\n"),
        "{open_reply:?}"
    );
    let mut open_state = String::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        config_reader.read_line(&mut open_state),
    )
    .await
    .expect("config-change open row stalled")
    .unwrap();
    assert!(
        open_state.starts_with("//HARNESS/254 #State=open"),
        "{open_state:?}"
    );
    let mut open_interface = String::new();
    tokio::time::timeout(
        Duration::from_secs(5),
        config_reader.read_line(&mut open_interface),
    )
    .await
    .expect("config-change open interface row stalled")
    .unwrap();
    assert!(
        open_interface.starts_with("//HARNESS/254 #InterfaceState=open"),
        "{open_interface:?}"
    );

    drop((load_reader, config_reader, reader, writer, sys));
    std::fs::remove_file(state).unwrap();
}

#[tokio::test]
async fn state_interval_emits_native_704_events_after_restart() {
    let state = cbus_test_support::proc::temp_path("cgate-state-interval.json");
    let first = start_with(options(&state)).await;
    wait_started(&first).await;
    let (mut reader, mut writer) = command_session(&first).await;
    assert_eq!(
        command(
            &mut reader,
            &mut writer,
            "interval",
            "CONFIG SET network.state-interval 1"
        )
        .await,
        "[interval] 200 OK.\r\n"
    );
    drop((reader, writer, first));

    let second = start_with(options(&state)).await;
    wait_started(&second).await;
    require(STARTUP, "C-Gate event listener", || {
        second
            .daemon
            .stderr()
            .contains("C-Gate event service listening on ")
    })
    .await;
    let event_address = second
        .daemon
        .stderr()
        .lines()
        .find_map(|line| line.split_once("C-Gate event service listening on "))
        .map(|(_, address)| address.trim().to_string())
        .unwrap();
    let stream = TcpStream::connect(event_address).await.unwrap();
    let (event_reader, _event_writer) = stream.into_split();
    let mut event_reader = BufReader::new(event_reader);
    let mut observed = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline {
        let mut line = String::new();
        let read = tokio::time::timeout(
            Duration::from_millis(1500),
            event_reader.read_line(&mut line),
        )
        .await;
        if let Ok(Ok(count)) = read {
            if count == 0 {
                break;
            }
            if line.contains(" 704 //HARNESS/254 ") {
                observed = Some(line);
                break;
            }
        }
    }
    let line = observed.expect("periodic 704 network state event");
    assert!(!line.starts_with("#e#"), "{line:?}");
    assert!(line.contains("interfaceType=CNI"), "{line:?}");
    assert!(
        line.contains("interfaceAddress=127.0.0.1:10001"),
        "{line:?}"
    );
    assert!(line.contains("state=open"), "{line:?}");
    assert!(line.contains("interfaceState=open"), "{line:?}");
    drop((event_reader, _event_writer, second));
    std::fs::remove_file(state).unwrap();
}
