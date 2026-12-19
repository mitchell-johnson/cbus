//! Loopback interop: real TCP framing against the `cgate-mock` binary.
//!
//! Speaks manual 4.3.1.5 over a socket like a real
//! `CGateClient`: `[tag] COMMAND`, `-` continuations, space-terminated
//! final lines, untagged `#e#` events ahead of replies, and `<< DELIMITER`
//! here-documents.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Mock {
    child: Child,
    port: u16,
}

impl Mock {
    fn spawn() -> Self {
        Self::spawn_with(&["--bind", "127.0.0.1:0"])
    }

    fn spawn_with(extra: &[&str]) -> Self {
        let bin = env!("CARGO_BIN_EXE_cgate-mock");
        let mut child = Command::new(bin)
            .args(extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cgate-mock");
        let mut first = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut first)
            .expect("read listening line");
        // `cgate-mock listening on 127.0.0.1:PORT`
        let port: u16 = first
            .trim()
            .rsplit(':')
            .next()
            .expect("port suffix")
            .parse()
            .expect("numeric port");
        // Give the listener a moment; connect retries cover the rest.
        Self { child, port }
    }

    fn connect(&self) -> Session {
        let mut last = None;
        for _ in 0..50 {
            match TcpStream::connect(("127.0.0.1", self.port)) {
                Ok(s) => {
                    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    s.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
                    return Session {
                        tag: 0,
                        reader: BufReader::new(s.try_clone().unwrap()),
                        writer: s,
                    };
                }
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("connect failed: {:?}", last);
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

struct Session {
    tag: u32,
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

struct Reply {
    status: u16,
    lines: Vec<String>,
    events: Vec<String>,
}

impl Session {
    fn greeting(&mut self) -> String {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        assert!(line.ends_with("\r\n"), "native C-Gate greeting delimiter");
        line.trim().to_string()
    }

    fn command(&mut self, body: &str) -> Reply {
        self.tag += 1;
        let tag = self.tag.to_string();
        self.writer
            .write_all(format!("[{tag}] {body}\n").as_bytes())
            .unwrap();
        self.read_reply(&tag)
    }

    fn document(&mut self, body: &str, delimiter: &str, doc: &str) -> Reply {
        self.tag += 1;
        let tag = self.tag.to_string();
        self.writer
            .write_all(format!("[{tag}] {body} << {delimiter}\n").as_bytes())
            .unwrap();
        self.writer.write_all(doc.as_bytes()).unwrap();
        self.writer
            .write_all(format!("{delimiter}\n").as_bytes())
            .unwrap();
        self.read_reply(&tag)
    }

    fn read_reply(&mut self, tag: &str) -> Reply {
        let mut lines = Vec::new();
        let mut events = Vec::new();
        let status = loop {
            let mut line = String::new();
            self.reader.read_line(&mut line).unwrap();
            let xml_declaration = line.contains(" 347-<?xml version=");
            assert_eq!(
                line.ends_with("\r\n"),
                !xml_declaration,
                "native C-Gate reply delimiter: {line:?}"
            );
            let line = line.trim_end_matches(['\r', '\n']).to_string();
            // Event shape, never tag: reuse the library matcher so the
            // timestamped and overflow forms stay covered here too.
            if cbus_cgate::is_event_line(&line) {
                events.push(line);
                continue;
            }
            let payload = line
                .strip_prefix(&format!("[{tag}] "))
                .unwrap_or_else(|| panic!("missing tag in {line:?}"));
            let code: u16 = payload[..3].parse().expect("status code");
            let sep = payload.as_bytes()[3];
            lines.push(payload.to_string());
            if sep == b' ' {
                break code;
            }
        };
        Reply {
            status,
            lines,
            events,
        }
    }

    fn read_event(&mut self) -> String {
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .expect("event must arrive before the five-second socket timeout");
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        assert!(cbus_cgate::is_event_line(&line), "not an event: {line:?}");
        line
    }

    fn assert_silent_for(&mut self, timeout: Duration) {
        self.reader
            .get_ref()
            .set_read_timeout(Some(timeout))
            .unwrap();
        let mut line = String::new();
        let error = self
            .reader
            .read_line(&mut line)
            .expect_err("unexpected asynchronous line");
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            "unexpected read failure: {error}"
        );
        self.reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
    }
}

fn assert_timestamped_broadcast(line: &str, session: u64, content: &str) {
    let body = line.strip_prefix("#e# ").unwrap();
    let (timestamp, payload) = body.split_once(" 703 ").unwrap();
    chrono::NaiveDateTime::parse_from_str(timestamp, "%Y%m%d-%H%M%S%.3f").unwrap();
    assert_eq!(payload, format!("cmd{session} - broadcast_event {content}"));
    assert_eq!(cbus_cgate::event_reporting_level(line), Some(3));
}

#[test]
fn tcp_session_id_matches_native_loopback_profile() {
    let mock = Mock::spawn();
    let mut a = mock.connect();
    assert!(a.greeting().starts_with("201 "));
    let mut b = mock.connect();
    assert!(b.greeting().starts_with("201 "));

    assert_eq!(a.command("SESSION_ID").lines, ["300 sessionID=cmd3"]);
    assert_eq!(b.command("SESSION_ID").lines, ["300 sessionID=cmd5"]);
    let a_port = a.writer.local_addr().unwrap().port();
    let b_port = b.writer.local_addr().unwrap().port();

    let check_all = |lines: &[String], tagged: bool| {
        assert_eq!(lines.len(), 3);
        let console_stamp = lines[0]
            .strip_prefix("300-sessionID=cmd1 origin=internal from=")
            .and_then(|line| line.strip_suffix(" tag=Console"))
            .expect("native internal Console row");
        chrono::NaiveDateTime::parse_from_str(console_stamp, "%Y%m%d-%H%M%S")
            .expect("console connection time");
        for (row, (session, port)) in lines[1..].iter().zip([("cmd3", a_port), ("cmd5", b_port)]) {
            let expected = if session == "cmd3" {
                format!("300-sessionID={session} origin=/127.0.0.1:{port} from=")
            } else {
                format!("300 sessionID={session} origin=/127.0.0.1:{port} from=")
            };
            let suffix = row.strip_prefix(&expected).expect("native session row");
            let timestamp = if tagged && session == "cmd3" {
                suffix
                    .strip_suffix(" tag=C-Bus Toolkit test")
                    .expect("session tag")
            } else {
                suffix
            };
            chrono::NaiveDateTime::parse_from_str(timestamp, "%Y%m%d-%H%M%S")
                .expect("connection time");
        }
    };
    check_all(&a.command("SESSION_ID ALL").lines, false);
    assert_eq!(
        a.command("SESSION_ID TAG C-Bus   Toolkit test").lines,
        ["200 OK."]
    );
    check_all(&b.command("SESSION_ID ALL").lines, true);
    assert_eq!(
        a.command("SESSION_ID TAG replacement").lines,
        ["408 Operation failed: tag name has already been set"]
    );
    assert_eq!(
        a.command("SESSION_ID TAG").lines,
        ["400 Syntax Error: tag name not supplied"]
    );
    assert_eq!(a.command("SESSION_ID bogus").lines, ["400 Syntax Error."]);
    check_all(&a.command("SESSION_ID ALL ignored-by-native").lines, true);

    drop(b);
    let mut remaining = Vec::new();
    for _ in 0..40 {
        remaining = a.command("SESSION_ID ALL").lines;
        if remaining.len() == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(remaining.len(), 2, "a closed peer must leave the listing");
    assert!(remaining[0].starts_with("300-sessionID=cmd1 origin=internal from="));
    assert!(remaining[1].starts_with("300 sessionID=cmd3 origin=/127.0.0.1:"));
}

#[test]
fn tcp_project_network_lighting_cycle() {
    let mock = Mock::spawn();
    let mut s = mock.connect();
    assert!(s.greeting().starts_with("201 "));
    assert_eq!(s.command("NOOP").status, 200);
    assert_eq!(s.command("PROJECT NEW TEST").status, 200);
    assert_eq!(
        s.command("DBCREATENET 254 Local Cni 127.0.0.1:10001")
            .status,
        301
    );
    let open = s.command("NET OPEN //TEST/254");
    assert_eq!(open.status, 200);
    // The open event arrives ahead of its own reply.
    assert!(open.events.iter().any(|e| e.contains("net 254 open")));
    let sync = s.command("NET SYNC //TEST/254");
    assert_eq!(sync.status, 200);
    assert_eq!(s.command("LIGHTING ON //TEST/254/56/1").status, 200);
    assert_eq!(
        s.command("LIGHTING RAMP //TEST/254/56/1 128 20").status,
        200
    );
    assert_eq!(s.command("TRIGGER EVENT //TEST/254/56 42").status, 200);
    assert_eq!(s.command("DBGET //TEST/254/56").status, 200);
    assert_eq!(s.command("PROJECT SAVE").status, 200);
}

#[test]
fn tcp_network_retries_zero_matches_native_reply_and_readback() {
    let mock = Mock::spawn();
    let mut session = mock.connect();
    assert!(session.greeting().starts_with("201 "));
    assert_eq!(session.command("PROJECT NEW TEST").status, 200);
    assert_eq!(
        session
            .command("DBCREATENET 254 Local Cni 127.0.0.1:10001")
            .status,
        301
    );

    let before = session.command("GET //TEST/254 Retries");
    assert_eq!(before.status, 300);
    assert_eq!(before.lines, ["300 //TEST/254: Retries=2"]);
    let set = session.command("SET //TEST/254 Retries 0");
    assert_eq!(set.status, 200);
    assert_eq!(set.lines, ["200 OK: //TEST/254"]);
    assert!(set.events.is_empty());
    let after = session.command("GET //TEST/254 Retries");
    assert_eq!(after.status, 300);
    assert_eq!(after.lines, ["300 //TEST/254: Retries=0"]);

    for rejected in [
        "SET //TEST/254 Retries 2",
        "SET //TEST/254 Retries",
        "SET /254 Retries 0",
        "SET //TEST/254 AutoUpdate no",
    ] {
        assert!(session.command(rejected).status >= 400, "{rejected}");
        assert_eq!(
            session.command("GET //TEST/254 Retries").lines,
            ["300 //TEST/254: Retries=0"],
            "{rejected} changed the accepted runtime value"
        );
    }
}

#[test]
fn tcp_comments_match_native_silent_and_tagged_behavior() {
    let mock = Mock::spawn();
    let mut session = mock.connect();
    assert!(session.greeting().starts_with("201 "));
    for comment in ["# comment\n", "// comment\n", "#no-space\n", "//no-space\n"] {
        session.writer.write_all(comment.as_bytes()).unwrap();
        session
            .reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut unexpected = String::new();
        let error = session.reader.read_line(&mut unexpected).unwrap_err();
        assert!(matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ));
        assert!(unexpected.is_empty());
        session
            .reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
    }

    session.writer.write_all(b"[hash] # tagged\n").unwrap();
    let mut line = String::new();
    session.reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim_end(), "400 Syntax Error.");

    session.writer.write_all(b"[slash] // tagged\n").unwrap();
    line.clear();
    session.reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim_end(), "[slash] 400 Syntax Error.");
}

/// Cross-connection broadcast: a subscribed reader observes another
/// session's project creation asynchronously, then stops after OFF.
#[test]
fn tcp_cross_connection_broadcast() {
    let mock = Mock::spawn();
    let mut reader = mock.connect();
    let mut writer = mock.connect();
    assert!(reader.greeting().starts_with("201 "));
    assert!(writer.greeting().starts_with("201 "));
    assert_eq!(reader.command("EVENT e8s1c1").status, 200);
    assert_eq!(writer.command("PROJECT NEW BCAST1").status, 200);
    let mut found = false;
    for _ in 0..20 {
        let poll = reader.command("NOOP");
        assert_eq!(poll.status, 200);
        if poll.events.iter().any(|e| e.contains("BCAST1")) {
            found = true;
            break;
        }
    }
    assert!(found, "subscribed reader never saw the project event");
    // After OFF the reader goes quiet.
    assert_eq!(reader.command("EVENT OFF").status, 200);
    assert_eq!(writer.command("PROJECT NEW BCAST2").status, 200);
    let mut leaked = false;
    for _ in 0..5 {
        let poll = reader.command("NOOP");
        if poll.events.iter().any(|e| e.contains("BCAST2")) {
            leaked = true;
            break;
        }
    }
    assert!(!leaked, "unsubscribed reader received broadcast events");
    // Selection isolation: the writer closing its own project must not
    // clear the reader's selection (session state, not server state).
    assert_eq!(reader.command("PROJECT NEW RPROJ").status, 200);
    assert_eq!(writer.command("PROJECT NEW WPROJ").status, 200);
    assert_eq!(writer.command("PROJECT CLOSE").status, 200);
    assert_eq!(reader.command("PROJECT SAVE").status, 200);
}

#[test]
fn tcp_broadcast_event_uses_native_703_shape_and_subscription_level() {
    let mock = Mock::spawn();
    // Connect the producer first so its native-style command session is cmd3.
    let mut producer = mock.connect();
    assert!(producer.greeting().starts_with("201 "));
    let mut subscriber = mock.connect();
    assert!(subscriber.greeting().starts_with("201 "));

    // Native 703 is a level-three event: e2 does not receive it.
    assert_eq!(subscriber.command("EVENT e2s0c0").status, 200);
    let blocked = producer.command("BROADCAST_EVENT SP class below-threshold");
    assert_eq!(blocked.status, 200);
    assert_eq!(blocked.lines, ["200 OK."]);
    assert_eq!(blocked.events.len(), 1);
    assert_timestamped_broadcast(&blocked.events[0], 3, "SP class below-threshold");
    let poll = subscriber.command("NOOP");
    assert!(poll.events.is_empty(), "level-two subscriber received 703");

    assert_eq!(subscriber.command("EVENT e3s0c0").status, 200);
    let minimal = producer.command("BROADCAST_EVENT SP");
    assert_eq!(minimal.status, 200);
    assert_eq!(minimal.lines, ["200 OK."]);
    assert_timestamped_broadcast(&minimal.events[0], 3, "SP ");
    let fanned_out = subscriber.read_event();
    assert_timestamped_broadcast(&fanned_out, 3, "SP ");

    let arbitrary = producer.command("BROADCAST_EVENT XX class payload");
    assert_eq!(arbitrary.status, 200);
    let fanned_out = subscriber.read_event();
    assert_timestamped_broadcast(&fanned_out, 3, "XX class payload");

    assert_eq!(subscriber.command("EVENT OFF").status, 200);
    assert_eq!(
        producer
            .command("BROADCAST_EVENT SP class after-off")
            .status,
        200
    );
    subscriber.assert_silent_for(Duration::from_millis(100));
}

#[test]
fn tcp_broadcast_event_matches_native_status_fanout_matrix() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../testdata/fixtures/native_cgate_event_fanout.json"
    ))
    .expect("native EVENT fanout fixture is valid JSON");
    assert_eq!(
        fixture["oracle"]["jar_sha256"],
        "3ec483945102b1355e06163e3ec964797629eb1c5aa50a525f859e5f14ced630"
    );
    assert_eq!(fixture["oracle"]["listener_ownership_verified"], true);
    assert_eq!(fixture["oracle"]["cleanup_complete"], true);

    let mock = Mock::spawn();
    let mut producer = mock.connect();
    assert!(producer.greeting().starts_with("201 "));
    let mut subscribers = Vec::new();
    for row in fixture["probe"]["status_subscriptions"]
        .as_array()
        .expect("status subscription rows")
    {
        let mut subscriber = mock.connect();
        assert!(subscriber.greeting().starts_with("201 "));
        let mode = row["mode"].as_str().expect("mode string");
        assert_eq!(
            subscriber.command(&format!("EVENT {mode}")).lines,
            ["200 OK."]
        );
        subscribers.push(subscriber);
    }

    let command = fixture["probe"]["command"]
        .as_str()
        .expect("broadcast command");
    let reply = producer.command(command);
    assert_eq!(reply.lines, [fixture["probe"]["reply"].as_str().unwrap()]);
    for (row, subscriber) in fixture["probe"]["status_subscriptions"]
        .as_array()
        .unwrap()
        .iter()
        .zip(subscribers.iter_mut())
    {
        if let Some(line) = row["status_line"].as_str() {
            assert_eq!(subscriber.read_event(), line);
        } else {
            subscriber.assert_silent_for(Duration::from_millis(100));
        }
    }
}

#[test]
fn tcp_deny_programming_posture() {
    let mock = Mock::spawn_with(&["--bind", "127.0.0.1:0", "--deny-programming"]);
    let mut s = mock.connect();
    assert!(s.greeting().starts_with("201 "));
    assert_eq!(s.command("PROJECT NEW TEST").status, 200);
    // Programming sessions stay denied; everything else still works.
    assert_eq!(s.command("PP LOCK //TEST/254").status, 420);
    assert_eq!(s.command("PROJECT LIST").status, 123);
}

#[test]
fn tcp_documents_and_oid_flow() {
    let mock = Mock::spawn();
    let mut s = mock.connect();
    assert!(s.greeting().starts_with("201 "));
    assert_eq!(s.command("PROJECT NEW TEST").status, 200);
    assert_eq!(
        s.command("DBCREATENET 254 Local Cni 127.0.0.1:10001")
            .status,
        301
    );
    // Here-document field store.
    let set = s.document("DBSETXML //TEST/254/p/20/UnitName", "ENDDOC1", "LOUNGE\n");
    assert_eq!(set.status, 200);
    // Bounded CGL 1.1 JSON import uses native 380 progress and 200 completion.
    let cgl = r#"{"cglVersion":"1.1","localNetwork":254,"networks":[{"address":254,"applications":[{"address":56,"name":"Lighting","groups":[{"address":1,"name":"Lounge"}]}]}]}"#;
    let import = s.document("CGL IMPORT TEST", "ENDDOC2", &format!("{cgl}\n"));
    assert_eq!(import.status, 200);
    assert!(import
        .lines
        .iter()
        .any(|line| line.contains("Created new group 254/56/1 ('Lounge')")));
    let export = s.command("CGL EXPORT TEST 254 56");
    assert_eq!(export.status, 344);
    assert!(export
        .lines
        .iter()
        .any(|line| line.contains("\"cglVersion\":\"1.1\"")));
    // Level OID dance: 301 answer, 342 resolution.
    let add = s.command("DBADDSAFE //TEST/254/56 Level 1 Evening");
    assert_eq!(add.status, 301);
    let oid = add.lines[0].rsplit('=').next().unwrap().to_string();
    let resolve = s.command(&format!("DBGET !{oid}/OID"));
    assert_eq!(resolve.status, 342);
    assert!(resolve.lines[0].ends_with(&oid));
}

#[test]
fn tcp_complete_typed_dbsetxml_returns_root_oid_and_exact_readback() {
    let mock = Mock::spawn();
    let mut session = mock.connect();
    assert!(session.greeting().starts_with("201 "));
    assert_eq!(session.command("PROJECT NEW XMLT").status, 200);
    assert_eq!(
        session
            .command("DBCREATENET 254 Local Cni 127.0.0.1:1")
            .status,
        301
    );
    let add = session.command("DBADD 254 Application");
    let old_oid = add.lines[0].trim_start_matches("301 OID=").to_string();
    assert_eq!(
        session
            .command(&format!("DBSET !{old_oid}/Address 56"))
            .status,
        200
    );
    assert_eq!(
        session
            .command(&format!("DBSET !{old_oid}/TagName Original"))
            .status,
        200
    );
    let document = concat!(
        "<Application><OID>50000000-0000-4000-8000-000000000001</OID>",
        "<TagName>TCP typed</TagName><Address>58</Address>",
        "<Group><OID>50000000-0000-4000-8000-000000000002</OID>",
        "<TagName>Scenes</TagName><Address>10</Address>",
        "<Level Value=\"128\"><OID>50000000-0000-4000-8000-000000000003</OID>",
        "<TagName>Evening</TagName><Address>1</Address></Level></Group></Application>\n"
    );
    let replaced = session.document(&format!("DBSETXML !{old_oid}"), "END_TYPED", document);
    assert_eq!(replaced.status, 301, "{:?}", replaced.lines);
    assert_eq!(
        replaced.lines,
        ["301 OID=50000000-0000-4000-8000-000000000001"]
    );
    let readback = session.command("DBGETXML //XMLT/254/58");
    assert_eq!(readback.status, 344);
    assert!(readback
        .lines
        .iter()
        .any(|line| line.contains("<Level Value=\"128\">")));
    assert_eq!(
        session.command(&format!("DBGET !{old_oid}/OID")).status,
        401
    );
}

#[test]
fn native_dbgetxml_wire_matches_original_unit_and_network_capture() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../testdata/fixtures/native_cgate_dbsetxml_unit_vm.json"
    ))
    .unwrap();
    assert_eq!(
        fixture["jar_sha256"],
        "3ec483945102b1355e06163e3ec964797629eb1c5aa50a525f859e5f14ced630"
    );
    for tag in ["807", "809"] {
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["tag"] == tag)
            .unwrap();
        let rows = case["response_lines"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        let document = rows[2]
            .as_str()
            .unwrap()
            .trim_end_matches("\r\n")
            .strip_prefix(&format!("[{tag}] 347-"))
            .unwrap();
        let response = cbus_cgate::Response {
            tag: tag.to_string(),
            status: 200,
            lines: vec![format!("347-{document}")],
            final_text: "200 OK".to_string(),
        };
        let expected = rows
            .iter()
            .map(|row| row.as_str().unwrap())
            .collect::<String>();
        assert_eq!(
            cbus_cgate::format_native_dbgetxml_wire_response(&response).as_deref(),
            Some(expected.as_str()),
            "native {tag} XML envelope"
        );
    }
}

#[test]
fn native_dbgetxml_wire_matches_fresh_address_oid_and_pipeline_capture() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../testdata/vectors/cgate_dbgetxml_wire.json"
    ))
    .unwrap();
    assert_eq!(fixture["format"], "cgate-dbgetxml-native-wire-v1");
    assert_eq!(
        fixture["native_fixture_sha256"],
        "c819303fbe8d38d552fa3aa9b80fbe60ca1161ae731f1aeb830323f0e7e6863a"
    );
    for tag in ["906", "908", "909", "910", "911", "913"] {
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["tag"] == tag)
            .unwrap();
        let rows = case["response_lines"].as_array().unwrap();
        assert_eq!(rows.len(), 4, "{tag}");
        let document = rows[2]
            .as_str()
            .unwrap()
            .trim_end_matches("\r\n")
            .strip_prefix(&format!("[{tag}] 347-"))
            .unwrap();
        let response = cbus_cgate::Response {
            tag: tag.to_string(),
            status: 200,
            lines: vec![format!("347-{document}")],
            final_text: "200 OK".to_string(),
        };
        let expected = rows
            .iter()
            .map(|row| row.as_str().unwrap())
            .collect::<String>();
        assert_eq!(
            cbus_cgate::format_native_dbgetxml_wire_response(&response).as_deref(),
            Some(expected.as_str()),
            "native {tag} XML envelope"
        );
    }
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(
        cases.iter().find(|case| case["tag"] == "912").unwrap()["response_lines"][0],
        "[912] 401 Bad object or device ID: Element 21 not found.\r\n"
    );
    let mock = Mock::spawn();
    let mut session = mock.connect();
    assert!(session.greeting().starts_with("201 "));
    assert_eq!(session.command("PROJECT NEW XFRAME").status, 200);
    assert_eq!(
        session
            .command("DBCREATENET 254 Local Cni 127.0.0.1:1")
            .status,
        301
    );
    let missing = session.command("DBGETXML //XFRAME/254/p/21");
    assert_eq!(missing.status, 401);
    assert_eq!(
        missing.lines,
        [
            cases.iter().find(|case| case["tag"] == "912").unwrap()["response_lines"][0]
                .as_str()
                .unwrap()
                .trim_end_matches("\r\n")
                .trim_start_matches("[912] ")
        ]
    );
    assert_eq!(
        cases.iter().find(|case| case["tag"] == "914").unwrap()["response_lines"][0],
        "[914] 200 OK.\r\n"
    );
}

#[test]
fn tcp_dbgetxml_uses_native_mixed_delimiters_and_closing_status() {
    let mock = Mock::spawn();
    let mut session = mock.connect();
    assert!(session.greeting().starts_with("201 "));
    assert_eq!(session.command("PROJECT NEW XUNIT").status, 200);
    assert_eq!(
        session
            .command("DBCREATENET 254 Local Cni 127.0.0.1:1")
            .status,
        301
    );
    let before = session.command("DBGETXML //XUNIT/254");
    assert_eq!(before.status, 344);
    let network = before
        .lines
        .iter()
        .find_map(|row| row.strip_prefix("347-<Network>"))
        .map(|row| format!("<Network>{row}"))
        .expect("network document");
    let unit = concat!(
        "<Unit><OID>11111111-1111-4111-8111-111111111111</OID>",
        "<TagName>Bedroom</TagName><Address>20</Address><UnitType>KEYE1</UnitType>",
        "<UnitName>Room</UnitName><FirmwareVersion>1.2.67</FirmwareVersion></Unit>"
    );
    let document = network.replace("</Network>", &format!("{unit}</Network>\n"));
    let replaced = session.document("DBSETXML //XUNIT/254", "ENDUNIT", &document);
    assert_eq!(replaced.status, 301, "{:?}", replaced.lines);

    session
        .writer
        .write_all(b"[809] DBGETXML //XUNIT/254/p/20\r\n")
        .unwrap();
    let mut wire = Vec::new();
    for _ in 0..4 {
        session.reader.read_until(b'\n', &mut wire).unwrap();
    }
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../testdata/fixtures/native_cgate_dbsetxml_unit_vm.json"
    ))
    .unwrap();
    let expected = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["tag"] == "809")
        .unwrap()["response_lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.as_str().unwrap())
        .collect::<String>();
    assert_eq!(wire, expected.as_bytes());
    assert_eq!(session.command("NOOP").lines, ["200 OK."]);
}

#[test]
fn tcp_legacy_database_add_and_copy_preserve_native_oid_flow() {
    let mock = Mock::spawn();
    let mut session = mock.connect();
    assert!(session.greeting().starts_with("201 "));
    assert_eq!(session.command("PROJECT NEW SOURCE").status, 200);
    assert_eq!(
        session
            .command("DBCREATENET 254 Source Cni loopback")
            .status,
        301
    );

    let interface = session.command("DBADD //SOURCE/254 Interface trailing");
    assert_eq!(interface.status, 301);
    let interface_oid = interface.lines[0].trim_start_matches("301 OID=");
    assert_eq!(
        session
            .command(&format!("DBGET !{interface_oid}/InterfaceType"))
            .lines,
        ["401 Bad object or device ID: Object is null"]
    );
    assert_eq!(
        session
            .command(&format!("DBSET !{interface_oid}/InterfaceType Cni"))
            .status,
        200
    );

    let add = session.command("DBADD //SOURCE/254 Unit ignored trailing");
    assert_eq!(add.status, 301);
    let oid = add.lines[0].trim_start_matches("301 OID=").to_string();
    assert_eq!(
        session.command(&format!("DBGET !{oid}/Address")).lines,
        ["401 Bad object or device ID: Object is null"]
    );
    for command in [
        format!("DBSET !{oid}/UnitType KEYM4"),
        format!("DBSET !{oid}/Address 20"),
        format!("DBSET !{oid}/TagName Original"),
    ] {
        assert_eq!(session.command(&command).status, 200, "{command}");
    }

    let same = session.command("DBCOPY //SOURCE/254/p/20 //SOURCE/254 ignored");
    assert_eq!(same.status, 301);
    let same_oid = same.lines[0].trim_start_matches("301 OID=").to_string();
    assert_ne!(same_oid, oid);
    assert_eq!(
        session
            .command(&format!("DBGET !{same_oid}/Address"))
            .status,
        401
    );
    assert_eq!(
        session
            .command(&format!("DBGET !{same_oid}/UnitType"))
            .lines,
        [format!("342 !{same_oid}/UnitType=KEYM4")]
    );

    assert_eq!(session.command("PROJECT NEW DEST").status, 200);
    assert_eq!(
        session
            .command("DBCREATENET 1 Destination Cni loopback")
            .status,
        301
    );
    assert_eq!(session.command("PROJECT USE SOURCE").status, 200);
    let cross = session.command("DBCOPY //SOURCE/254/p/20 //DEST/1 ignored");
    assert_eq!(cross.status, 301);
    let cross_oid = cross.lines[0].trim_start_matches("301 OID=").to_string();
    assert_ne!(cross_oid, oid);
    assert_eq!(session.command("PROJECT USE DEST").status, 200);
    let tags = session.command("DBTAGLIST Original");
    assert_eq!(tags.status, 342);
    assert_eq!(tags.lines, ["342 1/p/20/TagName=Original"]);
    assert_eq!(
        session
            .command(&format!("DBGET !{cross_oid}/UnitType"))
            .lines,
        [format!("342 !{cross_oid}/UnitType=KEYM4")]
    );
}

#[test]
fn tcp_truncated_document_delivers_error_before_close() {
    let mock = Mock::spawn();
    let mut s = mock.connect();
    assert!(s.greeting().starts_with("201 "));
    s.writer
        .write_all(b"[123] DBSETXML //TEST/254/p/20/UnitName << END\npartial\n")
        .unwrap();
    s.writer.shutdown(std::net::Shutdown::Write).unwrap();
    let reply = s.read_reply("123");
    assert_eq!(reply.status, 400);
    assert_eq!(reply.lines, ["400 truncated here-document"]);
    let mut next = String::new();
    assert_eq!(s.reader.read_line(&mut next).unwrap(), 0);
}

#[test]
fn tcp_parameters_complete_with_315_and_keep_next_reply_synchronized() {
    let mock = Mock::spawn();
    let mut s = mock.connect();
    assert!(s.greeting().starts_with("201 "));
    for command in [
        "PROJECT NEW TEST",
        "DBCREATENET 254 Local Cni 127.0.0.1:10001",
        "DBADDSAFE //TEST/254 Unit 20 Lounge",
        "PP LOCK L //TEST/254",
        "PP START S L",
        "PP NEW S KEY1 1.2.67",
        "PP SET S A first",
        "PP SET S B second",
    ] {
        assert_eq!(
            s.command(command).status,
            if command == "DBADDSAFE //TEST/254 Unit 20 Lounge"
                || command.starts_with("DBCREATENET ")
            {
                301
            } else {
                200
            },
            "{command}"
        );
    }
    let all = s.command("PP GET S *");
    assert_eq!(all.status, 315);
    assert_eq!(all.lines, ["315-A=first", "315 B=second"]);
    let single = s.command("PP GET S A");
    assert_eq!(single.status, 315);
    assert_eq!(single.lines, ["315 A=first"]);
    assert_eq!(s.command("PP SAVE S /db//TEST/254/p/20").status, 200);
    let quick = s.command("PP QUICKGET //TEST/254/p/20 A");
    assert_eq!(quick.status, 315);
    assert_eq!(quick.lines, ["315 A=first"]);
    assert_eq!(s.command("NOOP").status, 200);
}

/// Event modes (manual 4.5.83): a bare query reports `306 <mode>`,
/// sets echo through the query, `EVENTS` aliases `EVENT`, modes are
/// per-connection, and fan-out honors the `e` gate.
#[test]
fn tcp_event_modes_query_isolation_and_filtering() {
    let mock = Mock::spawn();
    let mut a = mock.connect();
    let mut b = mock.connect();
    assert!(a.greeting().starts_with("201 "));
    assert!(b.greeting().starts_with("201 "));
    // Native console default on a fresh connection.
    let query = a.command("EVENT");
    assert_eq!(query.status, 306);
    assert_eq!(query.lines, vec!["306 e+s0c0".to_string()]);
    // The `EVENTS` alias sets; the query echoes the stored mode.
    assert_eq!(a.command("EVENTS e5s1c1").status, 200);
    let query = a.command("EVENTS");
    assert_eq!(query.status, 306);
    assert_eq!(query.lines, vec!["306 e5s1c1".to_string()]);
    // Modes are per-connection: b still reports the default.
    let query = b.command("EVENT");
    assert_eq!(query.lines, vec!["306 e+s0c0".to_string()]);
    // An `e0` reader stays silent on fan-out.
    assert_eq!(b.command("EVENT e0s0c0").status, 200);
    assert_eq!(a.command("PROJECT NEW EFILT").status, 200);
    let mut leaked = false;
    for _ in 0..5 {
        let poll = b.command("NOOP");
        if poll.events.iter().any(|e| e.contains("EFILT")) {
            leaked = true;
            break;
        }
    }
    assert!(!leaked, "e0 reader received broadcast events");
    // OFF reports the off mode back.
    assert_eq!(b.command("EVENT OFF").status, 200);
    let query = b.command("EVENT");
    assert_eq!(query.lines, vec!["306 e0s0c0".to_string()]);
}

#[test]
fn tcp_native_event_selector_prefixes_partial_errors_and_quit_tail() {
    let mock = Mock::spawn();
    let mut session = mock.connect();
    assert!(session.greeting().starts_with("201 "));
    assert_eq!(session.command("EVENT e9s9c9").lines, ["200 OK."]);
    assert_eq!(
        session.command("EVENT e10s1c1").lines,
        ["408 Operation failed: Bad mode string"]
    );
    assert_eq!(session.command("EVENT").lines, ["306 e1s9c9"]);
    assert_eq!(
        session.command("EVENT e5sAc1").lines,
        ["408 Operation failed: Bad event level digit"]
    );
    assert_eq!(session.command("EVENTS").lines, ["306 e5s9c9"]);
    assert_eq!(session.command("EVENT E5S2C2 trailing").lines, ["200 OK."]);
    assert_eq!(session.command("EVENT").lines, ["306 e5s2c2"]);
    assert_eq!(session.command("EVENT ON trailing").lines, ["200 OK."]);
    assert_eq!(session.command("EVENTS").lines, ["306 e+s0c0"]);
    assert_eq!(
        session.command("EXIT trailing").lines,
        ["204 Closing connection."]
    );
    let mut eof = String::new();
    assert_eq!(session.reader.read_line(&mut eof).unwrap(), 0);
}

#[test]
fn power_confirmation_belongs_to_the_immediately_preceding_command_on_one_connection() {
    let mock = Mock::spawn();
    let mut first = mock.connect();
    let mut second = mock.connect();
    first.greeting();
    second.greeting();
    for (verb, code) in [("SHUTDOWN", 206), ("RESTART", 205)] {
        assert_eq!(first.command(verb).status, 600);
        assert_eq!(second.command("CONFIRM").status, 400);
        assert_eq!(first.command("CONFIRM").status, code);
        assert_eq!(first.command("CONFIRM").status, 400);
        for intervening in ["NOOP", "EVENT", "SESSION_ID"] {
            assert_eq!(first.command(verb).status, 600);
            first.command(intervening);
            assert_eq!(first.command("CONFIRM").status, 400);
        }
    }
}
