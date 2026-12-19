//! C-Gate command model and hardware-backed service for cmqttd.
//!
//! Bounded, synchronous command handling compatible with C-Gate manual
//! section 4.3.1.5: a space terminates a reply, a hyphen
//! continues it, commands carry `[tag]` prefixes so asynchronous events
//! cannot complete a command, and no command is retried automatically.
//!
//! The synchronous model dispatches every
//! public-manual and bytecode-registered C-Gate 3.4 command, with detailed
//! project/network/unit lifecycle plus deterministic stateful models for the
//! remaining application and private command families. It builds on
//! `cbus-protocol` level validation. The
//! access-level matrix reproduces observed native roles: a default
//! `Program` interface grants DB/PROJECT/NET but denies `PP` programming sessions
//! with `420`, while an operator-provisioned handle with programming-lock
//! rights allows them.
//!
//! [`service`] embeds a bounded TCP listener, persistent database and actual
//! shared PCI operations. It explicitly rejects physical command families
//! without a backend; the mock's command coverage is not hardware parity.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use chrono::{SecondsFormat, Utc};

mod access;
mod application_copy;
mod application_set;
pub mod auth;
pub mod capability_matrix;
mod config;
mod convertunit;
pub mod dlt_profiles;
mod etherlite;
mod file;
pub mod manual;
mod native_archive;
mod object_access;
mod ordinary_level_value;
mod port;
#[cfg(test)]
mod pp_namespace_tests;
pub mod service;
mod show;
mod tag_network;
pub use tag_network::{TagNetwork, TagNode};
pub mod unitspec;

/// C-Gate service-ready greeting prefix.
pub const GREETING_PREFIX: &str = "201 ";
/// Overflow marker queued when the event buffer is full.
pub const EVENT_OVERFLOW: &str = "###!!!Event buffer overflow. Events have been missed.!!!###";
/// Default bound for queued events.
pub const DEFAULT_MAX_EVENTS: usize = 4096;

pub mod status {
    //! Observed native status codes.
    pub const SERVICE_READY: u16 = 201;
    pub const OK: u16 = 200;
    pub const BAD_REQUEST: u16 = 400;
    pub const UNAUTHORIZED: u16 = 401;
    /// Missing database/runtime objects read back as 401 natively (not
    /// 404): label research, conversion move verification and the
    /// addressing optional-read helpers all treat 401 as absent. Scope
    /// errors (no/foreign project selected) stay 404.
    pub const ABSENT: u16 = 401;
    pub const NOT_FOUND: u16 = 404;
    pub const CONFLICT_STATE: u16 = 408;
    pub const CONFLICT_EXISTS: u16 = 409;
    pub const ACCESS_DENIED: u16 = 420;
    pub const CONNECTION_REFUSED: u16 = 421;
}

/// Interface role. Roles are disjoint: each grants a fixed command set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessLevel {
    /// Broad DB/PROJECT/NET grants; `PP` sessions denied with 420.
    Program,
    /// Refuses the whole connection with 421 (observed native behaviour).
    Config,
    /// Greets but denies even `NET LOAD DB`.
    Admin,
    /// Denies even `PROJECT NEW`.
    Monitor,
}

/// A parsed client command line: `[tag] VERB args...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedCommand {
    /// Client-assigned tag; echoed on every reply line.
    pub tag: String,
    /// Upper-cased verb line without the tag.
    pub body: String,
}

/// A complete server reply before wire formatting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// Echoed client tag.
    pub tag: String,
    /// Intermediate lines (without status prefix handling by caller).
    pub lines: Vec<String>,
    /// Final line text after the status prefix.
    pub final_text: String,
    /// Numeric status.
    pub status: u16,
}

// C-Gate 3.4 nB accepts all three spellings but always prints manufacturer.
fn identify_field(words: &[&str]) -> String {
    match words
        .get(2)
        .copied()
        .unwrap_or("all")
        .to_ascii_lowercase()
        .as_str()
    {
        "man" | "0" => "manufacturer".to_owned(),
        field => field.to_owned(),
    }
}

fn identify_response(tag: &str, net: u8, unit: u8, field: &str, value: &str) -> Response {
    Response {
        tag: tag.to_owned(),
        lines: Vec::new(),
        final_text: format!("300 p/{net}/{unit} {field}={value}"),
        status: 300,
    }
}

/// Action awaiting CONFIRM on a single C-Gate command connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitRequest {
    /// Stop the process normally.
    Shutdown,
    /// Ask the supervisor for a restart (native exit code 126).
    Restart,
}

fn exit_command(tag: &str, verb: &str, argc: usize, pending: &mut Option<ExitRequest>) -> Response {
    let previous = pending.take();
    if argc != 1 {
        return err(tag, 400, &format!("400 {verb} takes no arguments"));
    }
    match verb {
        "SHUTDOWN" | "RESTART" => {
            *pending = Some(if verb == "RESTART" {
                ExitRequest::Restart
            } else {
                ExitRequest::Shutdown
            });
            err(
                tag,
                600,
                "600 Critical operation. Type CONFIRM to continue.",
            )
        }
        "CONFIRM" => match previous {
            Some(ExitRequest::Shutdown) => err(tag, 206, "206 Shutdown confirmed."),
            Some(ExitRequest::Restart) => err(tag, 205, "205 Restart confirmed."),
            None => err(tag, 400, "400 Syntax Error."),
        },
        _ => unreachable!(),
    }
}

fn unavailable_extension(tag: &str, verb: &str) -> Response {
    // oR is an unavailable command, not a scripting interface. oY cannot
    // load the optional WebCommand class in the standalone profile.
    match verb {
        "WEB" => err(tag, 408, "408 Operation failed: Unable to load class com.clipsal.cgate.web.WebCommand com.clipsal.cgate.web.WebCommand"),
        _ => err(tag, 408, "408 Operation failed: Not available"),
    }
}

/// Validate and split one client command line.
pub fn parse_command(line: &str) -> Result<TaggedCommand, String> {
    if line.is_empty() || line.len() > 1024 * 1024 {
        return Err("C-Gate command must be a nonempty bounded line".to_string());
    }
    if line
        .bytes()
        .any(|b| b == b'\r' || b == b'\n' || (b < 0x20 && b != b'\t'))
    {
        return Err("C-Gate command must be a single line without control characters".to_string());
    }
    let rest = line
        .strip_prefix('[')
        .and_then(|s| s.find(']').map(|i| (i, s)));
    let Some((end, s)) = rest else {
        return Err("C-Gate command IDs are assigned by the client".to_string());
    };
    let tag = s[..end].to_string();
    if tag.is_empty() || tag.contains(['\r', '\n', ']', '[']) {
        return Err("C-Gate command IDs are assigned by the client".to_string());
    }
    let body = s[end + 1..].trim_start().to_string();
    if body.is_empty() {
        return Err("C-Gate command must be a nonempty string".to_string());
    }
    Ok(TaggedCommand { tag, body })
}

/// Format a reply: intermediate lines use `-`, the final line uses ` `.
///
/// `final_text` retains its native status prefix (e.g. `"200 OK"`), matching
/// the C-Gate response convention; the tag is the only part removed.
/// A reply with an empty tag (only produced for a tagless client line, which
/// carries no command ID to echo) is emitted untagged.
///
/// Intermediate lines that already carry a native envelope prefix
/// (`134`, `300`, `343` or `347`; e.g. DBGETXML snippet rows) pass through
/// untouched; bare payloads gain `resp.status`. Final lines always travel
/// under the reply's own status and never pass through here.
pub fn format_response(resp: &Response) -> String {
    let mut out = String::new();
    for line in &resp.lines {
        if has_status_prefix(line) {
            if resp.tag.is_empty() {
                out.push_str(&format!("{line}\n"));
            } else {
                out.push_str(&format!("[{}] {line}\n", resp.tag));
            }
        } else if resp.tag.is_empty() {
            out.push_str(&format!("{}-{}\n", resp.status, line));
        } else {
            out.push_str(&format!("[{}] {}-{}\n", resp.tag, resp.status, line));
        }
    }
    let prefix = format!("{} ", resp.status);
    let dash = format!("{}-", resp.status);
    if resp.final_text.starts_with(&prefix) || resp.final_text.starts_with(&dash) {
        if resp.tag.is_empty() {
            out.push_str(&format!("{}\n", resp.final_text));
        } else {
            out.push_str(&format!("[{}] {}\n", resp.tag, resp.final_text));
        }
    } else if resp.tag.is_empty() {
        out.push_str(&format!("{} {}\n", resp.status, resp.final_text));
    } else {
        out.push_str(&format!(
            "[{}] {} {}\n",
            resp.tag, resp.status, resp.final_text
        ));
    }
    out
}

/// Format the bounded, observed native `DBGETXML` TCP envelope.
///
/// The original C-Gate 3.4 server emits one XML declaration row terminated by
/// LF alone, while its opening, document and closing rows use CRLF. Keep this
/// transport detail out of the in-memory response model: only callers that
/// know the successful command was `DBGETXML` should use this formatter.
/// Other response shapes fall back to the ordinary wire formatter.
pub fn format_native_dbgetxml_wire_response(resp: &Response) -> Option<String> {
    if resp.status != status::OK || resp.final_text != "200 OK" {
        return None;
    }
    let [row] = resp.lines.as_slice() else {
        return None;
    };
    let document = row.strip_prefix("347-")?;
    if document.contains(['\r', '\n']) {
        return None;
    }
    let prefix = if resp.tag.is_empty() {
        String::new()
    } else {
        format!("[{}] ", resp.tag)
    };
    Some(format!(
        "{prefix}343-Begin XML snippet\r\n{prefix}347-<?xml version=\"1.0\" encoding=\"utf-8\"?>\n{prefix}347-{document}\r\n{prefix}344 End XML snippet\r\n"
    ))
}

/// C-Gate event subscription mode (`EVENT ON|OFF|e[+0-9]s[0-9]c[0-9]`,
/// manual 4.5.83).
///
/// `ON` is `e+s0c0` and `OFF` is `e0s0c0`. The `e` level caps delivery
/// by event level; this model also emits unlevelled `#e#` lines, so any `e`
/// but `e0` delivers those. `s`/`c`
/// gate `#s#` status and `#c#` configuration lines. A bare `EVENT`
/// query reports the connection's mode as `306 <mode>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventMode {
    /// Event delivery: `+` (default levels) or maximum level 0–9.
    pub events: EventLevel,
    /// Status-change (`#s#`) delivery level as echoed by the native server.
    pub status: u8,
    /// Configuration-change (`#c#`) delivery level as echoed by the native server.
    pub config: u8,
}

/// Event-level selector of an `EVENT` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventLevel {
    /// `e+`: the listener's startup global event level.
    Plus,
    /// `e0`–`e9`: maximum delivered event level.
    Capped(u8),
}

impl EventMode {
    /// Native console default: `e+s0c0` (manual 4.5.83).
    pub const DEFAULT: Self = Self {
        events: EventLevel::Plus,
        status: 0,
        config: 0,
    };

    /// `OFF` is `e0s0c0`: nothing is delivered.
    pub const OFF: Self = Self {
        events: EventLevel::Capped(0),
        status: 0,
        config: 0,
    };

    /// Parse one native event-mode word from the disabled baseline.
    ///
    /// Connection handlers should use [`Self::apply_native`] instead: the
    /// original server commits each component before validating the next one.
    /// An invalid later component can therefore change the current mode.
    pub fn parse(word: &str) -> Option<Self> {
        let mut mode = Self::OFF;
        mode.apply_native(word).ok()?;
        Some(mode)
    }

    /// Apply C-Gate 3.4's first mode token, retaining partial mutations on
    /// later syntax errors. Missing later components retain their old levels;
    /// bytes after the third component are ignored by the native parser.
    ///
    /// Toolkit's event listener also sends the bare downstream components
    /// `c0`/`c1`/`s0`/`s1` (issue #160): a word without an `e` marker is
    /// parsed from that component, keeping the baseline event level.
    pub fn apply_native(&mut self, word: &str) -> Result<(), &'static str> {
        if word.eq_ignore_ascii_case("on") {
            *self = Self::DEFAULT;
            return Ok(());
        }
        if word.eq_ignore_ascii_case("off") {
            *self = Self::OFF;
            return Ok(());
        }
        let b = word.as_bytes();
        if !b.first().is_some_and(|marker| {
            marker.eq_ignore_ascii_case(&b'e')
                || marker.eq_ignore_ascii_case(&b's')
                || marker.eq_ignore_ascii_case(&b'c')
        }) {
            return Err("Bad mode string");
        }
        if !b[0].eq_ignore_ascii_case(&b'e') {
            // A `s`/`c` word carries exactly one bare component.
            let Some(&level) = b.get(1) else {
                return Err("Bad mode string");
            };
            if !level.is_ascii_digit() || b.len() != 2 {
                return Err("Bad mode string");
            }
            if b[0].eq_ignore_ascii_case(&b's') {
                self.status = level - b'0';
            } else {
                self.config = level - b'0';
            }
            return Ok(());
        }
        let Some(&event_level) = b.get(1) else {
            return Ok(());
        };
        self.events = if event_level == b'+' {
            EventLevel::Plus
        } else if event_level.is_ascii_digit() {
            EventLevel::Capped(event_level - b'0')
        } else {
            return Err("Bad event level digit");
        };
        let Some(&status_marker) = b.get(2) else {
            return Ok(());
        };
        if !status_marker.eq_ignore_ascii_case(&b's') {
            return Err("Bad mode string");
        }
        let Some(&status_level) = b.get(3) else {
            return Ok(());
        };
        if !status_level.is_ascii_digit() {
            return Err("Bad event level digit");
        }
        self.status = status_level - b'0';
        let Some(&config_marker) = b.get(4) else {
            return Ok(());
        };
        if !config_marker.eq_ignore_ascii_case(&b'c') {
            return Err("Bad mode string");
        }
        let Some(&config_level) = b.get(5) else {
            return Ok(());
        };
        if !config_level.is_ascii_digit() {
            return Err("Bad event level digit");
        }
        self.config = config_level - b'0';
        Ok(())
    }

    /// True when `OFF`-equivalent: no category can be delivered.
    pub fn is_off(&self) -> bool {
        *self == Self::OFF
    }

    /// True when an event line reaches a connection holding this mode.
    pub fn delivers(&self, category: EventCategory) -> bool {
        match category {
            EventCategory::Event => !matches!(self.events, EventLevel::Capped(0)),
            EventCategory::Status => self.status != 0,
            EventCategory::Config => self.config != 0,
        }
    }

    /// True when a complete event line reaches a connection holding this
    /// mode. Without a listener setting, `e+` admits every modeled event.
    pub fn delivers_line(&self, line: &str) -> bool {
        self.delivers_line_with_default(line, 9)
    }

    /// The native `e+` selector samples the global reporting level at
    /// listener startup. Explicit `e0`–`e9` selectors use their own level.
    /// Unlevelled model events retain category-only delivery.
    pub(crate) fn delivers_line_with_default(&self, line: &str, default: u8) -> bool {
        match (event_category(line), self.events) {
            (EventCategory::Event, EventLevel::Capped(0)) => false,
            (EventCategory::Event, EventLevel::Capped(maximum)) => {
                event_reporting_level(line).is_none_or(|level| level <= maximum)
            }
            (EventCategory::Event, EventLevel::Plus) => {
                captured_global_event_level(line).is_none_or(|level| level <= default)
            }
            (EventCategory::Status, _) => self.status != 0,
            (EventCategory::Config, _) => self.config != 0,
        }
    }
}

impl std::fmt::Display for EventMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.events {
            EventLevel::Plus => write!(f, "e+"),
            EventLevel::Capped(n) => write!(f, "e{n}"),
        }?;
        write!(f, "s{}c{}", self.status, self.config)
    }
}

/// Delivery category of an event line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventCategory {
    Event,
    Status,
    Config,
}

/// Delivery category of an event line: `#s#` is status, `#c#` is
/// configuration, and everything else (including `#e#`, timestamped, and
/// overflow lines) is an event.
pub fn event_category(line: &str) -> EventCategory {
    if line.starts_with("#s#") {
        EventCategory::Status
    } else if line.starts_with("#c#") {
        EventCategory::Config
    } else {
        EventCategory::Event
    }
}

/// Reporting level encoded by a native timestamped event envelope.
///
/// C-Gate's event wire form is `#e# YYYYMMDD-HHMMSS.mmm CODE ...` or the
/// corresponding bare event-port row. The native levels of locally captured
/// forms are not always the last status-code digit: heartbeat 700 and startup
/// 800 are level 5; command traces 761, 766 and 767 are level 9; diagnostic
/// 938 is level 8; group level advice 730 is level 7; application events
/// 702 `ADDRESS - [tag] ...` are level 8. Other 7xx codes retain
/// the existing code-digit fallback; unrecognized 8xx/9xx rows have no
/// inferred level.
pub fn event_reporting_level(line: &str) -> Option<u8> {
    let body = line.strip_prefix("#e# ").unwrap_or(line);
    let mut fields = body.splitn(3, ' ');
    let timestamp = fields.next()?;
    let code = fields.next()?;
    let payload = fields.next()?;
    let bytes = timestamp.as_bytes();
    let valid_timestamp = (bytes.len() == 15 || bytes.len() == 19)
        && bytes.get(8) == Some(&b'-')
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[9..15].iter().all(u8::is_ascii_digit)
        && (bytes.len() == 15
            || (bytes.get(15) == Some(&b'.') && bytes[16..19].iter().all(u8::is_ascii_digit)));
    let code_bytes = code.as_bytes();
    if !(valid_timestamp
        && code_bytes.len() == 3
        && matches!(code_bytes[0], b'7' | b'8' | b'9')
        && code_bytes[1..].iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    source_captured_event_level(code, payload)
        .or_else(|| (code_bytes[0] == b'7').then_some(code_bytes[2] - b'0'))
}

/// The startup global-level claim is intentionally limited to source-captured
/// C-Gate event families. Do not apply it to other model or physical events
/// solely because their status code has a decimal suffix.
fn captured_global_event_level(line: &str) -> Option<u8> {
    event_reporting_level(line)?;
    let body = line.strip_prefix("#e# ").unwrap_or(line);
    let mut fields = body.splitn(3, ' ');
    fields.next()?;
    source_captured_event_level(fields.next()?, fields.next()?)
}

fn source_captured_event_level(code: &str, payload: &str) -> Option<u8> {
    // System diagnostics use different payload grammar from cmdN/cgate rows.
    // Pin only the shapes observed in owned build-2001 loopback captures.
    if code == "938"
        && (payload
            == "sys config warning: deprecated option has non-default value: accept-connections-from=127.0.0.1"
            || [
                "secure.client-auth",
                "secure.enable",
                "secure.key-password",
                "secure.keystore-dir",
                "secure.keystore-file",
                "secure.keystore-password",
            ]
            .iter()
            .any(|name| {
                payload
                    == format!("sys config warning: obsolete option will be ignored: {name}")
            }))
    {
        return Some(8);
    }
    if code == "899"
        && (payload.starts_with("sys Debug: New Command Context: cc")
            || payload == "XmlToSqlTransformJob - Debug: Waiting to start.")
    {
        return Some(9);
    }
    if code == "999" && payload == "sys Socket accepted." {
        return Some(9);
    }
    // Group-level advice from class `bq`: `ADDRESS OID-or-- new level=...`
    // or `... ramp terminated new level=...`, logged at level 7.
    if code == "730" {
        let mut fields = payload.splitn(3, ' ');
        if let (Some(address), Some(_), Some(text)) = (fields.next(), fields.next(), fields.next())
        {
            if address.starts_with("//")
                && (text.starts_with("new level=")
                    || text.starts_with("ramp terminated new level="))
            {
                return Some(7);
            }
        }
    }
    // Application events from `CBusBaseApplication.d`: `ADDRESS -
    // [tag] ...`, logged at level 8 (the `-` OID column may be stripped).
    if code == "702" {
        let mut fields = payload.splitn(2, ' ');
        if let (Some(address), Some(text)) = (fields.next(), fields.next()) {
            let text = text.strip_prefix("- ").unwrap_or(text);
            if address.starts_with("//") && text.starts_with('[') {
                return Some(8);
            }
        }
    }
    // Periodic network state rows (`CBusBaseNetwork.aA`, level 3) and new
    // unit discovery hints: 733 is level 9, 829 reports at level 3.
    if code == "704"
        && payload.starts_with("//")
        && payload.contains(" interfaceType=")
        && payload.contains(" interfaceAddress=")
    {
        return Some(3);
    }
    if code == "733"
        && payload.starts_with("//")
        && payload.contains(" address: ")
        && payload.contains(" unit type: ")
        && payload.contains(" version: ")
    {
        return Some(9);
    }
    if code == "829"
        && payload.starts_with("//")
        && payload.contains(" new cbus unit: address=")
        && payload.contains(" not defined for this network.")
    {
        return Some(3);
    }
    if code == "804"
        && payload.starts_with("sys Host:/")
        && (payload.contains(" closed load change interface from port: ")
            || payload.contains(" closed config change interface from port: "))
    {
        return Some(5);
    }
    let (source, text) = payload.split_once(" - ")?;
    if code == "800" && source == "cgate" && text == "C-Gate started." {
        return Some(5);
    }
    if code == "700" && source == "cgate" && text == "Heartbeat." {
        return Some(5);
    }
    // Class BF/BM/BB log refused read-only peers at level 4 with a null source.
    if (code == "805"
        && source == "null"
        && (text.starts_with("Access control refused event connection from /")
            || text.starts_with("Access control refused load change connection from /")))
        || (code == "806"
            && source == "null"
            && text.starts_with("Access control refused config change connection from /"))
    {
        return Some(4);
    }
    if code == "803"
        && source == "null"
        && text.starts_with("Host:/")
        && (text.contains(" opened load change interface from port: ")
            || text.contains(" opened config change interface from port: "))
    {
        return Some(9);
    }
    let session = source.strip_prefix("cmd")?;
    if session.is_empty() || !session.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match code {
        "703" if text.starts_with("broadcast_event ") => Some(3),
        "761" if text.starts_with("Command: ") => Some(9),
        "766" if text.starts_with("Response: ") => Some(9),
        "767" if text.starts_with("commandId=") => Some(9),
        "803"
            if text.starts_with("Host:/")
                && text.contains(" opened command interface from port: ") =>
        {
            Some(5)
        }
        "804"
            if text.starts_with("Host:/")
                && text.contains(" closed command interface from port: ") =>
        {
            Some(5)
        }
        _ => None,
    }
}

/// True for accepted C-Gate event subscription modes.
///
/// Native C-Gate also accepts case-insensitive component markers, incomplete
/// expressions and trailing mode-token characters. Use `apply_native` on an
/// existing connection mode when its partial-error behavior matters.
pub fn valid_event_mode(mode: &str) -> bool {
    let mut current = EventMode::OFF;
    current.apply_native(mode).is_ok()
}

/// True for asynchronous event lines (never completes a command).
///
/// `#e#`/`#s#`/`#c#` markers require end-of-line or a trailing space, and timestamped events
/// require the exact `YYYYMMDD-HHMMSS[.mmm] SP [789]xx SP` shape. All
/// indexing uses byte slices so non-character-boundary input cannot panic.
pub fn is_event_line(line: &str) -> bool {
    for marker in ["#e#", "#s#", "#c#"] {
        if line == marker || line.starts_with(&format!("{marker} ")) {
            return true;
        }
    }
    if line == EVENT_OVERFLOW {
        return true;
    }
    // `YYYYMMDD-HHMMSS[.mmm] 7xx/8xx ...` — byte-indexed, exact shape.
    let b = line.as_bytes();
    if b.len() < 19 || b[8] != b'-' {
        return false;
    }
    if !b[0..8].iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if !b[9..15].iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let mut i = 15;
    if b.get(i) == Some(&b'.') {
        // Millis are exactly three digits when present.
        if b.len() < i + 4 || !b[i + 1..i + 4].iter().all(|c| c.is_ascii_digit()) {
            return false;
        }
        i += 4;
    }
    // Exactly one space, then `[789]xx`, then a trailing space.
    if b.get(i) != Some(&b' ') {
        return false;
    }
    i += 1;
    if b.len() < i + 4 {
        return false;
    }
    if !matches!(b[i], b'7' | b'8' | b'9') {
        return false;
    }
    if !b[i + 1..i + 3].iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    b.get(i + 3) == Some(&b' ')
}

fn ok(tag: &str, lines: Vec<String>, final_text: &str) -> Response {
    Response {
        tag: tag.to_string(),
        lines,
        final_text: final_text.to_string(),
        status: status::OK,
    }
}

/// Native list envelope: every row carries `code`, the last one as the
/// final line; an empty list answers `empty_code empty_text` instead.
fn coded_rows(
    tag: &str,
    code: u16,
    mut rows: Vec<String>,
    empty_code: u16,
    empty_text: &str,
) -> Response {
    let Some(last) = rows.pop() else {
        return Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("{empty_code} {empty_text}"),
            status: empty_code,
        };
    };
    Response {
        tag: tag.to_string(),
        // `format_response` prefixes payload rows with the status code.
        lines: rows,
        final_text: format!("{code} {last}"),
        status: code,
    }
}

/// Native parameter replies complete on the last 315 row, without a
/// trailing 200. The empty, spec-free mock namespace has no parameter
/// row to emit and retains its explicit 200 completion.
fn parameter_reply(tag: &str, mut values: Vec<String>) -> Response {
    let Some(last) = values.pop() else {
        return Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: "315 ".to_string(),
            status: 315,
        };
    };
    Response {
        tag: tag.to_string(),
        lines: values
            .into_iter()
            .map(|value| format!("315-{value}"))
            .collect(),
        final_text: format!("315 {last}"),
        status: 315,
    }
}

/// Native command families often complete on the last data row instead of
/// appending a 200. This is the status-generic form of `parameter_reply`.
fn data_reply(tag: &str, code: u16, mut values: Vec<String>, empty: &str) -> Response {
    let Some(last) = values.pop() else {
        return err(tag, code, empty);
    };
    Response {
        tag: tag.to_string(),
        lines: values,
        final_text: format!("{code} {last}"),
        status: code,
    }
}

fn err(tag: &str, code: u16, text: &str) -> Response {
    Response {
        tag: tag.to_string(),
        lines: Vec::new(),
        final_text: text.to_string(),
        status: code,
    }
}

const DB_XML_UNIT_NAME_REQUIRED: &str = "DBSETXML Unit is missing UnitName";
const DB_XML_GROUP_DLT_DUPLICATE_COLLECTION: &str =
    "DBSETXML Group has duplicate TagsDLT collections";

fn db_xml_missing_unit_name(tag: &str, network_child: bool) -> Response {
    let detail = if network_child {
        "The following exception occured while validating field '_unitList' of class 'com.clipsal.cgate.tag.model.Network';    - location of error: XPATH: /Network/Unit The field '_unitName' (whose xml name is 'UnitName') is a required field of class 'com.clipsal.cgate.tag.model.Unit'"
    } else {
        "The field '_unitName' (whose xml name is 'UnitName') is a required field of class 'com.clipsal.cgate.tag.model.Unit';    - location of error: XPATH: /Unit/UnitName"
    };
    err(
        tag,
        446,
        &format!("446 Unable to set XML: ValidationException: {detail}"),
    )
}

/// Native reply when a path names a project with no loaded tag database.
const NO_TAG_DATABASE: &str = "440 There is no tag database to perform this operation on";

/// Native Castor validation failures for a direct Unit replacement.
///
/// The owned error capture shows the mapper binds the body to the target's
/// Unit class whatever its root element is called, rejects direct text and a
/// repeated scalar element while parsing, then requires `TagName` before
/// `UnitType` (before the existing `UnitName` rule) and limits `TagName` to
/// 32 characters. Repeated-element detection is captured for `TagName` and
/// `Address` and applied to the other single-valued Unit scalars.
fn native_unit_validation_failure(node: roxmltree::Node<'_, '_>) -> Option<String> {
    const CLASS: &str = "com.clipsal.cgate.tag.model.Unit";
    if let Some(text) = node
        .children()
        .filter(roxmltree::Node::is_text)
        .filter_map(|child| child.text())
        .map(str::trim)
        .find(|text| !text.is_empty())
    {
        return Some(format!(
            "org.xml.sax.SAXException: Illegal Text data found as child of: Unit   value: '{text}'"
        ));
    }
    let scalar = |name: &'static str| {
        node.children().filter(move |child| {
            child.is_element()
                && child.tag_name().namespace().is_none()
                && child.tag_name().name() == name
        })
    };
    for name in [
        "OID",
        "TagName",
        "Address",
        "UnitType",
        "UnitName",
        "FirmwareVersion",
        "CatalogNumber",
        "SerialNumber",
        "Description",
    ] {
        if scalar(name).count() > 1 {
            return Some(format!(
                "ValidationException: Element '{name}' occurs more than once. (parent class: {CLASS}  location: /Unit/{name}"
            ));
        }
    }
    for (name, member) in [("TagName", "_tagName"), ("UnitType", "_unitType")] {
        if scalar(name).next().is_none() {
            return Some(format!(
                "ValidationException: The field '{member}' (whose xml name is '{name}') is a required field of class '{CLASS}';    - location of error: XPATH: /Unit/{name}"
            ));
        }
    }
    let tag_name = scalar("TagName")
        .next()?
        .children()
        .filter_map(|child| child.text())
        .collect::<String>();
    (tag_name.chars().count() > 32).then(|| {
        format!(
            "ValidationException: The following exception occured while validating field '_tagName' of class '{CLASS}';    - location of error: XPATH: /Unit/TagName Strings of this type must have a maximum length of 32 characters"
        )
    })
}

fn tag_of(cmd: &TaggedCommand) -> &str {
    &cmd.tag
}

/// Empty strings become `None` (absent database identity fields).
fn non_empty(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// Minimal XML escaping for generated documents, including attribute
/// values (`&quot;` is safe inside text nodes too).
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Find a root element's `>` without treating one inside a quoted attribute
/// as the end of the tag.
fn xml_open_tag_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut quote = None;
    for (offset, byte) in bytes.get(start..)?.iter().copied().enumerate() {
        match (quote, byte) {
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(active), current) if active == current => quote = None,
            (None, b'>') => return Some(start + offset),
            _ => {}
        }
    }
    None
}

/// Read XML attributes from a parsed element's opening tag, respecting quote
/// boundaries and optional whitespace around `=`. A textual substring check
/// can mistake an attribute value for a namespace declaration.
fn opening_attribute_value_range(opening: &str, wanted: &str) -> Option<std::ops::Range<usize>> {
    let bytes = opening.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() && bytes[cursor] != b'<' {
        cursor += 1;
    }
    cursor += 1;
    while cursor < bytes.len()
        && !bytes[cursor].is_ascii_whitespace()
        && !matches!(bytes[cursor], b'/' | b'>')
    {
        cursor += 1;
    }
    while cursor < bytes.len() {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || matches!(bytes[cursor], b'/' | b'>') {
            break;
        }
        let start = cursor;
        while cursor < bytes.len()
            && !bytes[cursor].is_ascii_whitespace()
            && !matches!(bytes[cursor], b'=' | b'/' | b'>')
        {
            cursor += 1;
        }
        let name = &opening[start..cursor];
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            break;
        }
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        let Some(quote @ (b'\'' | b'"')) = bytes.get(cursor).copied() else {
            break;
        };
        cursor += 1;
        let value_start = cursor;
        while cursor < bytes.len() && bytes[cursor] != quote {
            cursor += 1;
        }
        let value_end = cursor;
        cursor += usize::from(cursor < bytes.len());
        if name == wanted {
            return Some(value_start..value_end);
        }
    }
    None
}

fn opening_has_attribute(opening: &str, wanted: &str) -> bool {
    opening_attribute_value_range(opening, wanted).is_some()
}

/// Update only one modeled XML attribute, retaining unrelated attributes,
/// nested extension elements, and their original namespace bindings.
fn xml_replace_opening_attribute(fragment: &str, name: &str, value: &str) -> Option<String> {
    let open_end = xml_open_tag_end(fragment, 0)?;
    let opening = &fragment[..=open_end];
    let mut output = fragment.to_string();
    let escaped = xml_escape(value).replace('\'', "&apos;");
    if let Some(range) = opening_attribute_value_range(opening, name) {
        output.replace_range(range, &escaped);
    } else {
        let insertion = if fragment.as_bytes().get(open_end.saturating_sub(1)) == Some(&b'/') {
            open_end - 1
        } else {
            open_end
        };
        output.insert_str(insertion, &format!(" {name}=\"{escaped}\""));
    }
    Some(output)
}

/// Detach one XML node from its ancestors without losing prefixed content.
/// The source document is already parsed, but standalone Unit/TagsDLT
/// templates need their inherited namespace bindings materialized locally.
fn xml_fragment_with_inherited_namespaces(
    node: roxmltree::Node<'_, '_>,
    source: &str,
) -> Result<String, String> {
    let mut fragment = source
        .get(node.range())
        .ok_or_else(|| "invalid XML source range".to_string())?
        .to_string();
    let open_end =
        xml_open_tag_end(&fragment, 0).ok_or_else(|| "invalid XML opening tag".to_string())?;
    let opening = fragment[..=open_end].to_string();
    let mut declarations = String::new();
    for namespace in node.namespaces() {
        let Some(prefix) = namespace.name().filter(|prefix| *prefix != "xml") else {
            continue;
        };
        if !opening_has_attribute(&opening, &format!("xmlns:{prefix}")) {
            declarations.push_str(&format!(
                " xmlns:{prefix}=\"{}\"",
                xml_escape(namespace.uri())
            ));
        }
    }
    let insertion = if fragment.as_bytes().get(open_end.saturating_sub(1)) == Some(&b'/') {
        open_end - 1
    } else {
        open_end
    };
    fragment.insert_str(insertion, &declarations);
    roxmltree::Document::parse(&fragment)
        .map_err(|_| "detached XML fragment is not well-formed".to_string())?;
    Ok(fragment)
}

fn parse_db_xml_scalar(child: roxmltree::Node<'_, '_>, object: &str) -> Result<String, String> {
    if child.attributes().len() != 0 || child.children().any(|node| node.is_element()) {
        return Err(format!(
            "DBSETXML {object} field {} must be text-only and have no attributes",
            child.tag_name().name()
        ));
    }
    Ok(child
        .children()
        .filter_map(|node| node.text())
        .collect::<String>())
}

fn validate_db_xml_identity(
    object: &str,
    scalars: &HashMap<String, String>,
) -> Result<(String, String, u8), String> {
    for required in ["OID", "TagName", "Address"] {
        if !scalars.contains_key(required) {
            return Err(format!("DBSETXML {object} is missing {required}"));
        }
    }
    let oid = scalars["OID"].clone();
    if oid.trim() != oid || !valid_uuid(&oid) {
        return Err(format!("DBSETXML {object} has an invalid OID"));
    }
    let tag = scalars["TagName"].clone();
    if tag.is_empty() || tag.trim() != tag || tag.chars().any(char::is_control) {
        return Err(format!("DBSETXML {object} has an invalid TagName"));
    }
    let address = scalars["Address"]
        .parse::<u8>()
        .map_err(|_| format!("DBSETXML {object} has an invalid Address"))?;
    Ok((oid, tag, address))
}

fn parse_db_xml_interface(node: roxmltree::Node<'_, '_>) -> Result<ParsedDbXmlInterface, String> {
    if node
        .attributes()
        .any(|attribute| attribute.namespace().is_none())
    {
        return Err("DBSETXML Interface has an unsupported attribute".to_string());
    }
    let mut scalars = HashMap::new();
    for child in node.children().filter(roxmltree::Node::is_element) {
        if child.tag_name().namespace().is_some() {
            continue;
        }
        let name = child.tag_name().name();
        if !matches!(name, "OID" | "InterfaceType" | "InterfaceAddress") {
            return Err(format!(
                "DBSETXML Interface contains unsupported element {name}"
            ));
        }
        let value = parse_db_xml_scalar(child, "Interface")?;
        if scalars.insert(name.to_string(), value).is_some() {
            return Err(format!("DBSETXML Interface contains duplicate {name}"));
        }
    }
    for required in ["OID", "InterfaceType", "InterfaceAddress"] {
        if !scalars.contains_key(required) {
            return Err(format!("DBSETXML Interface is missing {required}"));
        }
    }
    let oid = scalars.remove("OID").expect("checked");
    if oid.trim() != oid || !valid_uuid(&oid) {
        return Err("DBSETXML Interface has an invalid OID".to_string());
    }
    let interface_type = scalars.remove("InterfaceType").expect("checked");
    let interface_address = scalars.remove("InterfaceAddress").expect("checked");
    for (name, value) in [
        ("InterfaceType", &interface_type),
        ("InterfaceAddress", &interface_address),
    ] {
        if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
            return Err(format!("DBSETXML Interface has an invalid {name}"));
        }
    }
    Ok(ParsedDbXmlInterface {
        oid,
        interface_type,
        interface_address,
        extras: DbXmlExtras::default(),
    })
}

/// Supported native Unit scalar schema; programming parameters use PP rows.
const DB_XML_UNIT_SCALARS: &[&str] = &[
    "OID",
    "TagName",
    "Address",
    "Description",
    "UnitType",
    "UnitName",
    "SerialNumber",
    "FirmwareVersion",
    "CatalogNumber",
    "DeviceName",
    "GroupNumber",
];

/// Retain the scalar OutputChannel shape used by database DIN conversions.
/// Other channel extensions require independent schema compatibility evidence.
fn db_xml_output_channel_template(node: roxmltree::Node<'_, '_>) -> Result<String, String> {
    let names = [
        "OID",
        "TagName",
        "Address",
        "Description",
        "LocationCode",
        "ChannelNameCode",
    ];
    let mut fields = BTreeMap::new();
    for child in node.children().filter(roxmltree::Node::is_element) {
        if child.tag_name().namespace().is_none() && names.contains(&child.tag_name().name()) {
            let name = child.tag_name().name();
            if fields
                .insert(name, parse_db_xml_scalar(child, "OutputChannel")?)
                .is_some()
            {
                return Err(format!("DBSETXML OutputChannel contains duplicate {name}"));
            }
        }
    }
    let mut output = "<OutputChannel>".to_string();
    for name in names {
        if let Some(value) = fields.get(name) {
            output.push_str(&format!("<{name}>{}</{name}>", xml_escape(value)));
        }
    }
    output.push_str("</OutputChannel>");
    Ok(output)
}

/// A Unit keeps its own XML template because its schema contains the open
/// ended PP catalogue. Original build 2001 discards comments, processing
/// instructions, unknown namespaced markup and unknown plain scalar children.
/// Rebuild a plain Unit template from the mapper's scalar/PP children so later
/// scalar writes keep the original schema order.
fn db_xml_unit_template(node: roxmltree::Node<'_, '_>) -> Result<String, String> {
    let mut output = "<Unit>".to_string();
    for child in node
        .children()
        .filter(|child| child.is_element() && child.tag_name().namespace().is_none())
    {
        if child.tag_name().name() == "PP" {
            let name = child.attribute("Name").unwrap_or_default();
            let value = child.attribute("Value").unwrap_or_default();
            output.push_str(&format!(
                "<PP Name=\"{}\" Value=\"{}\"/>",
                xml_escape(name),
                xml_escape(value)
            ));
        } else if child.tag_name().name() == "OutputChannel" {
            output.push_str(&db_xml_output_channel_template(child)?);
        } else if DB_XML_UNIT_SCALARS.contains(&child.tag_name().name()) {
            let name = child.tag_name().name();
            let value = child
                .children()
                .filter(roxmltree::Node::is_text)
                .filter_map(|text| text.text())
                .collect::<String>();
            output.push_str(&format!("<{name}>{}</{name}>", xml_escape(&value)));
        }
    }
    output.push_str("</Unit>");
    roxmltree::Document::parse(&output)
        .map_err(|_| "normalized Unit XML fragment is not well-formed".to_string())?;
    Ok(output)
}

fn parse_db_xml_unit(node: roxmltree::Node<'_, '_>) -> Result<ParsedDbXmlUnit, String> {
    if node.tag_name().namespace().is_some() || node.tag_name().name() != "Unit" {
        return Err("DBSETXML complete Unit must have an unnamespaced Unit root".to_string());
    }

    let mut scalars = HashMap::<String, String>::new();
    let mut pp_values = HashMap::<String, String>::new();
    let mut pp_fields = BTreeSet::<String>::new();
    for child in node.children().filter(roxmltree::Node::is_element) {
        // A namespaced child is opaque vendor metadata even when its local
        // name collides with a native scalar or PP element.
        if child.tag_name().namespace().is_some() {
            continue;
        }
        let name = child.tag_name().name();
        if name == "PP" {
            if child.attributes().len() != 2
                || child.attribute("Name").is_none()
                || child.attribute("Value").is_none()
                || child.children().any(|child| child.is_element())
                || child
                    .children()
                    .filter_map(|child| child.text())
                    .any(|text| !text.trim().is_empty())
            {
                return Err("DBSETXML PP requires exactly Name and Value attributes".to_string());
            }
            let parameter = child.attribute("Name").unwrap_or_default();
            let value = child.attribute("Value").unwrap_or_default();
            if parameter.is_empty()
                || parameter.len() > 256
                || parameter.chars().any(char::is_control)
                || !pp_fields.insert(parameter.to_string())
            {
                return Err(
                    "DBSETXML contains an invalid, duplicate, or ambiguous PP parameter"
                        .to_string(),
                );
            }
            pp_values.insert(parameter.to_string(), value.to_string());
            continue;
        }
        if name == "OutputChannel" {
            db_xml_output_channel_template(child)?;
            continue;
        }
        // The native Unit mapper admits its schema scalars and the open PP
        // catalogue independently. The owned replacement-edges capture's
        // tags 127/128 accepts an unknown plain Foo child but omits it from
        // readback. Preserve DeviceName/GroupNumber, which original reload
        // adds, while keeping arbitrary parameter names in PP elements.
        if !DB_XML_UNIT_SCALARS.contains(&name) {
            continue;
        }
        if matches!(name, "UnitName" | "Description") {
            // Native C-Gate's mapper accepts nested decoration on these
            // fields, but stores only their direct text. A nested-only
            // UnitName is present with an empty value rather than absent.
            let value = child
                .children()
                .filter(roxmltree::Node::is_text)
                .filter_map(|node| node.text())
                .collect::<String>();
            if scalars.insert(name.to_string(), value).is_some() {
                return Err(
                    "DBSETXML contains a duplicate or ambiguous scalar Unit field".to_string(),
                );
            }
            continue;
        }
        // Other admitted scalar fields keep their existing bounded grammar.
        if child.children().any(|child| child.is_element()) {
            continue;
        }
        let value = child
            .children()
            .filter_map(|child| child.text())
            .collect::<String>();
        let required = matches!(
            name,
            "OID" | "Address" | "TagName" | "UnitType" | "UnitName" | "FirmwareVersion"
        );
        let standard = required || matches!(name, "CatalogNumber" | "SerialNumber");
        if standard && child.attributes().len() != 0 {
            return Err("DBSETXML scalar Unit fields do not accept attributes".to_string());
        }
        if child.attributes().len() == 0 && scalars.insert(name.to_string(), value).is_some() {
            return Err("DBSETXML contains a duplicate or ambiguous scalar Unit field".to_string());
        }
    }
    for required in [
        "OID",
        "Address",
        "TagName",
        "UnitType",
        "UnitName",
        "FirmwareVersion",
    ] {
        if !scalars.contains_key(required) {
            return Err(if required == "UnitName" {
                DB_XML_UNIT_NAME_REQUIRED.to_string()
            } else {
                format!("DBSETXML Unit is missing {required}")
            });
        }
    }
    let oid = scalars["OID"].clone();
    if oid.trim() != oid || !valid_uuid(&oid) {
        return Err("DBSETXML Unit has an invalid OID".to_string());
    }
    let address = scalars["Address"]
        .parse::<u8>()
        .map_err(|_| "DBSETXML Unit has an invalid Address".to_string())?;
    for required in ["TagName", "UnitType", "FirmwareVersion"] {
        let value = &scalars[required];
        if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
            return Err(format!("DBSETXML Unit has an invalid {required}"));
        }
    }

    let document = db_xml_unit_template(node)?;

    scalars.remove("OID");
    scalars.remove("Address");
    // Keep programming values independent of identically named metadata.
    for (name, value) in &pp_values {
        if !DB_XML_UNIT_SCALARS.contains(&name.as_str()) {
            scalars.insert(name.clone(), value.clone());
        }
    }
    Ok(ParsedDbXmlUnit {
        oid,
        address,
        fields: scalars,
        pp_fields,
        pp_values: pp_values.into_iter().collect(),
        document,
    })
}

/// Normalize a bounded native Level or Group label collection. C-Gate issues an OID
/// for a newly submitted TagDLT without one, then returns that identity in
/// its XML. Keeping the normalized XML with its parent also makes a subsequent
/// whole-Network replacement and project reload preserve that label.
fn parse_tags_dlt(node: roxmltree::Node<'_, '_>, kind: DbXmlKind) -> Result<String, String> {
    let parent = kind.element();
    if node.attributes().len() != 0 {
        return Err(format!("DBSETXML {parent} has an unsupported TagsDLT"));
    }
    let tags = node
        .children()
        .filter(roxmltree::Node::is_element)
        .collect::<Vec<_>>();
    if node
        .children()
        .filter(roxmltree::Node::is_text)
        .any(|text| !text.text().unwrap_or_default().trim().is_empty())
        || tags.len() > 64
    {
        return Err(format!("DBSETXML {parent} has an unsupported TagsDLT"));
    }
    if tags.is_empty() {
        return Ok("<TagsDLT/>".to_string());
    }
    let mut output = "<TagsDLT>".to_string();
    let mut identities = HashSet::new();
    let mut variants = HashSet::new();
    for tag in tags {
        if !tag.has_tag_name("TagDLT") || tag.attributes().len() != 0 {
            return Err(format!("DBSETXML {parent} has an unsupported TagDLT"));
        }
        let mut fields = HashMap::new();
        for child in tag.children().filter(roxmltree::Node::is_element) {
            if child.tag_name().namespace().is_some()
                || child.attributes().len() != 0
                || child.children().any(|descendant| descendant.is_element())
                || !matches!(
                    child.tag_name().name(),
                    "OID" | "LanguageID" | "FlavourID" | "TagType" | "TagValue"
                )
            {
                return Err(format!("DBSETXML {parent} has an unsupported TagDLT field"));
            }
            let value = child.text().unwrap_or_default().to_string();
            if fields.insert(child.tag_name().name(), value).is_some() {
                return Err(format!("DBSETXML {parent} has duplicate TagDLT fields"));
            }
        }
        let oid = match fields.remove("OID") {
            Some(oid) if valid_uuid(&oid) => oid,
            Some(_) => return Err("DBSETXML TagDLT has an invalid OID".to_string()),
            None => fresh_oid(),
        };
        let language = fields
            .remove("LanguageID")
            .ok_or_else(|| "DBSETXML TagDLT is missing LanguageID".to_string())?
            .parse::<u8>()
            .map_err(|_| "DBSETXML TagDLT has an invalid LanguageID".to_string())?;
        let flavour = fields
            .remove("FlavourID")
            .ok_or_else(|| "DBSETXML TagDLT is missing FlavourID".to_string())?
            .parse::<u8>()
            .map_err(|_| "DBSETXML TagDLT has an invalid FlavourID".to_string())?;
        if !(1..=4).contains(&flavour)
            || !identities.insert(oid.clone())
            || !variants.insert((language, flavour))
        {
            return Err(format!("DBSETXML {parent} has duplicate or invalid TagDLT"));
        }
        let kind = fields
            .remove("TagType")
            .ok_or_else(|| "DBSETXML TagDLT is missing TagType".to_string())?;
        let value = fields
            .remove("TagValue")
            .ok_or_else(|| "DBSETXML TagDLT is missing TagValue".to_string())?;
        if kind.is_empty()
            || kind.len() > 64
            || kind.chars().any(char::is_control)
            || value.len() > 1024
            || value.chars().any(char::is_control)
        {
            return Err("DBSETXML TagDLT has an invalid type or value".to_string());
        }
        output.push_str(&format!(
            "<TagDLT><OID>{oid}</OID><LanguageID>{language}</LanguageID><FlavourID>{flavour}</FlavourID><TagType>{}</TagType><TagValue>{}</TagValue></TagDLT>",
            xml_escape(&kind),
            xml_escape(&value),
        ));
    }
    output.push_str("</TagsDLT>");
    Ok(output)
}

/// Build-2001 accepts Group label rows as ordered XML records rather than
/// validating language, flavour, type, or unique identity. Keep the observed
/// 65-row case while bounding stored XML and ignoring the attributes and
/// namespaced fields observed in the owned-loopback capture.
fn parse_group_tags_dlt(node: roxmltree::Node<'_, '_>) -> Result<String, String> {
    let tags = node
        .children()
        .filter(roxmltree::Node::is_element)
        .collect::<Vec<_>>();
    if node
        .children()
        .filter(roxmltree::Node::is_text)
        .any(|text| !text.text().unwrap_or_default().trim().is_empty())
        || tags.len() > 65
    {
        return Err("DBSETXML Group has an unsupported TagsDLT".to_string());
    }
    if tags.is_empty() {
        return Ok("<TagsDLT/>".to_string());
    }
    let mut output = String::from("<TagsDLT>");
    for tag in tags {
        if !tag.has_tag_name("TagDLT") {
            return Err("DBSETXML Group has an unsupported TagDLT".to_string());
        }
        let mut fields = HashMap::new();
        for child in tag.children().filter(roxmltree::Node::is_element) {
            if child.tag_name().namespace().is_some() {
                continue;
            }
            if child.attributes().len() != 0
                || child.children().any(|descendant| descendant.is_element())
                || !matches!(
                    child.tag_name().name(),
                    "OID" | "LanguageID" | "FlavourID" | "TagType" | "TagValue"
                )
            {
                return Err("DBSETXML Group has an unsupported TagDLT field".to_string());
            }
            if fields
                .insert(child.tag_name().name(), child.text().unwrap_or_default())
                .is_some()
            {
                return Err("DBSETXML Group has duplicate TagDLT fields".to_string());
            }
        }
        let oid = match fields.remove("OID") {
            Some(oid) if valid_uuid(oid) => oid.to_string(),
            Some(_) => return Err("DBSETXML TagDLT has an invalid OID".to_string()),
            None => fresh_oid(),
        };
        output.push_str("<TagDLT><OID>");
        output.push_str(&oid);
        output.push_str("</OID>");
        for name in ["LanguageID", "FlavourID", "TagType", "TagValue"] {
            if let Some(value) = fields.remove(name) {
                if value.len() > 1024 || value.chars().any(char::is_control) {
                    return Err(format!("DBSETXML TagDLT has an invalid {name}"));
                }
                output.push('<');
                output.push_str(name);
                output.push('>');
                output.push_str(&xml_escape(value));
                output.push_str("</");
                output.push_str(name);
                output.push('>');
            }
        }
        output.push_str("</TagDLT>");
    }
    output.push_str("</TagsDLT>");
    Ok(output)
}

/// Owned-model bound for an Application/Group `<Description>` child (#75).
const DB_XML_DESCRIPTION_MAX_CHARS: usize = 1024;

/// Admit one text-only Application/Group `<Description>`. Native element
/// order, default omission and empty-value handling are not captured; this
/// owned model stores the text in the same canonical field as scalar
/// `DBSETSAFE .../Description` and treats empty text as absent.
fn parse_db_xml_description(
    child: roxmltree::Node<'_, '_>,
    object: &str,
) -> Result<Option<String>, String> {
    if child.attributes().len() != 0 || child.children().any(|node| node.is_element()) {
        return Err(format!(
            "DBSETXML {object} Description must be text-only and have no attributes"
        ));
    }
    let text = child
        .children()
        .filter_map(|node| node.text())
        .collect::<String>();
    if text.chars().count() > DB_XML_DESCRIPTION_MAX_CHARS || text.chars().any(char::is_control) {
        return Err(format!("DBSETXML {object} has an invalid Description"));
    }
    Ok((!text.is_empty()).then_some(text))
}

fn parse_db_xml_object(node: roxmltree::Node<'_, '_>) -> Result<ParsedDbXmlObject, String> {
    if node.tag_name().namespace().is_some() {
        return Err("DBSETXML complete object root must be unnamespaced".to_string());
    }
    let kind = match node.tag_name().name() {
        "Level" => DbXmlKind::Level,
        "NetVar" => DbXmlKind::NetVar,
        "Group" => DbXmlKind::Group,
        "Application" => DbXmlKind::Application,
        "Network" => DbXmlKind::Network,
        other => return Err(format!("DBSETXML unsupported complete object {other}")),
    };
    let mut value = None;
    for attribute in node
        .attributes()
        .filter(|attribute| attribute.namespace().is_none())
    {
        if kind != DbXmlKind::Level || attribute.name() != "Value" || value.is_some() {
            return Err(format!(
                "DBSETXML {} has an unsupported attribute {}",
                kind.element(),
                attribute.name()
            ));
        }
        value = Some(
            attribute
                .value()
                .parse::<u8>()
                .map_err(|_| "DBSETXML Level has an invalid Value".to_string())?,
        );
    }
    if kind == DbXmlKind::Level && value.is_none() {
        return Err("DBSETXML Level is missing Value".to_string());
    }

    let mut scalars = HashMap::new();
    let mut children = Vec::new();
    let mut units = Vec::new();
    let mut interface = None;
    let mut extras = DbXmlExtras::default();
    let mut description: Option<Option<String>> = None;
    for child in node.children().filter(roxmltree::Node::is_element) {
        if child.tag_name().namespace().is_some() {
            if kind == DbXmlKind::Group && child.tag_name().name() == "TagsDLT" {
                if !extras.children.is_empty() {
                    return Err(DB_XML_GROUP_DLT_DUPLICATE_COLLECTION.to_string());
                }
                extras.children.push(parse_group_tags_dlt(child)?);
                continue;
            }
            if matches!(kind, DbXmlKind::Level | DbXmlKind::Group)
                && child.tag_name().name() == "TagsDLT"
            {
                return Err(format!(
                    "DBSETXML {} has an unsupported TagsDLT",
                    kind.element()
                ));
            }
            continue;
        }
        let name = child.tag_name().name();
        if matches!(name, "OID" | "TagName" | "Address" | "NetworkNumber") {
            if name == "NetworkNumber" && kind != DbXmlKind::Network {
                return Err(format!(
                    "DBSETXML {} contains unsupported element {name}",
                    kind.element()
                ));
            }
            let scalar = parse_db_xml_scalar(child, kind.element())?;
            if scalars.insert(name.to_string(), scalar).is_some() {
                return Err(format!(
                    "DBSETXML {} contains duplicate {name}",
                    kind.element()
                ));
            }
            continue;
        }
        match (kind, name) {
            (DbXmlKind::Application | DbXmlKind::Group, "Description") => {
                if description.is_some() {
                    return Err(format!(
                        "DBSETXML {} contains duplicate Description",
                        kind.element()
                    ));
                }
                description = Some(parse_db_xml_description(child, kind.element())?);
            }
            (DbXmlKind::Level | DbXmlKind::Group, "TagsDLT") => {
                if !extras.children.is_empty() {
                    if kind == DbXmlKind::Group {
                        return Err(DB_XML_GROUP_DLT_DUPLICATE_COLLECTION.to_string());
                    }
                    return Err(format!(
                        "DBSETXML {} has an unsupported TagsDLT",
                        kind.element()
                    ));
                }
                extras.children.push(if kind == DbXmlKind::Group {
                    parse_group_tags_dlt(child)?
                } else {
                    parse_tags_dlt(child, kind)?
                });
            }
            (DbXmlKind::Group | DbXmlKind::NetVar, "Level")
            | (DbXmlKind::Application, "Group" | "NetVar") => {
                children.push(parse_db_xml_object(child)?);
            }
            (DbXmlKind::Network, "Application") => {
                children.push(parse_db_xml_object(child)?);
            }
            (DbXmlKind::Network, "Languages") => {
                if extras
                    .children
                    .iter()
                    .any(|xml| xml.starts_with("<Languages>"))
                {
                    return Err("DBSETXML Network contains duplicate Languages".to_string());
                }
                extras
                    .children
                    .push(tag_network::parse_network_languages(child)?);
            }
            (DbXmlKind::Network, "Interface") => {
                if interface.is_some() {
                    return Err("DBSETXML Network contains duplicate Interface".to_string());
                }
                interface = Some(parse_db_xml_interface(child)?);
            }
            (DbXmlKind::Network, "Unit") => {
                units.push(parse_db_xml_unit(child)?);
            }
            _ => {
                return Err(format!(
                    "DBSETXML {} contains unsupported element {name}",
                    kind.element()
                ));
            }
        }
    }
    let (oid, tag, address) = validate_db_xml_identity(kind.element(), &scalars)?;
    let description = description.flatten();
    if kind == DbXmlKind::Network {
        let network_number = scalars
            .get("NetworkNumber")
            .ok_or_else(|| "DBSETXML Network is missing NetworkNumber".to_string())?
            .parse::<u8>()
            .map_err(|_| "DBSETXML Network has an invalid NetworkNumber".to_string())?;
        if network_number != address {
            return Err("DBSETXML Network Address and NetworkNumber differ".to_string());
        }
        if interface.is_none() {
            return Err("DBSETXML Network is missing Interface".to_string());
        }
    }
    let mut addresses = BTreeSet::new();
    for child in &children {
        if !addresses.insert(child.address) {
            return Err(format!(
                "DBSETXML {} contains duplicate child Address {}",
                kind.element(),
                child.address
            ));
        }
    }
    let mut unit_addresses = BTreeSet::new();
    for unit in &units {
        if !unit_addresses.insert(unit.address) {
            return Err(format!(
                "DBSETXML Network contains duplicate Unit Address {}",
                unit.address
            ));
        }
    }
    Ok(ParsedDbXmlObject {
        kind,
        oid,
        tag,
        address,
        value,
        interface,
        units,
        children,
        // The original mapper omits unmodeled namespace/comment/PI markup;
        // captured Level and Group TagsDLT collections survive exact replacement.
        extras,
        description,
    })
}

fn db_xml_object_oids(object: &ParsedDbXmlObject, output: &mut Vec<(String, &'static str)>) {
    output.push((object.oid.clone(), object.kind.element()));
    if let Some(interface) = &object.interface {
        output.push((interface.oid.clone(), "Interface"));
    }
    output.extend(object.units.iter().map(|unit| (unit.oid.clone(), "Unit")));
    db_xml_language_oids(&object.extras, output);
    for child in &object.children {
        db_xml_object_oids(child, output);
    }
}

fn db_xml_language_oids(extras: &DbXmlExtras, output: &mut Vec<(String, &'static str)>) {
    for xml in extras
        .children
        .iter()
        .filter(|xml| xml.starts_with("<Languages>"))
    {
        if let Ok(document) = roxmltree::Document::parse(xml) {
            for node in document.descendants().filter(|node| node.is_element()) {
                let kind = match node.tag_name().name() {
                    "Languages" => "Languages",
                    "Language" => "Language",
                    _ => continue,
                };
                if let Some(oid) = node
                    .children()
                    .find(|child| child.has_tag_name("OID"))
                    .and_then(|child| child.text())
                {
                    output.push((oid.to_string(), kind));
                }
            }
        }
    }
}

/// Decode C-Gate mK quoting: `"a\ b\"c\\d"` to raw text.
/// Only the three emitted escapes (`\\`, `\"`, `\ `) de-escape; any other
/// backslash is preserved so hand-crafted input cannot lose backslashes.
/// Unquoted tails store verbatim (documented tolerance for non-client use).
fn dequote_value(raw: &str) -> String {
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return raw.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.clone().next() {
                Some(next @ ('\\' | '"' | ' ')) => {
                    chars.next();
                    out.push(next);
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Native `mK.b()`: trim, and when the text starts with a quote drop it and
/// the last quote, then unescape `\\ `, `\\"` and `\\\\`.
fn native_dequote(raw: &str) -> String {
    let raw = raw.trim();
    let Some(inner) = raw.strip_prefix('"') else {
        return raw.to_string();
    };
    let inner = match inner.rfind('"') {
        Some(end) => format!("{}{}", &inner[..end], &inner[end + 1..]),
        None => inner.to_string(),
    };
    dequote_value(&format!("\"{inner}\""))
}

/// Native `Command.argsAsDequotedString`: join whitespace tokens with one
/// space until the quote count is even, then dequote. Returns the value and
/// the tokens after it, or `None` when the tokens run out first.
fn dequoted_argument<'a, 'b>(tokens: &'a [&'b str]) -> Option<(String, &'a [&'b str])> {
    let mut joined = String::new();
    for (index, token) in tokens.iter().enumerate() {
        if index > 0 {
            joined.push(' ');
        }
        joined.push_str(token);
        if joined.matches('"').count().is_multiple_of(2) {
            return Some((native_dequote(&joined), &tokens[index + 1..]));
        }
    }
    None
}

/// Parse C-Gate whitespace tokens while retaining dequoted string arguments.
/// PROGRAMMER CREATE is the maintained family that needs more than one quoted
/// tail, so the general command dispatcher's whitespace view is insufficient.
fn dequoted_arguments(body: &str) -> Result<Vec<String>, ()> {
    let mut values = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut active = false;
    for character in body.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            active = true;
            continue;
        }
        match character {
            '\\' if quoted => {
                escaped = true;
                active = true;
            }
            '"' => {
                quoted = !quoted;
                active = true;
            }
            character if character.is_whitespace() && !quoted => {
                if active {
                    values.push(std::mem::take(&mut current));
                    active = false;
                }
            }
            _ => {
                current.push(character);
                active = true;
            }
        }
    }
    if quoted || escaped {
        return Err(());
    }
    if active {
        values.push(current);
    }
    Ok(values)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectIdentityArgumentError {
    Missing,
    TooMany,
    Malformed,
}

/// Parse the one mK string argument following `NET SET_PROJECT_IDENTIFY`.
///
/// C-Gate's quoted form escapes spaces, quotes and backslashes. The generic
/// command dispatcher intentionally keeps its simple whitespace view, so this
/// command reads the raw tail to retain the full native six-bit repertoire.
fn project_identity_argument(body: &str) -> Result<String, ProjectIdentityArgumentError> {
    let bytes = body.as_bytes();
    let mut offset = 0;
    for _ in 0..3 {
        while offset < bytes.len() && bytes[offset].is_ascii_whitespace() {
            offset += 1;
        }
        if offset == bytes.len() {
            return Err(ProjectIdentityArgumentError::Missing);
        }
        while offset < bytes.len() && !bytes[offset].is_ascii_whitespace() {
            offset += 1;
        }
    }
    while offset < bytes.len() && bytes[offset].is_ascii_whitespace() {
        offset += 1;
    }
    if offset == bytes.len() {
        return Err(ProjectIdentityArgumentError::Missing);
    }
    // Native tokenization ignores trailing delimiter whitespace after the
    // single string argument. Trim only the tail; spaces inside a quoted
    // identity remain part of the value.
    let raw = body[offset..].trim_end();
    if !raw.starts_with('"') {
        return if raw.chars().any(char::is_whitespace) {
            Err(ProjectIdentityArgumentError::TooMany)
        } else {
            Ok(raw.to_string())
        };
    }

    let mut escaped = false;
    let mut closing = None;
    for (index, character) in raw.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            closing = Some(index);
            break;
        }
    }
    let Some(closing) = closing else {
        return Err(ProjectIdentityArgumentError::Malformed);
    };
    if !raw[closing + 1..].trim().is_empty() {
        return Err(ProjectIdentityArgumentError::TooMany);
    }
    let value = dequote_value(&raw[..=closing]);
    if value.is_empty() {
        Err(ProjectIdentityArgumentError::Missing)
    } else {
        Ok(value)
    }
}
/// Status codes that may prefix intermediate reply lines in native
/// multi-status envelopes (CONFIG `304`, calculator `134`,
/// cached-property `300`, parameter `315`, database `342`/`233`, FILE
/// directory `304`/`305`, snippet/JSON/file-transfer `343`/`345`/`346`/`347`,
/// CGL import progress `380`,
/// PINGU/digest `302`, SYNCNEW discovery/failure `303`/`408`, multiplicity
/// `120`), and retained DALI command/response diagnostics (`100`, `320`).
const ENVELOPE_CODES: [u16; 33] = [
    100, 120, 125, 126, 130, 134, 199, 233, 300, 302, 303, 304, 305, 315, 320, 321, 322, 323, 324,
    325, 326, 342, 343, 345, 346, 347, 380, 408, 451, 470, 471, 472, 473,
];

/// True when a reply line already carries a native multi-status envelope.
///
/// Only the envelopes this model emits pass through: anything else —
/// including user-controlled text such as project names — gains the reply
/// status, so a project literally named `200-foo` can never spoof a code.
fn has_status_prefix(line: &str) -> bool {
    // C-Gate 3.4's AUDIO MUTE parser uniquely emits this 400 continuation and
    // still completes with 200 after transmitting modes 8..=254. Keep this
    // exact exception narrower than accepting arbitrary 400-prefixed payloads.
    if line == "400-Syntax Error: Integer parameter is out of range : <mode>" {
        return true;
    }
    // DEPLOY_QUEUE DELETE_ALL may continue after a per-entry registry-delete
    // failure. Admit only its fixed native prefix rather than arbitrary 501
    // text, so a user-controlled data row cannot spoof another envelope.
    if line.starts_with("501-failed: could not delete programmer: ") {
        return true;
    }
    // SEND reports a failed literal send per network before its 300
    // response. Admit only that fixed native suffix.
    if line.starts_with("524-//") && line.ends_with(": Command send error") {
        return true;
    }
    // TREEXML wraps its generated project-level unsupported row between the
    // 343/344 snippet markers. Do not admit arbitrary 402-prefixed data.
    if line.starts_with("402-Operation not supported by: ") {
        return true;
    }
    // SHOW cgate * contains one unreadable debug-only KCount property inside
    // its otherwise-300 table. Keep this native mixed-status row exact.
    if line == "420-Access denied: cgate (Insufficient access level for read)" {
        return true;
    }
    // SEND reports a failed literal send per network before its 300
    // response (issue #160, decompiled `nK`). Admit only that fixed native
    // suffix.
    if line.starts_with("524-//") && line.ends_with(": Command send error") {
        return true;
    }
    let b = line.as_bytes();
    if b.len() <= 4 || (b[3] != b'-' && b[3] != b' ') {
        return false;
    }
    let Ok(code): Result<u16, _> = line[..3].parse() else {
        return false;
    };
    ENVELOPE_CODES.contains(&code)
}
/// Network runtime state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NetworkState {
    #[default]
    Closed,
    Open,
    Syncing,
    Ok,
}

/// One database unit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Unit {
    /// Programming address 0..=255.
    pub address: u8,
    /// Catalogue type, e.g. `KEYE1`.
    pub unit_type: String,
    /// Decimal-dot serial, e.g. `101136.1558`.
    pub serial: String,
    /// Every distinct serial observed at this address during the current
    /// process's last `NET SYNC`, sorted for determinism. Empty unless the
    /// sync saw a genuine multiplicity conflict (scalar `serial` stays `""`
    /// there, preserving `SerialNumber` getter/`SET` semantics). This is live
    /// physical evidence and is deliberately excluded from database state.
    #[serde(skip)]
    pub serial_alternates: Vec<String>,
    /// Firmware text, e.g. `2.5.00`.
    pub firmware: String,
    /// Database field overrides via `DBSETSAFE` (e.g. `UnitName`).
    pub fields: HashMap<String, String>,
    /// Stable object identity issued at creation (also resolvable).
    pub oid: String,
    /// Private marker for a database-only record introduced by `NEW UNIT`.
    /// It selects the retained native SHOW defaults and is never a C-Gate
    /// database field.
    #[serde(default, skip_serializing_if = "is_false")]
    pub created_by_new: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Unit {
    fn blank(address: u8, name: &str) -> Self {
        let mut fields = HashMap::new();
        fields.insert("UnitName".to_string(), name.to_string());
        Self {
            address,
            unit_type: String::new(),
            serial: String::new(),
            serial_alternates: Vec::new(),
            firmware: String::new(),
            fields,
            oid: fresh_oid(),
            created_by_new: false,
        }
    }

    fn field(&self, name: &str) -> String {
        // Case-sensitive store, like the native database: `Type` and
        // `UnitType` are distinct keys (the serials aliases resolve
        // through the fallback match below, not through folding).
        if let Some(v) = self.fields.get(name) {
            return v.clone();
        }
        match name {
            "UnitType" | "Type" => self.unit_type.clone(),
            "FirmwareVersion" => self.firmware.clone(),
            // Serials flows query these database names; the mock reports
            // the record address, the firmware as Version, and a healthy
            // State (no faults are modeled — documented mock posture).
            "Address" => self.address.to_string(),
            "Version" => self.firmware.clone(),
            "State" => "ok".to_string(),
            "SerialNumber" => self.serial.clone(),
            "UnitAddress" => self.address.to_string(),
            _ => String::new(),
        }
    }
}

/// Physical identity observed by one successful, generation-bound PP LOAD.
/// It is volatile provenance, not database or current inventory identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PpLoadedPhysicalIdentity {
    pub unit_type: String,
    pub firmware: String,
    pub source: String,
    pub pci_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum PpPhysicalLoadState {
    #[default]
    NotPhysical,
    Invalidated,
    Loaded(PpLoadedPhysicalIdentity),
}

/// One volatile programming session (`PP START` … `PP END`).
/// Database/new sessions hold staged data and model identity. The hardware
/// service separately stamps successful physical LOAD provenance and validates
/// its PCI epoch before publishing that identity through INFO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PpSession {
    /// Session name (`PP <OP> name …`).
    pub name: String,
    /// Lock the session was started under.
    pub lock: String,
    /// Loaded source (`LOAD`) or `None` after `NEW`.
    pub source: Option<String>,
    /// Identity from `NEW` or `/db/` `LOAD`.
    pub unit_type: Option<String>,
    /// Identity from `NEW` or `/db/` `LOAD`.
    pub firmware: Option<String>,
    /// Identity from `NEW` or `/db/` `LOAD`.
    pub catalog_number: Option<String>,
    /// Service-owned successful physical LOAD provenance or its invalidation.
    pub(crate) physical_load: PpPhysicalLoadState,
    /// Service-issued attempt identity prevents an old completion replacing
    /// a newer transition or a recreated session with the same name.
    pub(crate) physical_load_attempt: u64,
    /// Staged parameter values.
    pub params: HashMap<String, String>,
    /// Parameters changed since the last successful load or save.
    pub dirty: HashSet<String>,
    /// Native PP's bounded session memory image. `None` is an unread byte
    /// rendered as `??`; NEW/LOAD_FROM_FILE seed a concrete default image.
    pub raw: Vec<Option<u8>>,
    /// Baseline bytes loaded from the unit/source for DEBUG's `unit` row.
    pub raw_unit: Vec<Option<u8>>,
    /// Bytes altered through SET/SET_RAW_DATA since the last load.
    pub raw_changed: HashSet<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgrammerState {
    Init,
    Running,
    Paused,
    Stopped,
    Error,
}

impl ProgrammerState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Init => "INIT",
            Self::Running => "RUNNING",
            Self::Paused => "PAUSED",
            Self::Stopped => "STOPPED",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProgrammerInstruction {
    id: u64,
    kind: String,
    arguments: Vec<String>,
    priority: i32,
    seconds: u64,
    cancelled: bool,
    /// Set only after the instruction's local or physical operation has
    /// returned success.  PROGRAMMER queues are process-local, but retaining
    /// this bit is essential while the process is alive: a second START must
    /// never replay a confirmed PP/DALI write and completed task summaries
    /// must report zero remaining time.
    completed: bool,
    /// The worker removes the running instruction from the native queue count
    /// while retaining it in the immutable total-count history.
    active: bool,
    /// Runtime countdown used by TEST and exposed by STATUS/LIST. Physical
    /// instructions retain their one-second estimate until terminal receipt.
    remaining_seconds: u64,
    /// The instruction returned a fault. Native C-Gate has already polled it
    /// from the priority queue, so it no longer contributes to queueCount or
    /// remainingSeconds even though the task group stops in ERROR.
    failed: bool,
    /// Native C-Gate echoes each executed instruction's reply lines to the
    /// command connection that issued ADD_INSTRUCTION, under that command's
    /// tag. Direct model callers have no command session and receive none.
    origin: Option<(u64, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Programmer {
    /// Process-unique identity. A queue entry orphaned by PROGRAMMER DELETE
    /// must never be confused with a later programmer of the same name.
    serial: u64,
    name: String,
    task_name: String,
    task_route: String,
    state: ProgrammerState,
    instructions: Vec<ProgrammerInstruction>,
    next_id: u64,
    created_time: String,
    /// Native task-group timestamps live on the programmer, so a directly
    /// started programmer later added to the deployment queue keeps them.
    started_time: Option<String>,
    ended_time: Option<String>,
}

impl Programmer {
    fn remaining_seconds(&self) -> u64 {
        self.instructions
            .iter()
            .filter(|instruction| {
                !instruction.cancelled && !instruction.completed && !instruction.failed
            })
            .map(|instruction| instruction.remaining_seconds)
            .sum()
    }

    fn queue_count(&self) -> usize {
        self.instructions
            .iter()
            .filter(|instruction| {
                !instruction.completed && !instruction.active && !instruction.failed
            })
            .count()
    }

    /// Native DEPLOY_QUEUE RETRY reinitializes every instruction, including
    /// cancelled ones, and the task group's created/started/ended times.
    fn reinitialize(&mut self, created_time: String) {
        for instruction in &mut self.instructions {
            instruction.cancelled = false;
            instruction.completed = false;
            instruction.failed = false;
            instruction.active = false;
            instruction.remaining_seconds = instruction.seconds;
        }
        self.state = ProgrammerState::Init;
        self.created_time = created_time;
        self.started_time = None;
        self.ended_time = None;
    }
}

/// Native deployment-queue membership. C-Gate keeps separate pending,
/// active, failed and completed collections and lists them failed first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeploymentPhase {
    Pending,
    Active,
    Failed,
    Completed,
}

/// Runtime-only deployment-queue entry. Native C-Gate retains the queued task
/// group independently of its PROGRAMMER name registry (PROGRAMMER DELETE can
/// therefore leave a still-listable entry), so the entry keeps a snapshot
/// that is used only once the registry no longer holds the same programmer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeploymentEntry {
    key: String,
    programmer: Programmer,
    phase: DeploymentPhase,
}

/// Durable Application chronology, separate from XML/OID selection order.
///
/// Older repositories did not record this information. Their unrecorded live
/// Applications remain an explicitly unknown historical prefix; new creations
/// can still be appended without pretending to recover that prefix's order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApplicationCreationOrder {
    /// Live creations recorded by this owner, in causal order.
    #[serde(default)]
    pub addresses: Vec<u8>,
    /// Whether unrecorded existing labels have unknown historical chronology.
    #[serde(default = "unknown_application_history")]
    pub historical_prefix_unknown: bool,
}

fn unknown_application_history() -> bool {
    true
}

impl Default for ApplicationCreationOrder {
    fn default() -> Self {
        Self {
            addresses: Vec::new(),
            historical_prefix_unknown: true,
        }
    }
}

impl ApplicationCreationOrder {
    /// A newly created owner has no unknown historical Applications.
    pub fn known() -> Self {
        Self {
            addresses: Vec::new(),
            historical_prefix_unknown: false,
        }
    }

    fn record(&mut self, address: u8) {
        if !self.addresses.contains(&address) {
            self.addresses.push(address);
        }
    }

    fn forget(&mut self, address: u8) {
        self.addresses.retain(|candidate| *candidate != address);
    }

    fn readdress(&mut self, source: u8, destination: u8) {
        for address in &mut self.addresses {
            if *address == source {
                *address = destination;
            }
        }
    }

    fn ordered(&self, live: impl IntoIterator<Item = u8>) -> Vec<u8> {
        let mut remaining = live.into_iter().collect::<std::collections::BTreeSet<_>>();
        let recorded = self
            .addresses
            .iter()
            .copied()
            .filter(|address| remaining.remove(address))
            .collect::<Vec<_>>();
        let unrecorded = remaining.into_iter();
        if self.historical_prefix_unknown {
            unrecorded.chain(recorded).collect()
        } else {
            recorded.into_iter().chain(unrecorded).collect()
        }
    }
}

/// One project network.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Network {
    /// Stable database object identity used by `DBNETWORKPATH` OID output.
    #[serde(default)]
    pub oid: String,
    /// Stable identity of the nested native `<Interface>` record.
    ///
    /// Older cmqttd repositories predate complete Network XML support, so
    /// restore allocates this field when it is absent.
    #[serde(default)]
    pub interface_oid: String,
    /// Network address.
    pub address: u8,
    /// Display name.
    pub name: String,
    /// Interface type as given to `DBCREATENET` (`Serial`/`Cni`/`Bridge`).
    pub iface_type: String,
    /// Interface address as given to `DBCREATENET`.
    pub iface_addr: String,
    /// Runtime state.
    #[serde(skip)]
    pub state: NetworkState,
    /// Volatile command retry count exposed by network `GET`/`SHOW`.
    ///
    /// Native C-Gate starts at two and permits the guarded Toolkit workflows
    /// to select zero with `SET //PROJECT/NET Retries 0`. The override is
    /// process-local: it is neither part of the durable project database nor
    /// retained across a runtime reset.
    #[serde(skip, default = "default_network_retries")]
    pub retries: u8,
    /// Database units keyed by address.
    pub units: HashMap<u8, Unit>,
    /// Original complete-Network XML submission order. Native OID lookup
    /// selects the final submitted Unit when multiple Units share one OID.
    /// Older modeled repositories fall back to address order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unit_xml_order: Vec<u8>,
    /// Durable Application creation order. Missing legacy metadata remains
    /// unknown; deterministic export fallback is not native history recovery.
    #[serde(default)]
    pub application_creation_order: ApplicationCreationOrder,
    /// One-based position in the project's native Network list (creation
    /// order); zero when unknown, as in older repositories. Native OID lookup
    /// walks Networks in this order, so a later Network's object wins.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub created_seq: u64,
    /// Physical bus units keyed by address.
    ///
    /// The mock keeps native layering: `DBADDSAFE` introduces a unit on
    /// both layers, database verbs (`DBSETSAFE`, PP sessions, `DBCOPYSAFE`,
    /// `DBDELETE`) touch only the database layer, and scalar `SET` moves
    /// only the physical layer — so a physical readdress leaves
    /// `database_unchanged` true for verification, exactly like native.
    /// Serials, PINGU/CHECKUNIT and `Units` snapshots observe only physical
    /// presence. Addressed `GET`/`SHOW` and TREE rows prefer physical data but
    /// fall back to durable units, matching native NEW UNIT; TREE's unit count
    /// remains physical. `DBGET`, `DBGETXML` and PP observe the database.
    #[serde(skip)]
    pub physical: HashMap<u8, Unit>,
    /// Live group levels keyed by (application, group).
    ///
    /// This is explicitly mock behavior, not native fidelity: levels apply
    /// instantly (no ramp timing emulation) so write-then-observe flows
    /// such as scene record can run end to end. Untouched groups read 0.
    #[serde(skip)]
    pub levels: HashMap<(u8, u8), u8>,
}

fn default_network_retries() -> u8 {
    2
}

impl Network {
    /// Return live Applications in recorded order, with a deterministic
    /// fallback for an explicitly unknown legacy prefix. This does not alter
    /// Application XML positions or the native duplicate-OID selection index.
    pub(crate) fn application_addresses_in_creation_order(
        &self,
        live: impl IntoIterator<Item = u8>,
    ) -> Vec<u8> {
        self.application_creation_order.ordered(live)
    }
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Next one-based native Network list position in `project`.
pub(crate) fn next_network_seq(project: &Project) -> u64 {
    project
        .networks
        .values()
        .map(|network| network.created_seq)
        .chain(
            project
                .tag_networks
                .values()
                .map(|network| network.created_seq),
        )
        .max()
        .unwrap_or(0)
        + 1
}

/// One project.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Project {
    /// Project name.
    pub name: String,
    /// Networks keyed by address.
    pub networks: HashMap<u8, Network>,
    /// Complete string-addressed database definitions. These never create or
    /// rebind a physical network, even when Address is a decimal byte.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tag_networks: BTreeMap<String, TagNetwork>,
}

/// Resolve the native bridge-network path from `start` to `end`.
///
/// Each Bridge network declares its near-side parent as
/// `<parent>/p/<interface-unit>`. C-Gate's path resolver applies the standard
/// bridge convention independently of that final interface component: each
/// route byte is the network address on the far side of the bridge. The
/// compact result therefore contains the network addresses crossed after
/// `start`, including `end`. Every transition also requires a unit at that
/// far-side network address in the source network database; native C-Gate
/// refuses a direction whose conventional bridge unit is absent. The C-Bus
/// source-route limit is six bridges.
pub fn network_path(project: &Project, start: u8, end: u8) -> Result<Vec<u8>, String> {
    if !project.networks.contains_key(&start) || !project.networks.contains_key(&end) {
        return Err("network not found".to_string());
    }
    if start == end {
        return Ok(Vec::new());
    }

    fn chain(project: &Project, start: u8) -> Result<Vec<u8>, String> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut current = start;
        loop {
            if !seen.insert(current) {
                return Err("bridge topology contains a cycle".to_string());
            }
            result.push(current);
            let network = project
                .networks
                .get(&current)
                .ok_or_else(|| "bridge parent network not found".to_string())?;
            if !network.iface_type.eq_ignore_ascii_case("Bridge") {
                break;
            }
            let parts = network
                .iface_addr
                .trim_matches('/')
                .split('/')
                .collect::<Vec<_>>();
            let [parent, marker, child] = parts.as_slice() else {
                return Err(format!(
                    "network {current} has malformed Bridge interface address"
                ));
            };
            let parent = parent
                .parse::<u8>()
                .map_err(|_| format!("network {current} has invalid Bridge parent"))?;
            let _interface_unit = child
                .parse::<u8>()
                .map_err(|_| format!("network {current} has invalid Bridge interface unit"))?;
            if !marker.eq_ignore_ascii_case("p") || parent == current {
                return Err(format!(
                    "network {current} has inconsistent Bridge interface address"
                ));
            }
            if !project.networks.contains_key(&parent) {
                return Err(format!(
                    "network {current} references missing parent {parent}"
                ));
            }
            current = parent;
        }
        Ok(result)
    }

    let from_start = chain(project, start)?;
    let from_end = chain(project, end)?;
    let end_positions = from_end
        .iter()
        .enumerate()
        .map(|(index, address)| (*address, index))
        .collect::<HashMap<_, _>>();
    let Some((start_lca, end_lca)) =
        from_start
            .iter()
            .enumerate()
            .find_map(|(start_index, address)| {
                end_positions
                    .get(address)
                    .copied()
                    .map(|end_index| (start_index, end_index))
            })
    else {
        return Err("networks do not share a bridge root".to_string());
    };

    let mut path = from_start[1..=start_lca].to_vec();
    path.extend(from_end[..end_lca].iter().rev().copied());
    if path.len() > 6 {
        return Err("network path exceeds six bridges".to_string());
    }

    let mut source = start;
    for destination in &path {
        if !project.networks[&source].units.contains_key(destination) {
            return Err(format!(
                "network {source} has no bridge unit at address {destination}"
            ));
        }
        source = *destination;
    }
    Ok(path)
}

/// One database level (or NetVar) created via `DBADDSAFE`.
///
/// Native `DBADDSAFE` sets `Level/Address` but leaves `Level/Value` NULL
/// (the caller initializes it with `DBSETSAFE !oid/Value`, otherwise the
/// native SQLite constraint fails at save); `DBGETXML` on the parent
/// group reports the `<Group>`/`<NetVar>` document of `<Level
/// Value="n"><TagName>t</TagName></Level>` rows that tag resolution
/// parses. Only this evidenced shape is modeled: no other level fields
/// are claimed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DbLevel {
    /// Issued object identity (`!oid` addressing).
    pub oid: String,
    /// Parent group path exactly as given to `DBADDSAFE`.
    pub parent: String,
    /// Level selector/address byte.
    pub address: u8,
    /// Tag name.
    pub tag: String,
    /// Admitted typed byte projection; absent for NULL or a retained raw value.
    pub value: Option<u8>,
    /// Nonempty raw scalar tail under an associated numeric Level owner.
    /// This is not a numeric control projection or complete XML admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_value: Option<String>,
    /// True for `NetVar` records (different document root, no Value init).
    pub netvar: bool,
}

impl DbLevel {
    fn effective_value(&self) -> Option<String> {
        self.raw_value
            .clone()
            .or_else(|| self.value.map(|value| value.to_string()))
    }
}

/// Auxiliary XML data in a cmqttd repository snapshot. Fresh DBSETXML
/// replacements discard unmodeled namespace, comment and processing-instruction
/// additions; a captured save/load path also stages empty Level TagsDLT nodes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct DbXmlExtras {
    /// Prefix-to-URI declarations needed by retained extension markup.
    pub namespaces: BTreeMap<String, String>,
    /// Qualified namespaced attributes on the modeled object root.
    pub attributes: BTreeMap<String, String>,
    /// Direct comments, processing instructions and namespaced child elements.
    pub children: Vec<String>,
    /// A captured same-OID Application Level whose saved XML gains an empty
    /// TagsDLT node only when the project is next loaded.
    #[serde(default, skip_serializing_if = "is_false")]
    pub saved_level_tags_pending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DbXmlKind {
    Level,
    NetVar,
    Group,
    Application,
    Network,
}

impl DbXmlKind {
    fn element(self) -> &'static str {
        match self {
            Self::Level => "Level",
            Self::NetVar => "NetVar",
            Self::Group => "Group",
            Self::Application => "Application",
            Self::Network => "Network",
        }
    }
}

#[derive(Debug, Clone)]
struct ParsedDbXmlObject {
    kind: DbXmlKind,
    oid: String,
    tag: String,
    address: u8,
    value: Option<u8>,
    interface: Option<ParsedDbXmlInterface>,
    units: Vec<ParsedDbXmlUnit>,
    children: Vec<ParsedDbXmlObject>,
    extras: DbXmlExtras,
    /// Owned-model Application/Group Description (#75). Empty text is
    /// normalized to absent, matching the scalar blank-reads-401 rule.
    description: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedDbXmlUnit {
    oid: String,
    address: u8,
    fields: HashMap<String, String>,
    pp_fields: BTreeSet<String>,
    pp_values: BTreeMap<String, String>,
    document: String,
}

#[derive(Debug, Clone)]
struct ParsedDbXmlInterface {
    oid: String,
    interface_type: String,
    interface_address: String,
    extras: DbXmlExtras,
}

#[derive(Debug, Clone)]
struct DbXmlTarget {
    project: String,
    path: String,
    parent: String,
    kind: DbXmlKind,
    oid: String,
}

/// A typed database object created without its compulsory address/name.
///
/// Native `DBADD` and same-database `DBCOPY` deliberately create objects in
/// this incomplete state and return an OID.  Callers then populate fields by
/// OID with `DBSET`.  Keeping the record independently of the address maps is
/// essential: using a made-up address would make the object visible through
/// a path before native C-Gate considers it addressable and would prevent two
/// incomplete siblings from coexisting.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DbPendingObject {
    /// Fresh database identity returned by the creating command.
    pub oid: String,
    /// Project which owns the object.  OIDs are resolved in selected-project
    /// context because project copies can retain identities.
    pub project: String,
    /// Address or OID of the destination parent.
    pub parent: String,
    /// Native element type (`Network`, `Unit`, `Application`, ...).
    pub element: String,
    /// Fields assigned before the object becomes addressable.
    pub fields: HashMap<String, String>,
    /// Canonical address after all compulsory fields have been supplied.
    pub path: Option<String>,
    /// Position in a complete Network's repeated-OID Application list.
    /// Native OID lookup selects the last submitted record, independently
    /// of its numeric Address. Old repositories retain address ordering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xml_order: Option<u16>,
}

/// Project-scoped database side tables, keyed without the project name so a
/// snapshot can be restored under the same or another project.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct ProjectTables {
    unit_documents: HashMap<String, String>,
    unit_pp_fields: HashMap<String, BTreeSet<String>>,
    #[serde(default)]
    unit_pp_values: HashMap<String, BTreeMap<String, String>>,
    db_xml_extras: HashMap<String, DbXmlExtras>,
    db_fields: HashMap<String, String>,
    objects: BTreeSet<String>,
    db_levels: Vec<DbLevel>,
    db_pending: Vec<DbPendingObject>,
    /// OID-addressed field rows (`!oid/...`) for the project's identities.
    /// Archives predate this field; only saved-project images carry it.
    #[serde(default)]
    oid_fields: HashMap<String, String>,
}

/// A project's database as of its last `PROJECT SAVE`.
///
/// Owned build-2001 captures show that DBSETXML and DBSET change only the
/// loaded project: the project file is unchanged until `PROJECT SAVE`, and
/// `PROJECT CLOSE` followed by `PROJECT LOAD` restores the saved tree,
/// whatever `tag-autosave` is set to. The image is what CLOSE restores.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedProjectImage {
    project: Project,
    tables: ProjectTables,
}

/// In-memory C-Gate server.
#[derive(Clone)]
pub struct Server {
    access: AccessLevel,
    allow_programming: bool,
    projects: HashMap<String, Project>,
    current: Option<String>,
    /// Closed networks whose project was selected after the network already
    /// existed. Native C-Gate exposes these object trees as `error`; freshly
    /// created, never reselected local objects remain `new` until activation.
    activated_networks: HashSet<(String, u8)>,
    /// Projects currently started by `PROJECT START`; `PROJECT LIST` reports
    /// them as `state=started` and every other loaded project as `stopped`.
    started_projects: HashSet<String>,
    /// Set when the last command reached the unknown-verb fallback.
    last_command_unknown: bool,
    /// Projects unloaded by `PROJECT CLOSE`. They stay in the repository
    /// model but leave `PROJECT LIST` until loaded or used again.
    unloaded_projects: HashSet<String>,
    /// Creation dates for `PROJECT DIR ALL` rows, recorded by `PROJECT NEW`.
    project_created: HashMap<String, String>,
    /// Volatile runtime application/group objects created by `CGL IMPORT`,
    /// keyed by `//PROJECT/net/app[/group]`. Native import reports an object
    /// as created when either this layer or the tag database lacked it, so a
    /// project reload makes existing objects reportable again.
    pub(crate) cgl_runtime: HashSet<String>,
    /// Command-session number used only in native timestamped event
    /// envelopes. TCP frontends set and clear it around each dispatch.
    command_session: Option<u64>,
    events: VecDeque<String>,
    events_lost: bool,
    max_events: usize,
    /// Opaque `DBSETSAFE`/`DBSETXML` field store by full path.
    db_fields: HashMap<String, String>,
    /// Last accepted complete native Unit XML, keyed by selected project and
    /// stable unit OID. Project copies retain OIDs, so both parts are needed
    /// to keep later edits isolated to the selected copy.
    /// Known scalar and PP values are projected from current model state on
    /// read; unmodeled elements, attributes, comments and ordering remain in
    /// this template so DBSETXML round trips do not discard metadata.
    unit_documents: HashMap<String, String>,
    /// Parameter names represented as top-level `<PP Name=... Value=.../>`
    /// rows in each project-scoped unit document. A deterministic set keeps repository
    /// serialization byte-stable across otherwise unchanged restarts.
    unit_pp_fields: HashMap<String, BTreeSet<String>>,
    unit_pp_values: HashMap<String, BTreeMap<String, String>>,
    /// Whether configured-project DLT tags were imported without an
    /// ambiguous pre-existing Group that may have intentionally cleared them.
    saved_project_group_dlt_labels_complete: bool,
    /// Opaque namespaced metadata for complete non-Unit DBSETXML objects,
    /// keyed by selected project and stable object OID.
    db_xml_extras: HashMap<String, DbXmlExtras>,
    /// Objects created via `DBADDSAFE` (unit paths and level OID paths).
    objects: std::collections::HashSet<String>,
    /// OIDs issued for `Level`/`NetVar` creation, resolvable via `!oid/OID`.
    known_oids: std::collections::HashSet<String>,
    /// Native build 2001 invalidates an OID lookup after deleting one of two
    /// units sharing that OID. The surviving addressed Unit remains readable;
    /// a project reload reconstructs the OID index from the saved tree.
    invalidated_unit_oid_lookups: HashSet<(String, String)>,
    /// Database levels by internal record key (`DBADDSAFE ... Level/NetVar
    /// ...` records). A native-style project copy can retain the same OID in
    /// more than one project, so duplicate identities use composite keys and
    /// are resolved through selected-project context.
    db_levels: HashMap<String, DbLevel>,
    /// Incomplete typed objects created by legacy DBADD/DBCOPY.  These are
    /// durable and remain OID-addressable across daemon restart.
    db_pending: HashMap<String, DbPendingObject>,
    /// Programming locks (`PP LOCK name address`).
    locks: HashMap<String, String>,
    /// Open programming sessions (`PP START name lock`).
    sessions: HashMap<String, PpSession>,
    /// Runtime-only native PROGRAMMER queues. C-Gate does not persist these
    /// across daemon restart and neither does cmqttd.
    programmers: HashMap<String, Programmer>,
    /// Native C-Gate lists programmers in creation order. Keys are normalized
    /// for its case-insensitive name matching while each record retains the
    /// caller's spelling for JSON output.
    programmer_order: Vec<String>,
    /// Next process-unique PROGRAMMER identity.
    next_programmer_serial: u64,
    /// Volatile native-style deployment queue. This never enters cmqttd's
    /// durable JSON database and is empty after daemon restart.
    deploy_queue: Vec<DeploymentEntry>,
    /// Optional unit-specification directory for catalogue-backed
    /// sessions (native C-Gate serves its catalogue the same way).
    unitspec_dir: Option<PathBuf>,
    /// Parsed specifications by unit type (`None` = absent/unreadable,
    /// cached so failing lookups are not re-parsed per command).
    spec_cache: HashMap<String, Option<Vec<unitspec::SpecParam>>>,
    /// Optional parsed `cbusunits.xml`; failures are cached until the native
    /// `PP RELOAD_CATALOG` invalidation command.
    catalog_cache: Option<Result<unitspec::Catalog, String>>,
    /// Last successfully encoded command for application-family commands.
    application_state: HashMap<String, String>,
    /// Mutable CONFIG values (global keys and object-qualified keys).
    config_values: HashMap<String, String>,
    /// General advisory locks (`LOCK`/`UNLOCK`), separate from PP locks.
    advisory_locks: std::collections::HashSet<String>,
    /// Human-readable label attached by `SESSION_ID TAG`.
    session_tag: Option<String>,
    /// Named scene snapshots recorded by `SCENE RECORD`.
    scene_snapshots: HashMap<String, Vec<(String, u8)>>,
    /// Two-phase shutdown state used by `SHUTDOWN`/`CONFIRM`.
    pending_exit: Option<ExitRequest>,
    /// Last `PROJECT SAVE` image of each project. A project without an image
    /// (never saved, or created by a verb with no captured save boundary)
    /// is left unchanged by `PROJECT CLOSE`.
    saved_projects: HashMap<String, SavedProjectImage>,
    /// Named in-memory database snapshots used by `DBSAVE`/`DBLOAD`.
    database_files: HashMap<String, Project>,
    /// Complete typed Unit XML stored with each internal project snapshot,
    /// keyed by snapshot name and unit OID. Project names are omitted so a
    /// restore can choose a new destination name without losing metadata.
    database_file_unit_documents: HashMap<String, HashMap<String, String>>,
    /// `<PP>` field ownership stored alongside internal project snapshots.
    database_file_unit_pp_fields: HashMap<String, HashMap<String, BTreeSet<String>>>,
    database_file_unit_pp_values: HashMap<String, HashMap<String, BTreeMap<String, String>>>,
    /// Namespaced complete-object metadata stored with internal snapshots.
    database_file_db_xml_extras: HashMap<String, HashMap<String, DbXmlExtras>>,
    /// Project-scoped typed-object field rows stored with internal snapshots.
    database_file_db_fields: HashMap<String, HashMap<String, String>>,
    /// Project-scoped typed object path/OID membership stored with snapshots.
    database_file_objects: HashMap<String, BTreeSet<String>>,
    /// Level and NetVar records stored with internal project snapshots.
    database_file_db_levels: HashMap<String, Vec<DbLevel>>,
    /// Typed object identities and hierarchy stored with project snapshots.
    database_file_db_pending: HashMap<String, Vec<DbPendingObject>>,
    /// Server-side files addressed by the private `FILE` command family.
    file_store: HashMap<String, Vec<u8>>,
    /// Unix modification seconds for virtual FILE entries. Kept separately
    /// so the established byte-map state representation remains migratable.
    file_modified: HashMap<String, i64>,
    /// DALI commissioning-session snapshots saved against a gateway OID.
    /// Active sessions remain endpoint state; only an explicit `DALI SESSION
    /// SAVE` enters this durable repository map.
    dali_saved_sessions: HashMap<String, serde_json::Value>,
    /// Active C-Gate ACCESS rows. Password-bearing rows retain only a digest.
    access_entries: Vec<access::AccessEntry>,
    /// Whether an operator has explicitly installed or changed address-based
    /// admission policy. Legacy/untouched repositories remain reachable
    /// through Docker/NAT until this is true.
    access_admission_enforced: bool,
    /// Sandboxed ACCESS SAVE/LOAD snapshots in the cmqttd repository.
    access_snapshots: HashMap<String, Vec<access::AccessEntry>>,
    /// Address-admission mode captured alongside each ACCESS snapshot.
    access_snapshot_admission: HashMap<String, bool>,
    /// cmqttd routes non-`cmqttd:` PROJECT ARCHIVE/RESTORE names to native
    /// Schneider containers in its FILE namespace. The mock keeps its
    /// process-local snapshot store for every name.
    native_project_archives: bool,
}

impl Server {
    /// Remove volatile network retry preparation from a database-shaped
    /// project clone. Ordinary selection and rename retain live state; only
    /// copy/archive/file-load/database-snapshot boundaries call this helper.
    pub(crate) fn reset_project_retries(project: &mut Project) {
        for network in project.networks.values_mut() {
            network.retries = default_network_retries();
        }
    }

    /// New server with the given interface role.
    pub fn new(access: AccessLevel) -> Self {
        Self {
            access,
            allow_programming: false,
            projects: HashMap::new(),
            current: None,
            activated_networks: HashSet::new(),
            started_projects: HashSet::new(),
            last_command_unknown: false,
            unloaded_projects: HashSet::new(),
            project_created: HashMap::new(),
            cgl_runtime: HashSet::new(),
            command_session: None,
            events: VecDeque::new(),
            events_lost: false,
            max_events: DEFAULT_MAX_EVENTS,
            db_fields: HashMap::new(),
            unit_documents: HashMap::new(),
            unit_pp_fields: HashMap::new(),
            unit_pp_values: HashMap::new(),
            saved_project_group_dlt_labels_complete: false,
            db_xml_extras: HashMap::new(),
            objects: std::collections::HashSet::new(),
            known_oids: std::collections::HashSet::new(),
            invalidated_unit_oid_lookups: HashSet::new(),
            db_levels: HashMap::new(),
            db_pending: HashMap::new(),
            locks: HashMap::new(),
            sessions: HashMap::new(),
            programmers: HashMap::new(),
            programmer_order: Vec::new(),
            deploy_queue: Vec::new(),
            next_programmer_serial: 1,
            unitspec_dir: None,
            spec_cache: HashMap::new(),
            catalog_cache: None,
            application_state: HashMap::new(),
            config_values: HashMap::new(),
            advisory_locks: std::collections::HashSet::new(),
            session_tag: None,
            scene_snapshots: HashMap::new(),
            pending_exit: None,
            saved_projects: HashMap::new(),
            database_files: HashMap::new(),
            database_file_unit_documents: HashMap::new(),
            database_file_unit_pp_fields: HashMap::new(),
            database_file_unit_pp_values: HashMap::new(),
            database_file_db_xml_extras: HashMap::new(),
            database_file_db_fields: HashMap::new(),
            database_file_objects: HashMap::new(),
            database_file_db_levels: HashMap::new(),
            database_file_db_pending: HashMap::new(),
            file_store: HashMap::new(),
            file_modified: HashMap::new(),
            dali_saved_sessions: HashMap::new(),
            access_entries: access::default_access_entries(),
            access_admission_enforced: false,
            access_snapshots: HashMap::new(),
            access_snapshot_admission: HashMap::new(),
            native_project_archives: false,
        }
    }

    /// Serve native `.zip`/`.gz`/raw PROJECT ARCHIVE and RESTORE names from
    /// the controlled FILE namespace (see `native_archive`). `cmqttd:` names
    /// keep the internal snapshot store.
    pub fn with_native_project_archives(mut self) -> Self {
        self.native_project_archives = true;
        self
    }

    /// Point sessions at a unit-specification directory (mirrors native
    /// catalogue service; enables spec-backed INFO and default seeding).
    pub fn with_unitspec_dir(mut self, dir: PathBuf) -> Self {
        self.unitspec_dir = Some(dir);
        self
    }

    /// Parsed specification for a unit type, if a directory is configured
    /// and the file loads (cached, including failures).
    fn spec_for(&mut self, unit_type: &str) -> Option<Vec<unitspec::SpecParam>> {
        let dir = self.unitspec_dir.clone()?;
        if let Some(cached) = self.spec_cache.get(unit_type) {
            return cached.clone();
        }
        // Catalogue aliases such as DIMDN4F have no `<type>.xml`; use the
        // specification every catalogue revision of that type names.
        let parsed = unitspec::load_spec(&dir, unit_type).ok().or_else(|| {
            let catalog = self.catalog().ok()?;
            let names = catalog
                .entries
                .iter()
                .filter(|entry| entry.unit_type.eq_ignore_ascii_case(unit_type))
                .map(|entry| entry.unit_spec_name.as_str())
                .collect::<BTreeSet<_>>();
            let [name] = names.into_iter().collect::<Vec<_>>()[..] else {
                return None;
            };
            unitspec::load_spec(&dir, name.strip_suffix(".xml")?).ok()
        });
        self.spec_cache
            .insert(unit_type.to_string(), parsed.clone());
        parsed
    }

    fn catalog(&mut self) -> Result<unitspec::Catalog, String> {
        if let Some(cached) = &self.catalog_cache {
            return cached.clone();
        }
        let loaded = self
            .unitspec_dir
            .as_deref()
            .ok_or_else(|| "Unit catalogue directory is not configured".to_string())
            .and_then(unitspec::load_catalog);
        self.catalog_cache = Some(loaded.clone());
        loaded
    }

    fn pp_default_raw(
        spec: &[unitspec::SpecParam],
        values: &HashMap<String, String>,
    ) -> Vec<Option<u8>> {
        let mut raw = vec![Some(0); 2048];
        for parameter in spec {
            let Ok(layout) = unitspec::ParameterLayout::for_param(parameter) else {
                continue;
            };
            let Some(value) = values
                .get(&parameter.name)
                .map(String::as_str)
                .or_else(|| parameter.get("DefaultValue"))
            else {
                continue;
            };
            let (start, count) = layout.logical_range();
            let Some(end) = start.checked_add(count) else {
                continue;
            };
            if end > 65_536 {
                continue;
            }
            if raw.len() < end {
                raw.resize(end, Some(0));
            }
            let mut bytes = raw[start..end]
                .iter()
                .map(|value| value.unwrap_or(0))
                .collect::<Vec<_>>();
            if layout.encode_into(parameter, value, &mut bytes).is_ok() {
                for (index, byte) in bytes.into_iter().enumerate() {
                    raw[start + index] = Some(byte);
                }
            }
        }
        raw
    }

    /// Grant programming-lock rights (operator-provisioned handle).
    pub fn with_programming(mut self, allow: bool) -> Self {
        self.allow_programming = allow;
        self
    }

    /// Read the session-selected project.
    ///
    /// Hub plumbing: a shared `Server` serves many sessions, but project
    /// selection is session state, so transports swap each connection's
    /// selection in and out around its own commands.
    pub fn current_project(&self) -> Option<String> {
        self.current.clone()
    }

    /// Restore the session-selected project (hub plumbing).
    pub fn set_current_project(&mut self, project: Option<String>) {
        self.current = project;
    }

    /// Set the native command-session number for the next synchronous
    /// dispatch. Transport frontends clear it after draining command events;
    /// direct model callers use the bounded `cmd0` fallback.
    pub fn set_command_session(&mut self, session: Option<u64>) {
        self.command_session = session;
    }

    fn broadcast_event_line(&self, source: &str, text: &str) -> String {
        let session = self.command_session.unwrap_or(0);
        let timestamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
        format!("#e# {timestamp} 703 cmd{session} - broadcast_event {source} {text}")
    }

    /// Service-ready greeting.
    pub fn greeting() -> &'static str {
        "201 Service ready"
    }

    fn push_event(&mut self, line: String) {
        // Server-side overflow policy: the triggering event is dropped, a
        // single overflow marker is retained, and `events_lost` is set without
        // blocking command handling on a full queue.
        if self.events.len() >= self.max_events {
            self.events_lost = true;
            if !self.events.iter().any(|e| e == EVENT_OVERFLOW) {
                self.events.push_back(EVENT_OVERFLOW.to_string());
            }
            return;
        }
        self.events.push_back(line);
    }

    /// Override the event-queue bound (default `DEFAULT_MAX_EVENTS`).
    /// Primarily a test hook for overflow behaviour.
    pub fn set_max_events(&mut self, max: usize) {
        self.max_events = max.max(1);
    }

    /// Drain queued events.
    pub fn drain_events(&mut self) -> Vec<String> {
        std::mem::take(&mut self.events).into_iter().collect()
    }

    /// Whether events were lost to overflow.
    pub fn events_lost(&self) -> bool {
        self.events_lost
    }

    fn current_project_mut(&mut self) -> Option<&mut Project> {
        let name = self.current.clone()?;
        self.projects.get_mut(&name)
    }

    /// Handle one raw client line, returning the reply.
    ///
    /// A tagless line yields an untagged `400` reply (see
    /// [`format_response`]); every other reply echoes the client tag.
    pub fn handle(&mut self, line: &str) -> Response {
        let response = self.handle_command(line);
        if response.status < 400 {
            self.rebuild_oid_index_after(line);
        }
        response
    }

    /// Native C-Gate keeps one OID index per project. Decompiled build 2001
    /// rebuilds it after DBSET, DBSETSAFE, DBSETXML, DBCOPY, DBCOPYSAFE,
    /// DBCREATENET, PROJECT SAVE and project load; DBDELETE only removes the
    /// deleted object's key. The seeded owned probe confirms that an
    /// unrelated DBSET restores OID lookup after a delete.
    fn rebuild_oid_index_after(&mut self, line: &str) {
        let Ok(cmd) = parse_command(line) else {
            return;
        };
        let words = cmd
            .body
            .split_whitespace()
            .map(str::to_ascii_uppercase)
            .collect::<Vec<_>>();
        let project = match words.first().map(String::as_str) {
            Some("DBSET" | "DBSETSAFE" | "DBSETXML" | "DBCOPY" | "DBCOPYSAFE" | "DBCREATENET") => {
                self.current.clone()
            }
            Some("PROJECT") if words.get(1).map(String::as_str) == Some("SAVE") => cmd
                .body
                .split_whitespace()
                .nth(2)
                .map(str::to_string)
                .or_else(|| self.current.clone()),
            _ => None,
        };
        if let Some(project) = project {
            self.invalidated_unit_oid_lookups
                .retain(|(invalidated, _)| invalidated != &project);
        }
    }

    /// Dispatch on a shared model without sharing pending confirmations.
    pub fn handle_for_session(
        &mut self,
        line: &str,
        pending: &mut Option<ExitRequest>,
    ) -> Response {
        std::mem::swap(&mut self.pending_exit, pending);
        let response = self.handle(line);
        std::mem::swap(&mut self.pending_exit, pending);
        response
    }

    fn handle_command(&mut self, line: &str) -> Response {
        let previous = self.pending_exit.take();
        self.last_command_unknown = false;
        let cmd = match parse_command(line) {
            Ok(c) => c,
            Err(e) => {
                return Response {
                    tag: String::new(),
                    lines: Vec::new(),
                    final_text: format!("400 {e}"),
                    status: status::BAD_REQUEST,
                }
            }
        };
        // Config refuses the whole connection; Admin/Monitor deny by verb.
        if self.access == AccessLevel::Config {
            return err(
                &cmd.tag,
                status::CONNECTION_REFUSED,
                "421 Access refused for interface level",
            );
        }
        let upper = cmd.body.to_ascii_uppercase();
        let mut words: Vec<&str> = cmd.body.split_whitespace().collect();
        if words.is_empty() {
            return err(&cmd.tag, status::BAD_REQUEST, "400 Empty command");
        }
        // DBSET's native quoted field is one mK string, not a whitespace
        // token list. Decode the raw tail once, before pending/named/numeric
        // database routing. OID rewrites can then retain that single value
        // without unquoting it again. Other verbs and unquoted DBSET tails
        // keep their existing token contracts.
        let quoted_dbset_value = words
            .first()
            .filter(|verb| verb.eq_ignore_ascii_case("DBSET"))
            .and_then(|_| cmd.body.split_once(char::is_whitespace))
            .and_then(|(_, arguments)| arguments.trim_start().split_once(char::is_whitespace))
            .map(|(_, value)| value.trim())
            .filter(|value| value.starts_with('"') && value.ends_with('"'))
            .map(dequote_value);
        if let Some(value) = &quoted_dbset_value {
            words.truncate(2);
            words.push(value);
        }
        let upper_words = words
            .iter()
            .map(|word| word.to_ascii_uppercase())
            .collect::<Vec<_>>();
        let root = upper_words[0].as_str();
        if matches!(root, "SHUTDOWN" | "RESTART" | "CONFIRM") {
            if self.access == AccessLevel::Monitor {
                return err(&cmd.tag, 420, "420 Access denied.");
            }
            self.pending_exit = previous;
            return exit_command(&cmd.tag, root, words.len(), &mut self.pending_exit);
        }
        if matches!(root, "JPYTHON" | "=" | "WEB") {
            return unavailable_extension(&cmd.tag, root);
        }
        if root == "DBGETMETA" {
            return self.dbgetmeta(&cmd.tag, &words);
        }
        if matches!(root, "HELP" | "?") {
            return manual::topic_help(&cmd.tag, &upper_words[1..])
                .unwrap_or_else(|| err(&cmd.tag, 400, "400 Syntax Error."));
        }
        if let Some(response) = service::family_help::response(&cmd.tag, &words, &upper_words) {
            return response;
        }
        // These stateful families have command names in the generated manual
        // registry too. Route them before that generic metadata dispatcher so
        // the maintained native implementations cannot be shadowed by a
        // placeholder manual response.
        if starts_with(&upper, "PP") {
            return self.programming(&cmd.tag, &words);
        }
        if starts_with(&upper, "PROGRAMMER") {
            return self.programmer(&cmd.tag, &words, &cmd.body);
        }
        if starts_with(&upper, "DEPLOY_QUEUE") {
            return self.deploy_queue(&cmd.tag, &words);
        }
        if starts_with(&upper, "APPLICATIONS GET_CATALOG") {
            return service::applications_get_catalog(self, &cmd.tag, &words);
        }
        // Complete typed Application SAFE copies have their own staged owner.
        // All captured Unit/shared-OID and other tag routes still defer here.
        if words
            .first()
            .is_some_and(|verb| verb.eq_ignore_ascii_case("DBCOPYSAFE"))
        {
            if let Some(response) = self.try_copy_application_safe(&cmd.tag, &words, &cmd.body) {
                return response;
            }
        }
        if let Some(response) = self.tag_database_command(&cmd.tag, &words) {
            return response;
        }
        if let Some(response) = self.handle_manual_command(&cmd.tag, &words, &cmd.body) {
            return response;
        }
        match upper.as_str() {
            _ if eq_verb(&upper, "NOOP") => ok(&cmd.tag, vec![], "200 OK."),
            _ if eq_verb(&upper, "GET CGATE VERSION") => ok(
                &cmd.tag,
                vec!["C-Gate 3.4.0 (rust cbus-cgate 0.1.0)".to_string()],
                "200 OK",
            ),
            _ if starts_with(&upper, "PROJECT LIST") => self.project_list(&cmd.tag, &words),
            _ if starts_with(&upper, "PROJECT NEW") => {
                let response = self.project_new(&cmd.tag, &words);
                if response.status < 400 {
                    self.project_created.insert(
                        words[2].to_string(),
                        chrono::Local::now().format("%d/%m/%Y").to_string(),
                    );
                }
                response
            }
            _ if starts_with(&upper, "PROJECT USE") => self.project_use(&cmd.tag, &words),
            _ if starts_with(&upper, "PROJECT LOAD") => {
                let response = self.project_load(&cmd.tag, &words);
                // A server-file load replaces the project from that file.
                if response.status < 400 && words.len() == 4 {
                    self.mark_project_saved(words[2]);
                }
                response
            }
            _ if starts_with(&upper, "PROJECT CLOSE") => {
                let closed = words
                    .get(2)
                    .map(|name| (*name).to_string())
                    .or_else(|| self.current.clone());
                let response = self.project_close(&cmd.tag, &words);
                if let Some(name) = closed.filter(|_| response.status < 400) {
                    self.started_projects.remove(&name);
                    self.unloaded_projects.insert(name);
                }
                response
            }
            _ if starts_with(&upper, "PROJECT SAVE") => self.project_save(&cmd.tag, &words),
            _ if starts_with(&upper, "PROJECT DELETE") => {
                let response = self.project_delete(&cmd.tag, &words);
                if response.status < 400 {
                    self.saved_projects.remove(words[2]);
                    self.forget_project_lifecycle(words[2]);
                }
                response
            }
            // Copy, rename and restore have no captured unsaved-edit
            // boundary; the resulting project is treated as saved.
            _ if starts_with(&upper, "PROJECT COPY") => {
                let response = self.project_copy(&cmd.tag, &words);
                if response.status < 400 {
                    self.mark_project_saved(words[3]);
                }
                response
            }
            _ if starts_with(&upper, "PROJECT RENAME") => {
                let response = self.project_rename(&cmd.tag, &words);
                if response.status < 400 {
                    self.saved_projects.remove(words[2]);
                    self.mark_project_saved(words[3]);
                    self.move_project_lifecycle(words[2], words[3]);
                }
                response
            }
            _ if starts_with(&upper, "PROJECT DIR") => self.project_dir(&cmd.tag, &words),
            _ if starts_with(&upper, "PROJECT ARCHIVE") => self.project_archive(&cmd.tag, &words),
            _ if starts_with(&upper, "PROJECT RESTORE") => {
                let response = self.project_restore(&cmd.tag, &words);
                if response.status < 400 && words.len() == 4 {
                    self.mark_project_saved(words[2]);
                }
                response
            }
            _ if starts_with(&upper, "PROJECT REPAIR") => self.project_repair(&cmd.tag, &words),
            _ if starts_with(&upper, "REPOSITORY LIST") => self.repository_list(&cmd.tag, &words),
            _ if starts_with(&upper, "NET OPEN") => self.net_open(&cmd.tag, &words),
            _ if starts_with(&upper, "NET CLOSE") => self.net_close(&cmd.tag, &words),
            _ if starts_with(&upper, "NET SYNC") => self.net_sync(&cmd.tag, &words),
            _ if starts_with(&upper, "NET SYNCNEW") => self.net_syncnew(&cmd.tag, &words),
            _ if starts_with(&upper, "NET PINGU") => self.net_pingu(&cmd.tag, &words),
            _ if starts_with(&upper, "NET CHECKUNIT") => self.net_checkunit(&cmd.tag, &words),
            _ if starts_with(&upper, "NET UNRAVELUNIT") || starts_with(&upper, "NET UNRAVEL") => {
                self.net_unravel(&cmd.tag, &words)
            }
            _ if starts_with(&upper, "NET CLOCKS") => self.net_clocks(&cmd.tag, &words),
            _ if starts_with(&upper, "NET LIST_ALL") => self.net_list_all(&cmd.tag, &words),
            _ if starts_with(&upper, "NET LIST") => self.net_list(&cmd.tag, &words),
            _ if starts_with(&upper, "NET RENAME") => self.net_rename(&cmd.tag, &words),
            _ if starts_with(&upper, "NET SET_PROJECT_IDENTIFY") => {
                self.net_set_identity(&cmd.tag, &words, &cmd.body)
            }
            _ if starts_with(&upper, "NET STATE") => self.net_state(&cmd.tag, &words),
            _ if starts_with(&upper, "TREEXMLDETAIL")
                | starts_with(&upper, "TREEXML")
                | starts_with(&upper, "NET TREE")
                | starts_with(&upper, "TREE") =>
            {
                self.net_tree(&cmd.tag, &words)
            }
            _ if starts_with(&upper, "CALCULATOR TEST") => self.calculator(&cmd.tag, &words),
            _ if starts_with(&upper, "GET") => self.get(&cmd.tag, &words),
            _ if starts_with(&upper, "NET LOAD DB") => {
                if matches!(self.access, AccessLevel::Admin | AccessLevel::Monitor) {
                    err(&cmd.tag, status::ACCESS_DENIED, "420 Access denied")
                } else {
                    ok(&cmd.tag, vec![], "200 OK")
                }
            }
            _ if starts_with(&upper, "DBGET") || starts_with(&upper, "DBGETXML") => {
                self.dbget(&cmd.tag, &words)
            }
            _ if starts_with(&upper, "DBSETSAFE") || starts_with(&upper, "DBSETXML") => {
                self.dbset(&cmd.tag, &words)
            }
            _ if starts_with(&upper, "DBADDSAFE") => self.dbadd(&cmd.tag, &words),
            _ if starts_with(&upper, "DBCOPYSAFE") => {
                self.dbcopy_with_body(&cmd.tag, &words, &cmd.body)
            }
            _ if starts_with(&upper, "DBRENAMENETSAFE") => self.dbrename_net(&cmd.tag, &words),
            _ if starts_with(&upper, "DBDELETE") => self.dbdelete(&cmd.tag, &words),
            _ if starts_with(&upper, "DBVALIDATE") => self.dbvalidate(&cmd.tag, &words),
            _ if starts_with(&upper, "CGL IMPORT") => self.cgl_import(&cmd.tag, &words),
            _ if starts_with(&upper, "CGL EXPORT") => self.cgl_export(&cmd.tag, &words),
            _ if starts_with(&upper, "DBCREATENET") => self.dbcreate_net(&cmd.tag, &cmd.body),
            _ if starts_with(&upper, "SCENE") => err(
                &cmd.tag,
                status::UNAUTHORIZED,
                "401 Named SCENE commands are not supported",
            ),
            _ if is_lighting(&upper) => self.lighting(&cmd.tag, &words),
            _ if is_label_command(&upper) => self.lighting_label(&cmd.tag, &words),
            _ if starts_with(&upper, "TRIGGER EVENT") => self.trigger(&cmd.tag, &words),
            _ if starts_with(&upper, "TRIGGER INDICATORKILL") => {
                self.trigger_kill(&cmd.tag, &words)
            }
            _ if starts_with(&upper, "ENABLE SET") => self.enable_set(&cmd.tag, &words),
            _ if starts_with(&upper, "ENABLE REMOVE") => self.enable_remove(&cmd.tag, &words),
            _ if starts_with(&upper, "LABEL") => self.label_clear(&cmd.tag, &words),
            _ if starts_with(&upper, "SET") => self.scalar_set(&cmd.tag, &words),
            // Mock-only fixture verb (no native counterpart by design):
            // drop one physical-bus record so tests can stage
            // database-without-physical topologies.
            _ if starts_with(&upper, "MOCK BUS-DEL") => self.mock_bus_del(&cmd.tag, &words),
            _ if starts_with(&upper, "EVENT") || starts_with(&upper, "EVENTS") => {
                self.event_sub(&cmd.tag, &words)
            }
            _ if starts_with(&upper, "START_BACKGROUND_JOB") => {
                self.start_background_job(&cmd.tag, &words)
            }
            _ if eq_verb(&upper, "SEND") => self.send_literal(&cmd.tag, &words),
            _ if starts_with(&upper, "GETSTATE") => self.getstate(&cmd.tag, &words),
            _ if starts_with(&upper, "LOGIN") => self.login(&cmd.tag, &words),
            _ if eq_verb(&upper, "ID") => self.identify_unit(&cmd.tag, &words),
            _ if starts_with(&upper, "LOGOUT") => ok(&cmd.tag, vec![], "200 OK"),
            _ if starts_with(&upper, "QUIT") || starts_with(&upper, "EXIT") => Response {
                tag: cmd.tag.clone(),
                status: 204,
                lines: vec![],
                final_text: "204 Closing connection.".to_string(),
            },
            _ if eq_verb(&upper, "START_BACKGROUND_JOB")
                || starts_with(&upper, "START_BACKGROUND_JOB") =>
            {
                self.start_background_job(&cmd.tag, &words)
            }
            _ if eq_verb(&upper, "SEND") || starts_with(&upper, "SEND") => {
                self.send_literal(&cmd.tag, &words)
            }
            // Native C-Gate answers every unregistered verb with a bare
            // syntax error; Toolkit's TcgcMark relies on this as a marker.
            _ => {
                self.last_command_unknown = true;
                err(&cmd.tag, status::BAD_REQUEST, "400 Syntax Error.")
            }
        }
    }

    /// Whether the most recent command fell through to the unknown-verb
    /// reply. Native C-Gate gives unknown verbs the same `400 Syntax Error.`
    /// as malformed known ones, so tests use this to detect a missing
    /// dispatcher.
    pub fn last_command_unknown(&self) -> bool {
        self.last_command_unknown
    }

    /// Native `LOGIN` (C-Gate 3.4 handler `oT`): a bare query answers 210,
    /// a user and password answer 211. The mock keeps its configured access
    /// level rather than authenticating.
    fn login(&self, tag: &str, words: &[&str]) -> Response {
        let level = match self.access {
            AccessLevel::Program => "Program",
            AccessLevel::Admin => "Admin",
            AccessLevel::Monitor => "Monitor",
            AccessLevel::Config => "Connect",
        };
        match words.len() {
            1 => err(tag, 210, &format!("210 Access level: {level}")),
            2 => err(tag, status::BAD_REQUEST, "400 Syntax Error."),
            _ => err(tag, 211, &format!("211 Access level set to: {level}")),
        }
    }

    /// Native `ID <unit> <field>` (C-Gate 3.4 handler `nB`) reads the unit on
    /// the bus: one `300 p/<net>/<unit> <field>=<value>` line, or 521 when the
    /// unit cannot answer. The mock answers `type` and `version` from its
    /// physical inventory, plus the manufacturer when supplied and the native summary placeholder.
    fn identify_unit(&self, tag: &str, words: &[&str]) -> Response {
        let Some(address) = words.get(1).copied() else {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        };
        let not_found = || {
            err(
                tag,
                status::ABSENT,
                &format!("401 Bad object or device ID: {address} (Object not found )"),
            )
        };
        let unavailable = || err(tag, 521, "521 Unit unavailable: Identify failed.");
        let Some((project, net, unit)) = self.unit_of(address) else {
            return not_found();
        };
        let Some(network) = self
            .projects
            .get(&project)
            .and_then(|project| project.networks.get(&net))
        else {
            return not_found();
        };
        if !network.physical.contains_key(&unit) && !network.units.contains_key(&unit) {
            return not_found();
        }
        let field = identify_field(words);
        if field == "summary" {
            return identify_response(tag, net, unit, &field, "[not available]");
        }
        let physical = network.physical.get(&unit);
        let online = matches!(network.state, NetworkState::Open | NetworkState::Ok);
        let value = match (online, physical, field.as_str()) {
            (true, Some(found), "type") => &found.unit_type,
            (true, Some(found), "version") => &found.firmware,
            (true, Some(found), "manufacturer") => match found.fields.get("Manufacturer") {
                Some(name) if !name.trim().is_empty() => name,
                _ => return unavailable(),
            },
            _ => return unavailable(),
        };
        identify_response(tag, net, unit, &field, value)
    }

    /// Native `START_BACKGROUND_JOB <job-name>` (top-level `pf`, Clipsal
    /// level). Only `XmlToSqlTransformJob` is defined; the job's outcome is
    /// not reported through this reply and the mock runs no job.
    fn start_background_job(&self, tag: &str, words: &[&str]) -> Response {
        if matches!(self.access, AccessLevel::Admin | AccessLevel::Monitor) {
            return err(tag, status::ACCESS_DENIED, "420 Access denied.");
        }
        match words.get(1) {
            None => err(tag, status::BAD_REQUEST, "400 Syntax Error."),
            Some(job) if job.eq_ignore_ascii_case("XmlToSqlTransformJob") => {
                ok(tag, vec![], "200 OK.")
            }
            Some(_) => err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid parameter : The background job is not defined.",
            ),
        }
    }

    /// Native `SEND <network-id> <command>` (top-level `nK`, Program level):
    /// sends one literal CAL token to each matched network and answers
    /// `300 Response=<reply>`. The mock has no CAL responder: a closed
    /// network adds native `524 ... Command send error` before the empty
    /// response, and an open one answers with an empty response.
    fn send_literal(&self, tag: &str, words: &[&str]) -> Response {
        if matches!(self.access, AccessLevel::Admin | AccessLevel::Monitor) {
            return err(tag, status::ACCESS_DENIED, "420 Access denied.");
        }
        let (Some(object), Some(_command)) = (words.get(1), words.get(2)) else {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        };
        let (project, net) = split_network(object);
        let project = if project.is_empty() {
            self.current.clone().unwrap_or_default()
        } else {
            project
        };
        let network = net.parse::<u8>().ok().and_then(|net| {
            self.projects
                .get(&project)?
                .networks
                .get(&net)
                .map(|n| (net, n))
        });
        let Some((net, network)) = network else {
            return err(tag, status::UNAUTHORIZED, "401 Bad object or device ID.");
        };
        let lines = if network.state == NetworkState::Closed {
            vec![format!("524-//{project}/{net}: Command send error")]
        } else {
            Vec::new()
        };
        Response {
            tag: tag.to_string(),
            lines,
            final_text: "300 Response=".to_string(),
            status: 300,
        }
    }

    fn deny_new(&self) -> bool {
        self.access == AccessLevel::Monitor
    }

    /// Native `PROJECT LIST` (ProjectCommand `qt`): one `123` row per loaded
    /// project as `project=<name> state=<stopped|started>`, or
    /// `124 no projects found`. A closed project is unloaded and leaves the
    /// list until it is loaded or used again.
    fn project_list(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() > 2 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let mut names: Vec<&String> = self
            .projects
            .keys()
            .filter(|name| !self.unloaded_projects.contains(*name))
            .collect();
        names.sort();
        let rows = names
            .into_iter()
            .map(|name| {
                let state = if self.started_projects.contains(name) {
                    "started"
                } else {
                    "stopped"
                };
                format!("project={name} state={state}")
            })
            .collect();
        coded_rows(tag, 123, rows, 124, "no projects found")
    }

    fn forget_project_lifecycle(&mut self, name: &str) {
        self.started_projects.remove(name);
        self.unloaded_projects.remove(name);
        self.project_created.remove(name);
    }

    fn move_project_lifecycle(&mut self, src: &str, dst: &str) {
        if self.started_projects.remove(src) {
            self.started_projects.insert(dst.to_string());
        }
        if self.unloaded_projects.remove(src) {
            self.unloaded_projects.insert(dst.to_string());
        }
        if let Some(created) = self.project_created.remove(src) {
            self.project_created.insert(dst.to_string(), created);
        }
    }

    fn project_new(&mut self, tag: &str, words: &[&str]) -> Response {
        if self.deny_new() {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        if words.len() != 3 {
            return err(tag, status::BAD_REQUEST, "400 PROJECT NEW requires a name");
        }
        let name = words[2].to_string();
        if !valid_name(&name) {
            return err(tag, status::BAD_REQUEST, "400 Invalid project name");
        }
        if name.len() > 4
            && (name.as_bytes()[3] == b'-' || name.as_bytes()[3] == b' ')
            && name[..3]
                .parse::<u16>()
                .is_ok_and(|c| ENVELOPE_CODES.contains(&c))
        {
            // A coded name would spoof a status envelope in `PROJECT LIST`
            // bare payload lines.
            return err(tag, status::BAD_REQUEST, "400 Invalid project name");
        }
        if self.projects.contains_key(&name) {
            return err(tag, status::CONFLICT_EXISTS, "409 Project already exists");
        }
        self.projects.insert(
            name.clone(),
            Project {
                tag_networks: Default::default(),
                name: name.clone(),
                networks: HashMap::new(),
            },
        );
        self.invalidated_unit_oid_lookups
            .retain(|(project, _)| project != &name);
        self.current = Some(name.clone());
        // The name travels in the event so subscribed sessions (including
        // other connections) can identify what changed without a follow-up
        // query — the shape the native configuration stream relies on.
        self.push_event(format!("#e# project {name} created"));
        ok(tag, vec![], "200 OK.")
    }

    fn project_use(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() == 2 {
            // Native bare `PROJECT USE` reports the session project.
            return Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("123 project={}", self.current.as_deref().unwrap_or("null")),
                status: 123,
            };
        }
        if words.len() != 3 {
            // Names the invoked verb so the PROJECT LOAD alias does not
            // leak "PROJECT USE" into diagnostics.
            return err(
                tag,
                status::BAD_REQUEST,
                &format!(
                    "400 PROJECT {} requires a name",
                    words[1].to_ascii_uppercase()
                ),
            );
        }
        let name = words[2];
        let Some(project) = self.projects.get(name) else {
            return err(tag, status::NOT_FOUND, "404 Project not found");
        };
        self.activated_networks.extend(
            project
                .networks
                .keys()
                .map(|network| (name.to_string(), *network)),
        );
        self.current = Some(name.to_string());
        self.unloaded_projects.remove(name);
        ok(tag, vec![], "200 OK.")
    }

    fn project_load(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() == 2 {
            // Bare LOAD reloads the session project; only bare USE reports it.
            return if self.current.is_some() {
                ok(tag, vec![], "200 OK")
            } else {
                err(tag, status::NOT_FOUND, "404 No project selected")
            };
        }
        if words.len() <= 3 {
            let response = self.project_use(tag, words);
            // Owned build-2001 captures add empty Level TagsDLT nodes when a
            // saved nested Level is loaded, not when it is saved. This occurs
            // with both single and repeated Application OIDs.
            if response.status == status::OK && words.len() == 3 {
                self.materialize_loaded_nested_level_tags(words[2]);
                self.load_named_level_tags(words[2]);
                self.invalidated_unit_oid_lookups
                    .retain(|(project, _)| project != words[2]);
            }
            return response;
        }
        if words.len() != 4 || !valid_name(words[2]) || !valid_target(words[3]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PROJECT LOAD takes an optional project and server file",
            );
        }
        let Some(mut project) = self.database_files.get(words[3]).cloned() else {
            return err(tag, status::NOT_FOUND, "404 Project file not found");
        };
        Self::reset_project_retries(&mut project);
        project.name = words[2].to_string();
        self.projects.insert(words[2].to_string(), project);
        self.restore_unit_document_archive(words[3], words[2]);
        self.current = Some(words[2].to_string());
        self.unloaded_projects.remove(words[2]);
        self.invalidated_unit_oid_lookups
            .retain(|(project, _)| project != words[2]);
        ok(tag, vec![], "200 OK")
    }

    fn nested_level_oids(&self, project: &str) -> Vec<String> {
        self.db_pending
            .values()
            .filter(|object| {
                object.project == project && object.element == "Level" && object.path.is_some()
            })
            .map(|object| object.oid.clone())
            .collect()
    }

    fn save_nested_level_tags(&mut self, project: &str) {
        for oid in self.nested_level_oids(project) {
            self.db_xml_extras
                .entry(Self::unit_document_key(project, &oid))
                .or_default()
                .saved_level_tags_pending = true;
        }
    }

    fn materialize_loaded_nested_level_tags(&mut self, project: &str) {
        let nested = self
            .nested_level_oids(project)
            .into_iter()
            .collect::<HashSet<_>>();
        let mut oids = nested.clone();
        let mut associated_empty = HashSet::new();
        let mut plain_candidates = HashSet::new();
        // SAFE associated copies are plain typed Levels, not pending mirrors.
        // Their copied deferred marker must retain LOAD timing without changing
        // the existing typed NULL getter or creating another owner record.
        for level in self.db_levels.values().filter(|level| !level.netvar) {
            if self
                .network_of(&level.parent)
                .is_some_and(|(owner, number)| {
                    owner == project
                        && self.projects.get(project).is_some_and(|record| {
                            record
                                .tag_networks
                                .values()
                                .any(|tag| tag.database_network == Some(number))
                        })
                })
                && self
                    .db_xml_extras
                    .get(&Self::unit_document_key(project, &level.oid))
                    .is_some_and(|extras| extras.saved_level_tags_pending)
            {
                oids.insert(level.oid.clone());
                plain_candidates.insert(level.oid.clone());
                if self
                    .db_xml_extras
                    .get(&Self::unit_document_key(project, &level.oid))
                    .is_some_and(Self::associated_empty_level_copy_payload)
                {
                    associated_empty.insert(level.oid.clone());
                }
            }
        }
        for oid in oids {
            if let Some(extras) = self
                .db_xml_extras
                .get_mut(&Self::unit_document_key(project, &oid))
            {
                if extras.saved_level_tags_pending {
                    // Gate only the new plain-Level sweep with the strict
                    // retained-XML classifier. Unsupported PI/comment/
                    // namespaced/BOM/attributed/nonempty payloads keep their
                    // exact extras and deferred marker atomically; the older
                    // nested policy stays on its existing timing.
                    if plain_candidates.contains(&oid)
                        && !nested.contains(&oid)
                        && !associated_empty.contains(&oid)
                    {
                        continue;
                    }
                    extras.saved_level_tags_pending = false;
                    // Only the proved associated empty subset receives
                    // semantic deduplication. Preserve source whitespace and
                    // leave other owners/payloads on their existing policy.
                    let has_admitted_empty =
                        associated_empty.contains(&oid) && !extras.children.is_empty();
                    if !has_admitted_empty
                        && !extras
                            .children
                            .iter()
                            .any(|child| child.starts_with("<TagsDLT"))
                    {
                        extras.children.push("<TagsDLT/>".to_string());
                    }
                }
            }
        }
    }

    fn project_close(&mut self, tag: &str, words: &[&str]) -> Response {
        // Native CLOSE unloads the project; its next LOAD reads the file
        // written by the last PROJECT SAVE, discarding unsaved edits.
        if let Some(name) = words
            .get(2)
            .map(|name| (*name).to_string())
            .or_else(|| self.current.clone())
        {
            self.revert_project_to_saved(&name);
            let prefix = format!("//{name}/");
            self.cgl_runtime.retain(|path| !path.starts_with(&prefix));
        }
        self.current = None;
        ok(tag, vec![], "200 OK")
    }

    fn project_save(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() > 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PROJECT SAVE takes an optional name",
            );
        }
        if let Some(name) = words.get(2) {
            if !self.projects.contains_key(*name) {
                return err(tag, status::NOT_FOUND, "404 Project not found");
            }
        } else if self.current.is_none() {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        }
        let project = words
            .get(2)
            .copied()
            .or(self.current.as_deref())
            .expect("validated project")
            .to_string();
        if let Some(error) = self.named_tag_save_error(&project) {
            return err(tag, 408, &format!("408 Operation failed: {error}"));
        }
        self.save_named_level_tags(&project);
        self.save_nested_level_tags(&project);
        self.mark_project_saved(&project);
        ok(tag, vec![], "200 OK")
    }

    fn project_delete(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        if self.deny_new() {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        let name = words[2];
        let Some(project) = self.projects.remove(name) else {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Operation failed: Unable to delete file",
            );
        };
        let project_oids: HashSet<String> = project
            .networks
            .values()
            .flat_map(|network| {
                std::iter::once(network.oid.clone())
                    .chain(std::iter::once(network.interface_oid.clone()))
                    .chain(network.units.values().map(|unit| unit.oid.clone()))
            })
            .collect();
        let project_oids = project_oids
            .into_iter()
            .chain(Self::tag_network_oids(&project))
            .collect();
        self.delete_project_prefix(name, project_oids);
        self.invalidated_unit_oid_lookups
            .retain(|(project, _)| project != name);
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
        self.push_event(format!("#e# project {name} deleted"));
        ok(tag, vec![], "200 OK.")
    }

    fn project_copy(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        if self.deny_new() {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        let (src, dst) = (words[2], words[3]);
        let Some(project) = self.projects.get(src) else {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Operation failed: Copy failed: Source project not found",
            );
        };
        if !valid_project_copy_name(dst) {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Operation failed: Invalid new project name",
            );
        }
        if self.projects.contains_key(dst) {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Operation failed: Copy failed: Destination project already exists",
            );
        }
        let mut copy = project.clone();
        Self::reset_project_retries(&mut copy);
        copy.name = dst.to_string();
        self.projects.insert(dst.to_string(), copy);
        // A copy duplicates database state, not just the project record.
        self.duplicate_prefix(&format!("//{src}"), &format!("//{dst}"));
        self.duplicate_unit_document_project(src, dst);
        self.duplicate_db_xml_extras_project(src, dst);
        self.push_event(format!("#e# project {src} copied to {dst}"));
        ok(tag, vec![], "200 OK.")
    }

    /// Duplicate `db_fields`/`objects` keys under a new project prefix
    /// (project copy semantics), with the same boundary as moves.
    fn duplicate_prefix(&mut self, from: &str, to: &str) {
        let slash = format!("{from}/");
        let extra_fields: Vec<(String, String)> = self
            .db_fields
            .iter()
            .filter_map(|(k, v)| {
                if *k == from {
                    Some((to.to_string(), v.clone()))
                } else {
                    k.strip_prefix(&slash)
                        .map(|rest| (format!("{to}/{rest}"), v.clone()))
                }
            })
            .collect();
        self.db_fields.extend(extra_fields);
        let extra_objects: Vec<String> = self
            .objects
            .iter()
            .filter_map(|k| {
                if k == from {
                    Some(to.to_string())
                } else {
                    k.strip_prefix(&slash).map(|rest| format!("{to}/{rest}"))
                }
            })
            .collect();
        self.objects.extend(extra_objects);
        // Native repository copies retain database OIDs. Store a duplicate
        // level under an internal composite key so both loaded projects can
        // resolve the shared OID through their own selected-project context.
        let extra_levels: Vec<DbLevel> = self
            .db_levels
            .values()
            .filter_map(|level| {
                let rest = if level.parent == from {
                    String::new()
                } else {
                    level.parent.strip_prefix(&slash)?.to_string()
                };
                let parent = if rest.is_empty() {
                    to.to_string()
                } else {
                    format!("{to}/{rest}")
                };
                Some(DbLevel {
                    oid: level.oid.clone(),
                    parent,
                    address: level.address,
                    tag: level.tag.clone(),
                    value: level.value,
                    raw_value: level.raw_value.clone(),
                    netvar: level.netvar,
                })
            })
            .collect();
        for level in extra_levels {
            let base = format!("{}@{}", level.oid, level.parent);
            let mut key = base.clone();
            let mut suffix = 1_u64;
            while self.db_levels.contains_key(&key) {
                key = format!("{base}#{suffix}");
                suffix += 1;
            }
            self.objects.insert(format!("!{}", level.oid));
            self.db_levels.insert(key, level);
        }
        let source_project = from.trim_start_matches('/');
        let destination_project = to.trim_start_matches('/');
        let pending = self
            .db_pending
            .values()
            .filter(|object| object.project == source_project)
            .cloned()
            .collect::<Vec<_>>();
        for mut object in pending {
            object.project = destination_project.to_string();
            if object.parent == from {
                object.parent = to.to_string();
            } else if let Some(rest) = object.parent.strip_prefix(&format!("{from}/")) {
                object.parent = format!("{to}/{rest}");
            }
            if let Some(path) = object.path.as_mut() {
                if *path == from {
                    *path = to.to_string();
                } else if let Some(rest) = path.strip_prefix(&format!("{from}/")) {
                    *path = format!("{to}/{rest}");
                }
            }
            self.insert_db_pending_object(object);
        }
    }

    // A complete Network can contain repeated-OID leaf Applications. Keep
    // the legacy project/OID key for its first record and give every sibling
    // a stable path suffix so JSON persistence cannot merge them.
    fn insert_db_pending_object(&mut self, object: DbPendingObject) {
        let base = format!("{}\u{1f}{}", object.project, object.oid);
        let key = if self
            .db_pending
            .get(&base)
            .is_some_and(|existing| existing.path != object.path)
        {
            format!("{base}\u{1e}{}", object.path.as_deref().unwrap_or_default())
        } else {
            base
        };
        self.db_pending.insert(key, object);
    }

    fn unit_document_key(project: &str, oid: &str) -> String {
        format!("{project}\u{1f}{oid}")
    }

    // Complete Network documents can contain distinct Units with the same
    // native OID. Keep their XML shape and PP ownership by address; the
    // legacy OID key remains readable for repositories written before this
    // path-specific representation.
    fn addressed_unit_document_key(project: &str, oid: &str, address: u8) -> String {
        format!("{project}\u{1f}{oid}\u{1e}{address}")
    }

    fn stored_unit_document_key(&self, project: &str, oid: &str, address: u8) -> String {
        let addressed = Self::addressed_unit_document_key(project, oid, address);
        if self.unit_documents.contains_key(&addressed)
            || self.unit_pp_fields.contains_key(&addressed)
            || self.unit_pp_values.contains_key(&addressed)
        {
            addressed
        } else {
            Self::unit_document_key(project, oid)
        }
    }

    /// Programming values are separate from scalar database identity. Legacy
    /// named PP rows remain readable; identity values lost by older stores
    /// cannot be recovered by interpreting their metadata as device bytes.
    fn stored_unit_pp_values(&self, project: &str, unit: &Unit) -> BTreeMap<String, String> {
        let key = self.stored_unit_document_key(project, &unit.oid, unit.address);
        let mut values = BTreeMap::new();
        if let Some(names) = self.unit_pp_fields.get(&key) {
            for name in names {
                if !DB_XML_UNIT_SCALARS.contains(&name.as_str())
                    && !matches!(name.as_str(), "Type" | "Version")
                {
                    if let Some(value) = unit.fields.get(name) {
                        values.insert(name.clone(), value.clone());
                    }
                }
            }
        }
        if let Some(stored) = self.unit_pp_values.get(&key) {
            values.extend(stored.clone());
        }
        values
    }

    /// Replace one unit's PP namespace without replacing its database scalars.
    fn replace_unit_pp_values(
        &mut self,
        project: &str,
        oid: &str,
        address: u8,
        values: Vec<(String, String)>,
    ) {
        let key = self.stored_unit_document_key(project, oid, address);
        self.unit_pp_fields.insert(
            key.clone(),
            values.iter().map(|(name, _)| name.clone()).collect(),
        );
        self.unit_pp_values
            .insert(key, values.into_iter().collect());
    }

    fn remove_unit_document_metadata(&mut self, project: &str, oid: &str, address: u8) {
        let addressed = Self::addressed_unit_document_key(project, oid, address);
        self.unit_documents.remove(&addressed);
        self.unit_pp_fields.remove(&addressed);
        self.unit_pp_values.remove(&addressed);
        // Older repositories use the OID-only key. Keep it if a surviving
        // Unit with this OID still has no address-keyed metadata.
        let legacy_is_used = self.projects.get(project).is_some_and(|record| {
            record
                .networks
                .values()
                .flat_map(|network| network.units.values())
                .any(|unit| {
                    if unit.oid != oid {
                        return false;
                    }
                    let key = Self::addressed_unit_document_key(project, oid, unit.address);
                    !self.unit_documents.contains_key(&key)
                        && !self.unit_pp_fields.contains_key(&key)
                        && !self.unit_pp_values.contains_key(&key)
                })
        });
        if !legacy_is_used {
            let legacy = Self::unit_document_key(project, oid);
            self.unit_documents.remove(&legacy);
            self.unit_pp_fields.remove(&legacy);
            self.unit_pp_values.remove(&legacy);
        }
    }

    fn duplicate_unit_document_project(&mut self, source: &str, destination: &str) {
        let prefix = format!("{source}\u{1f}");
        let documents = self
            .unit_documents
            .iter()
            .filter_map(|(key, value)| {
                key.strip_prefix(&prefix)
                    .map(|oid| (Self::unit_document_key(destination, oid), value.clone()))
            })
            .collect::<Vec<_>>();
        self.unit_documents.extend(documents);
        let pp_fields = self
            .unit_pp_fields
            .iter()
            .filter_map(|(key, value)| {
                key.strip_prefix(&prefix)
                    .map(|oid| (Self::unit_document_key(destination, oid), value.clone()))
            })
            .collect::<Vec<_>>();
        self.unit_pp_fields.extend(pp_fields);
        let pp_values = self
            .unit_pp_values
            .iter()
            .filter_map(|(key, value)| {
                key.strip_prefix(&prefix)
                    .map(|oid| (Self::unit_document_key(destination, oid), value.clone()))
            })
            .collect::<Vec<_>>();
        self.unit_pp_values.extend(pp_values);
    }

    fn duplicate_db_xml_extras_project(&mut self, source: &str, destination: &str) {
        let prefix = format!("{source}\u{1f}");
        let extras = self
            .db_xml_extras
            .iter()
            .filter_map(|(key, value)| {
                key.strip_prefix(&prefix)
                    .map(|oid| (Self::unit_document_key(destination, oid), value.clone()))
            })
            .collect::<Vec<_>>();
        self.db_xml_extras.extend(extras);
    }

    fn remap_unit_document_project(&mut self, source: &str, destination: &str) {
        let prefix = format!("{source}\u{1f}");
        let document_keys = self
            .unit_documents
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        for key in document_keys {
            if let Some(value) = self.unit_documents.remove(&key) {
                let oid = key.strip_prefix(&prefix).expect("matched prefix");
                self.unit_documents
                    .insert(Self::unit_document_key(destination, oid), value);
            }
        }
        let pp_keys = self
            .unit_pp_fields
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        for key in pp_keys {
            if let Some(value) = self.unit_pp_fields.remove(&key) {
                let oid = key.strip_prefix(&prefix).expect("matched prefix");
                self.unit_pp_fields
                    .insert(Self::unit_document_key(destination, oid), value);
            }
        }

        let pp_value_keys = self
            .unit_pp_values
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        for key in pp_value_keys {
            if let Some(value) = self.unit_pp_values.remove(&key) {
                let oid = key.strip_prefix(&prefix).expect("matched prefix");
                self.unit_pp_values
                    .insert(Self::unit_document_key(destination, oid), value);
            }
        }
    }

    fn remap_db_xml_extras_project(&mut self, source: &str, destination: &str) {
        let prefix = format!("{source}\u{1f}");
        let keys = self
            .db_xml_extras
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        for key in keys {
            if let Some(value) = self.db_xml_extras.remove(&key) {
                let oid = key.strip_prefix(&prefix).expect("matched prefix");
                self.db_xml_extras
                    .insert(Self::unit_document_key(destination, oid), value);
            }
        }
    }

    /// Remove all durable database records owned by one project while
    /// retaining shared OIDs that still belong to a native-style copy.
    fn delete_project_prefix(&mut self, project: &str, project_oids: HashSet<String>) {
        let project_oids = project_oids
            .into_iter()
            .chain(self.named_project_oid(project).map(str::to_string))
            .collect::<HashSet<_>>();
        let exact = format!("//{project}");
        let prefix = format!("{exact}/");
        self.db_fields
            .retain(|key, _| key != &exact && !key.starts_with(&prefix));
        self.objects
            .retain(|key| key != &exact && !key.starts_with(&prefix));
        let unit_prefix = format!("{project}\u{1f}");
        self.unit_documents
            .retain(|key, _| !key.starts_with(&unit_prefix));
        self.unit_pp_fields
            .retain(|key, _| !key.starts_with(&unit_prefix));
        self.unit_pp_values
            .retain(|key, _| !key.starts_with(&unit_prefix));
        self.db_xml_extras
            .retain(|key, _| !key.starts_with(&unit_prefix));

        let level_oids: HashSet<String> = self
            .db_levels
            .values()
            .filter(|level| level.parent == exact || level.parent.starts_with(&prefix))
            .map(|level| level.oid.clone())
            .collect();
        self.db_levels
            .retain(|_, level| level.parent != exact && !level.parent.starts_with(&prefix));

        let pending_oids = self
            .db_pending
            .values()
            .filter(|object| object.project == project)
            .map(|object| object.oid.clone())
            .collect::<HashSet<_>>();
        self.db_pending
            .retain(|_, object| object.project != project);

        let removed_oids: HashSet<String> = project_oids
            .union(&level_oids)
            .cloned()
            .chain(pending_oids)
            .collect();
        for oid in removed_oids {
            let object_in_use = self.projects.values().any(|project| {
                self.named_project_oid(&project.name) == Some(oid.as_str())
                    || Self::tag_network_oids(project).contains(&oid)
                    || project.networks.values().any(|network| {
                        network.oid == oid
                            || network.interface_oid == oid
                            || network.units.values().any(|unit| unit.oid == oid)
                    })
            });
            let level_in_use = self.db_levels.values().any(|level| level.oid == oid);
            let pending_in_use = self.db_pending.values().any(|object| object.oid == oid);
            if !object_in_use && !level_in_use && !pending_in_use {
                self.known_oids.remove(&oid);
                self.objects.remove(&format!("!{oid}"));
                let oid_prefix = format!("!{oid}/");
                self.db_fields
                    .retain(|key, _| key != &format!("!{oid}") && !key.starts_with(&oid_prefix));
            }
        }
        for values in self.scene_snapshots.values_mut() {
            values.retain(|(address, _)| address != &exact && !address.starts_with(&prefix));
        }
        self.scene_snapshots.retain(|_, values| !values.is_empty());
    }

    /// Native `PROJECT RENAME source destination`.
    fn project_rename(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PROJECT RENAME requires a source and destination",
            );
        }
        if self.deny_new() {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        let (src, dst) = (words[2], words[3]);
        if !valid_name(dst) {
            return err(tag, status::BAD_REQUEST, "400 Invalid project name");
        }
        let Some(mut project) = self.projects.remove(src) else {
            return err(tag, status::NOT_FOUND, "404 Project not found");
        };
        if self.projects.contains_key(dst) {
            self.projects.insert(src.to_string(), project);
            return err(tag, status::CONFLICT_EXISTS, "409 Project already exists");
        }
        project.name = dst.to_string();
        self.projects.insert(dst.to_string(), project);
        if self.current.as_deref() == Some(src) {
            self.current = Some(dst.to_string());
        }
        // Database keys travel with the project; otherwise field reads
        // under the new path miss while stale old-path entries leak.
        self.remap_prefix(&format!("//{src}"), &format!("//{dst}"));
        self.remap_unit_document_project(src, dst);
        self.remap_db_xml_extras_project(src, dst);
        self.invalidated_unit_oid_lookups = self
            .invalidated_unit_oid_lookups
            .drain()
            .map(|(project, oid)| {
                if project == src {
                    (dst.to_string(), oid)
                } else {
                    (project, oid)
                }
            })
            .collect();
        self.push_event(format!("#e# project {dst} renamed"));
        ok(tag, vec![], "200 OK.")
    }

    /// Native `PROJECT DIR [ALL]` (ProjectCommand `qr`): one `123` row per
    /// repository project, `124 no projects found` when empty. `ALL` merges
    /// every repository and adds `repository=`, `creationDate=` and
    /// `description=` to each entry. The mock has one XML-style repository
    /// and keeps no project descriptions, so `description=` is empty.
    fn project_dir(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() > 3
            || words
                .get(2)
                .is_some_and(|word| !word.eq_ignore_ascii_case("ALL"))
        {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PROJECT DIR takes only optional ALL",
            );
        }
        let all = words.len() == 3;
        let mut names: Vec<&String> = self.projects.keys().collect();
        names.sort();
        let rows = names
            .into_iter()
            .map(|name| {
                if all {
                    let created = self
                        .project_created
                        .get(name)
                        .map(String::as_str)
                        .unwrap_or_default();
                    format!("project={name} repository=XML creationDate={created} description=")
                } else {
                    format!("project={name}")
                }
            })
            .collect();
        coded_rows(tag, 123, rows, 124, "no projects found")
    }

    /// Native `PROJECT ARCHIVE name server-path`, backed by the model's
    /// process-local database snapshot store.
    fn project_archive(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 || !valid_name(words[2]) || !valid_target(words[3]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PROJECT ARCHIVE requires a project and server path",
            );
        }
        if self.native_project_archives && !words[3].starts_with("cmqttd:") {
            return native_archive::archive(self, tag, words[2], words[3]);
        }
        let Some(mut project) = self.projects.get(words[2]).cloned() else {
            return err(tag, status::NOT_FOUND, "404 Project not found");
        };
        Self::reset_project_retries(&mut project);
        let archive = words[3].to_string();
        self.database_files.insert(archive.clone(), project);
        self.archive_unit_documents(words[2], &archive);
        ok(tag, vec![], "200 OK.")
    }

    /// Native `PROJECT RESTORE name server-path` from the process-local
    /// archive store.
    fn project_restore(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 || !valid_name(words[2]) || !valid_target(words[3]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PROJECT RESTORE requires a project and server path",
            );
        }
        if self.native_project_archives && !words[3].starts_with("cmqttd:") {
            return native_archive::restore(self, tag, words[2], words[3]);
        }
        if self.projects.contains_key(words[2]) {
            return err(tag, status::CONFLICT_EXISTS, "409 Project already exists");
        }
        let Some(mut project) = self.database_files.get(words[3]).cloned() else {
            return err(tag, status::NOT_FOUND, "404 No such archived project");
        };
        Self::reset_project_retries(&mut project);
        project.name = words[2].to_string();
        self.projects.insert(words[2].to_string(), project);
        self.restore_unit_document_archive(words[3], words[2]);
        ok(tag, vec![], "200 OK.")
    }

    /// Collect a project's side tables with project-relative keys.
    fn project_tables(&self, project: &str) -> ProjectTables {
        let prefix = format!("{project}\u{1f}");
        let strip = |key: &String| key.strip_prefix(&prefix).map(str::to_string);
        let unit_documents = self
            .unit_documents
            .iter()
            .filter_map(|(key, value)| strip(key).map(|oid| (oid, value.clone())))
            .collect();
        let unit_pp_fields = self
            .unit_pp_fields
            .iter()
            .filter_map(|(key, value)| strip(key).map(|oid| (oid, value.clone())))
            .collect();
        let unit_pp_values = self
            .unit_pp_values
            .iter()
            .filter_map(|(key, value)| strip(key).map(|oid| (oid, value.clone())))
            .collect();
        let db_xml_extras = self
            .db_xml_extras
            .iter()
            .filter_map(|(key, value)| strip(key).map(|oid| (oid, value.clone())))
            .collect();

        let prefix = format!("//{project}");
        let slash = format!("{prefix}/");
        let db_fields = self
            .db_fields
            .iter()
            .filter(|(path, _)| *path == &prefix || path.starts_with(&slash))
            .map(|(path, value)| (path.clone(), value.clone()))
            .collect();
        let project_oids = self.active_db_oids(project);
        let objects = self
            .objects
            .iter()
            .filter(|path| {
                *path == &prefix
                    || path.starts_with(&slash)
                    || path.starts_with(&format!("{prefix}-"))
                    || path
                        .strip_prefix('!')
                        .is_some_and(|oid| project_oids.contains(oid))
            })
            .cloned()
            .collect();
        let mut db_levels = self
            .db_levels
            .values()
            .filter(|level| level.parent == prefix || level.parent.starts_with(&slash))
            .cloned()
            .collect::<Vec<_>>();
        db_levels
            .sort_by(|a, b| (&a.parent, &a.oid, a.address).cmp(&(&b.parent, &b.oid, b.address)));
        let mut db_pending = self
            .db_pending
            .values()
            .filter(|object| object.project == project)
            .cloned()
            .collect::<Vec<_>>();
        db_pending.sort_by(|a, b| (&a.oid, &a.path, &a.parent).cmp(&(&b.oid, &b.path, &b.parent)));
        let oid_fields = self
            .db_fields
            .iter()
            .filter(|(key, _)| {
                key.strip_prefix('!')
                    .map(|rest| rest.split('/').next().unwrap_or(rest))
                    .is_some_and(|oid| project_oids.contains(oid))
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        ProjectTables {
            unit_documents,
            unit_pp_fields,
            unit_pp_values,
            db_xml_extras,
            db_fields,
            objects,
            db_levels,
            db_pending,
            oid_fields,
        }
    }

    fn archive_unit_documents(&mut self, project: &str, archive: &str) {
        let tables = self.project_tables(project);
        let archive = archive.to_string();
        self.database_file_unit_documents
            .insert(archive.clone(), tables.unit_documents);
        self.database_file_unit_pp_fields
            .insert(archive.clone(), tables.unit_pp_fields);
        self.database_file_unit_pp_values
            .insert(archive.clone(), tables.unit_pp_values);
        self.database_file_db_xml_extras
            .insert(archive.clone(), tables.db_xml_extras);
        self.database_file_db_fields
            .insert(archive.clone(), tables.db_fields);
        self.database_file_objects
            .insert(archive.clone(), tables.objects);
        self.database_file_db_levels
            .insert(archive.clone(), tables.db_levels);
        self.database_file_db_pending
            .insert(archive, tables.db_pending);
    }

    fn restore_unit_document_archive(&mut self, archive: &str, project: &str) {
        let source = self
            .database_files
            .get(archive)
            .map(|record| record.name.clone())
            .unwrap_or_else(|| project.to_string());
        let tables = ProjectTables {
            unit_documents: self
                .database_file_unit_documents
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            unit_pp_fields: self
                .database_file_unit_pp_fields
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            unit_pp_values: self
                .database_file_unit_pp_values
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            db_xml_extras: self
                .database_file_db_xml_extras
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            db_fields: self
                .database_file_db_fields
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            objects: self
                .database_file_objects
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            db_levels: self
                .database_file_db_levels
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            db_pending: self
                .database_file_db_pending
                .get(archive)
                .cloned()
                .unwrap_or_default(),
            oid_fields: HashMap::new(),
        };
        self.apply_project_tables(&source, project, tables);
    }

    /// Merge snapshot side tables into `project`, remapping `//source` paths.
    fn apply_project_tables(&mut self, source: &str, project: &str, tables: ProjectTables) {
        let source_prefix = format!("//{source}");
        let destination_prefix = format!("//{project}");
        let remap = |path: &str| {
            path.strip_prefix(&source_prefix)
                .map(|suffix| format!("{destination_prefix}{suffix}"))
                .unwrap_or_else(|| path.to_string())
        };
        self.unit_documents.extend(
            tables
                .unit_documents
                .into_iter()
                .map(|(oid, value)| (Self::unit_document_key(project, &oid), value)),
        );
        self.unit_pp_fields.extend(
            tables
                .unit_pp_fields
                .into_iter()
                .map(|(oid, value)| (Self::unit_document_key(project, &oid), value)),
        );
        self.unit_pp_values.extend(
            tables
                .unit_pp_values
                .into_iter()
                .map(|(oid, value)| (Self::unit_document_key(project, &oid), value)),
        );
        self.db_xml_extras.extend(
            tables
                .db_xml_extras
                .into_iter()
                .map(|(oid, value)| (Self::unit_document_key(project, &oid), value)),
        );
        if let Some(oid) = self.named_project_oid(project).map(str::to_string) {
            self.known_oids.insert(oid.clone());
            self.objects.insert(format!("!{oid}"));
        }
        self.db_fields.extend(
            tables
                .db_fields
                .into_iter()
                .map(|(path, value)| (remap(&path), value)),
        );
        self.db_fields.extend(tables.oid_fields);
        self.objects
            .extend(tables.objects.iter().map(|path| remap(path)));
        for mut level in tables.db_levels {
            level.parent = remap(&level.parent);
            self.known_oids.insert(level.oid.clone());
            let base = format!("{project}\u{1f}{}", level.oid);
            let mut key = base.clone();
            let mut suffix = 1_u64;
            while self.db_levels.contains_key(&key) {
                key = format!("{base}#{suffix}");
                suffix += 1;
            }
            self.db_levels.insert(key, level);
        }
        for mut object in tables.db_pending {
            object.project = project.to_string();
            object.parent = remap(&object.parent);
            object.path = object.path.as_deref().map(remap);
            self.known_oids.insert(object.oid.clone());
            self.insert_db_pending_object(object);
        }
    }

    /// Record `project` as saved: `PROJECT CLOSE` later restores this image.
    pub(crate) fn mark_project_saved(&mut self, project: &str) {
        let Some(mut record) = self.projects.get(project).cloned() else {
            return;
        };
        Self::reset_project_retries(&mut record);
        // The configured-interface shell kept after DBNEW has no database
        // identity and is never part of a saved tree.
        record.networks.retain(|_, network| !network.oid.is_empty());
        for network in record.networks.values_mut() {
            network.state = NetworkState::Closed;
            network.physical.clear();
            network.levels.clear();
        }
        let tables = self.project_tables(project);
        self.saved_projects.insert(
            project.to_string(),
            SavedProjectImage {
                project: record,
                tables,
            },
        );
    }

    /// Treat every loaded project as saved (fresh or pre-image repositories).
    pub(crate) fn mark_all_projects_saved(&mut self) {
        let names = self.projects.keys().cloned().collect::<Vec<_>>();
        for name in names {
            self.mark_project_saved(&name);
        }
    }

    /// Discard unsaved database edits, as native `PROJECT CLOSE` does by
    /// unloading the project. Runtime network state (open/closed, retries,
    /// physical inventory and live levels) is not database state and is
    /// retained for every Network that exists in the saved tree.
    fn revert_project_to_saved(&mut self, name: &str) {
        let Some(image) = self.saved_projects.get(name).cloned() else {
            return;
        };
        let Some(current) = self.projects.remove(name) else {
            return;
        };
        let project_oids: HashSet<String> = current
            .networks
            .values()
            .flat_map(|network| {
                std::iter::once(network.oid.clone())
                    .chain(std::iter::once(network.interface_oid.clone()))
                    .chain(network.units.values().map(|unit| unit.oid.clone()))
            })
            .collect();
        let project_oids = project_oids
            .into_iter()
            .chain(Self::tag_network_oids(&current))
            .collect();
        // Scene snapshots are not part of the modeled saved tree.
        let scenes = std::mem::take(&mut self.scene_snapshots);
        self.delete_project_prefix(name, project_oids);
        self.scene_snapshots = scenes;
        let mut restored = image.project;
        restored.name = name.to_string();
        for (address, network) in &mut restored.networks {
            if let Some(live) = current.networks.get(address) {
                network.state = live.state;
                network.retries = live.retries;
                network.physical = live.physical.clone();
                network.levels = live.levels.clone();
            }
        }
        // Retain the non-database configured-interface shell, if any.
        for (address, network) in &current.networks {
            if network.oid.is_empty() && !restored.networks.contains_key(address) {
                restored.networks.insert(*address, network.clone());
            }
        }
        self.projects.insert(name.to_string(), restored);
        self.apply_project_tables(name, name, image.tables);
        self.invalidated_unit_oid_lookups
            .retain(|(project, _)| project != name);
    }

    /// Native `REPOSITORY LIST`: this mock models no server-side project
    /// repositories, so it answers the exact empty `124` reply the parser
    /// accepts for that case (documented — not a claim of repositories).
    fn repository_list(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 REPOSITORY LIST takes no arguments",
            );
        }
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: "124 no repositories found".to_string(),
            status: 124,
        }
    }

    fn project_repair(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PROJECT REPAIR requires a name",
            );
        }
        let Some(project) = self.projects.get(words[2]) else {
            return err(tag, status::NOT_FOUND, "404 Project not found");
        };
        // The SQLite repository rejects native repair; model it by name.
        if project.networks.is_empty() && words[2].ends_with("_SQLITE") {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Project repair not supported on SQLite repository",
            );
        }
        ok(tag, vec!["repaired=1".to_string()], "200 OK")
    }

    fn resolve_network_mut(&mut self, words: &[&str]) -> Result<(String, u8), Response> {
        if words.len() < 3 {
            return Err(err("", status::BAD_REQUEST, "400 Network address required"));
        }
        // Accept `//PROJECT/NET` or bare `NET`.
        let (project, net) = split_network(words[2]);
        let net: u8 = net
            .parse()
            .map_err(|_| err("", status::BAD_REQUEST, "400 Invalid network address"))?;
        Ok((project, net))
    }

    /// Create a closed database network in the current project.
    ///
    /// Mirrors native `DBCREATENET addr name Serial|Cni|Bridge iface-addr`
    /// (see `NativeDatabase.create_network`): networks come from the
    /// database layer, while `NET OPEN` only operates on existing ones.
    ///
    /// The name and interface address are dequoted like native
    /// `argsAsDequotedString`/`remainingArgsAsDequotedString`, so Toolkit's
    /// `dbcreatenet %s "%s" %s %s` form is accepted, and success answers
    /// `301 OID=<network oid>` like native C-Gate.
    fn dbcreate_net(&mut self, tag: &str, body: &str) -> Response {
        let tokens: Vec<&str> = body.split_whitespace().skip(1).collect();
        let Some((name, rest)) = dequoted_argument(&tokens[1.min(tokens.len())..]) else {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Missing parameter : name",
            );
        };
        if tokens.is_empty() {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Missing parameter : address",
            );
        }
        let Some((iface_type, rest)) = rest.split_first() else {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Missing parameter : type",
            );
        };
        let iface_addr = native_dequote(&rest.join(" "));
        let net: i64 = tokens[0].parse().unwrap_or(-1);
        if !(0..=255).contains(&net) {
            return err(tag, status::BAD_REQUEST, "400 Invalid network address");
        }
        if name.is_empty() {
            return err(tag, status::BAD_REQUEST, "400 Invalid network name");
        }
        let iface = iface_type.to_ascii_uppercase();
        if !matches!(iface.as_str(), "SERIAL" | "CNI" | "BRIDGE") {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Interface type must be Serial, Cni or Bridge",
            );
        }
        if iface_addr.is_empty() {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Missing parameter : interface-address",
            );
        }
        let Some(proj) = self.current_project_mut() else {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        };
        let net = net as u8;
        if proj.networks.contains_key(&net) {
            return err(tag, status::CONFLICT_EXISTS, "409 Network already exists");
        }
        let oid = fresh_oid();
        let created_seq = next_network_seq(proj);
        proj.networks.insert(
            net,
            Network {
                oid: oid.clone(),
                interface_oid: fresh_oid(),
                address: net,
                name,
                iface_type: iface_type.to_string(),
                iface_addr,
                state: NetworkState::Closed,
                retries: default_network_retries(),
                units: HashMap::new(),
                unit_xml_order: Vec::new(),
                application_creation_order: ApplicationCreationOrder::known(),
                created_seq,
                physical: HashMap::new(),
                levels: HashMap::new(),
            },
        );
        self.known_oids.insert(oid.clone());
        self.push_event(format!("#e# net {net} created"));
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("301 OID={oid}"),
            status: 301,
        }
    }

    fn net_open(&mut self, tag: &str, words: &[&str]) -> Response {
        let (project, net) = match self.resolve_network_mut(words) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return e;
            }
        };
        let current = self.current.clone().unwrap_or_default();
        if !project.is_empty() && project != current {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let Some(proj) = self.current_project_mut() else {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        };
        // Networks are created by DBCREATENET; OPEN never invents one.
        let Some(entry) = proj.networks.get_mut(&net) else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        entry.state = NetworkState::Open;
        self.push_event(format!("#e# net {net} open"));
        ok(tag, vec![], "200 OK")
    }

    fn net_close(&mut self, tag: &str, words: &[&str]) -> Response {
        let (project, net) = match self.resolve_network_mut(words) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return e;
            }
        };
        let current = self.current.clone().unwrap_or_default();
        if !project.is_empty() && project != current {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let Some(proj) = self.current_project_mut() else {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        };
        let Some(entry) = proj.networks.get_mut(&net) else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        entry.state = NetworkState::Closed;
        ok(tag, vec![], "200 OK")
    }

    fn net_sync(&mut self, tag: &str, words: &[&str]) -> Response {
        // `NET SYNC address [fast] [retries]`, mirroring the native client.
        if !(3..=5).contains(&words.len()) {
            return err(tag, status::BAD_REQUEST, "400 NET SYNC requires an address");
        }
        let mut tail = &words[3..];
        if tail.first().is_some_and(|w| w.eq_ignore_ascii_case("fast")) {
            tail = &tail[1..];
        }
        if let Some((&retries, rest)) = tail.split_first() {
            if !valid_byte(retries) || !rest.is_empty() {
                return err(tag, status::BAD_REQUEST, "400 Invalid sync argument");
            }
        }
        let (project, net) = match self.resolve_network_mut(words) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return e;
            }
        };
        let current = self.current.clone().unwrap_or_default();
        if !project.is_empty() && project != current {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let (addresses, at_list) = {
            let Some(proj) = self.current_project_mut() else {
                return err(tag, status::NOT_FOUND, "404 No project selected");
            };
            let Some(entry) = proj.networks.get_mut(&net) else {
                return err(tag, status::NOT_FOUND, "404 Network not found");
            };
            if entry.state == NetworkState::Closed {
                return err(tag, status::CONFLICT_STATE, "408 Network is closed");
            }
            entry.state = NetworkState::Ok;
            let mut addresses: Vec<u8> = entry.physical.keys().copied().collect();
            addresses.sort();
            let at_list = addresses
                .iter()
                .map(|address| address.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            (addresses, at_list)
        };
        self.push_event(format!("#e# net {net} sync ok"));
        // Toolkit's NetSync class (issue #166) matches the recovered
        // `120-Net Sync: started at`, `Unit error count: `, `Unit errors at: `
        // and `…units at` progress fragments. The owned runs
        // (docs/native-duplicate-discovery-acceptance.json and
        // rust/testdata/fixtures/native_cgate_unravel_cases.json) stream them
        // as `120-` rows and finish the reply on `200 OK.`; the model streams
        // the same captured row shapes over its own inventory. Rows that need
        // device identity or duplicate-MMI states (the `Serials found at
        // address …` / `address=<a> type=…` / DUPLICATE rows) have no model
        // channel and stay native/service-side.
        let stamp = chrono::Utc::now()
            .format("%a %b %e %H:%M:%S UTC %Y")
            .to_string();
        ok(
            tag,
            vec![
                format!("120-Net Sync: started at {stamp}"),
                format!("120-Net Sync: Unit count: {}", addresses.len()),
                format!("120-Net Sync: Units at: {at_list}"),
                "120-Net Sync: Unit error count: 0".to_string(),
                "120-Net Sync: Unit errors at: ".to_string(),
                format!("120-Net Sync: finished at {stamp}"),
                format!("120-Net Sync: Next Sync scheduled for {stamp}"),
            ],
            "200 OK.",
        )
    }

    fn net_state(&mut self, tag: &str, words: &[&str]) -> Response {
        let (project, net) = match self.resolve_network_mut(words) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return e;
            }
        };
        let selected = self.current.clone().unwrap_or_default();
        let resolved_project = if project.is_empty() {
            selected.clone()
        } else {
            project
        };
        let Some(proj) = self.projects.get(&resolved_project) else {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        };
        // Rendering also consults the server-wide durable object maps. Keep an
        // owned network snapshot so those reads cannot alias the project map,
        // and so one reply is internally consistent even as this method grows.
        let Some(entry) = proj.networks.get(&net).cloned() else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        let text = match entry.state {
            NetworkState::Closed => "closed",
            NetworkState::Open => "open",
            NetworkState::Syncing => "syncing",
            NetworkState::Ok => "ok",
        };
        ok(tag, vec![format!("state={text}")], "200 OK")
    }

    /// Native `TREE|TREEXML|TREEXMLDETAIL address [withsync ...]`
    /// (the `NET TREE` alias is also accepted).
    fn net_tree(&mut self, tag: &str, words: &[&str]) -> Response {
        let verb = words[0].to_ascii_uppercase();
        // `NET TREE addr` carries the target at words[2]; bare `TREE addr`
        // (and XML variants) carry it at words[1].
        let (target_index, xml, detail) = match verb.as_str() {
            "TREE" | "TREEXML" | "TREEXMLDETAIL" => (1, verb != "TREE", verb == "TREEXMLDETAIL"),
            _ => (2, false, false),
        };
        let Some(&target) = words.get(target_index) else {
            return err(tag, status::BAD_REQUEST, "400 Tree requires an address");
        };
        let strict_flags = xml || verb == "NET";
        if strict_flags {
            for flag in &words[target_index + 1..] {
                if !matches!(
                    flag.to_ascii_uppercase().as_str(),
                    "WITHSYNC" | "WITHPSYNC" | "WITHQSYNC"
                ) {
                    return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
                }
            }
        }
        let target_parts = target
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        if target.starts_with("//") && target_parts.len() == 1 {
            let unsupported = format!("Operation not supported by: {target}");
            if xml {
                return Response {
                    tag: tag.to_string(),
                    lines: vec![
                        "343-Begin XML Snippet".to_string(),
                        format!("402-{unsupported}"),
                    ],
                    final_text: "344 End XML Snippet".to_string(),
                    status: 344,
                };
            }
            return err(tag, 402, &format!("402 {unsupported}"));
        }
        let probe = ["TREE", "OP", target];
        let (project, net) = match self.resolve_network_mut(&probe) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return e;
            }
        };
        let selected = self.current.clone().unwrap_or_default();
        let resolved_project = if project.is_empty() {
            selected.clone()
        } else {
            project
        };
        let Some(proj) = self.projects.get(&resolved_project) else {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        };
        // Rendering also consults the server-wide durable object maps. Keep an
        // owned network snapshot so those reads cannot alias the project map,
        // and so one reply is internally consistent even as this method grows.
        let Some(entry) = proj.networks.get(&net).cloned() else {
            return err(
                tag,
                status::ABSENT,
                "401 Bad object or device ID: Network not found",
            );
        };
        fn byte_list(value: Option<&str>) -> Vec<u8> {
            let mut values = value
                .into_iter()
                .flat_map(|value| {
                    value
                        .split(|character: char| !character.is_ascii_digit())
                        .filter_map(|part| part.parse::<u8>().ok())
                })
                .collect::<Vec<_>>();
            values.sort_unstable();
            values.dedup();
            values
        }
        fn xml_text(value: &str) -> String {
            value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&apos;")
                .replace('\r', "&#13;")
                .replace('\n', "&#10;")
        }
        fn wire_text(value: &str) -> String {
            let mut escaped = String::with_capacity(value.len());
            for character in value.chars() {
                match character {
                    '\r' => escaped.push_str("\\r"),
                    '\n' => escaped.push_str("\\n"),
                    character if character.is_control() => {
                        use std::fmt::Write as _;
                        let _ = write!(escaped, "\\u{{{:x}}}", u32::from(character));
                    }
                    character => escaped.push(character),
                }
            }
            escaped
        }

        let state = match entry.state {
            NetworkState::Closed if entry.physical.is_empty() && entry.units.is_empty() => "new",
            NetworkState::Closed => "error",
            NetworkState::Open => "open",
            NetworkState::Syncing => "syncing",
            NetworkState::Ok => "ok",
        };
        // TREE reports database unit rows as well as physically observed
        // units, but its count remains the physical-presence count. This is
        // the native NEW UNIT behavior on a closed network.
        let physical_count = entry.physical.len();
        let addrs = entry
            .physical
            .keys()
            .chain(entry.units.keys())
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut groups = std::collections::BTreeMap::<u8, std::collections::BTreeSet<u8>>::new();
        for &(application, group) in entry.levels.keys() {
            groups.entry(application).or_default().insert(group);
        }
        let network_prefix = format!("//{resolved_project}/{net}/");
        for object in &self.objects {
            let Some(tail) = object.strip_prefix(&network_prefix) else {
                continue;
            };
            let parts = tail.split('/').collect::<Vec<_>>();
            match parts.as_slice() {
                [application] => {
                    if let Ok(application) = application.parse::<u8>() {
                        groups.entry(application).or_default();
                    }
                }
                [application, group] => {
                    if let (Ok(application), Ok(group)) =
                        (application.parse::<u8>(), group.parse::<u8>())
                    {
                        groups.entry(application).or_default().insert(group);
                    }
                }
                _ => {}
            }
        }
        for level in self.db_levels.values() {
            let Some(tail) = level.parent.strip_prefix(&network_prefix) else {
                continue;
            };
            let parts = tail.split('/').collect::<Vec<_>>();
            if let [application, group] = parts.as_slice() {
                if let (Ok(application), Ok(group)) =
                    (application.parse::<u8>(), group.parse::<u8>())
                {
                    groups.entry(application).or_default().insert(group);
                }
            }
        }
        for field in self.db_fields.keys() {
            let Some(tail) = field.strip_prefix(&network_prefix) else {
                continue;
            };
            let parts = tail.split('/').collect::<Vec<_>>();
            match parts.as_slice() {
                [application, _field_name] => {
                    if let Ok(application) = application.parse::<u8>() {
                        groups.entry(application).or_default();
                    }
                }
                [application, group, _field_name] => {
                    if let (Ok(application), Ok(group)) =
                        (application.parse::<u8>(), group.parse::<u8>())
                    {
                        groups.entry(application).or_default().insert(group);
                    }
                }
                _ => {}
            }
        }
        for address in &addrs {
            let physical = entry.physical.get(address);
            let database = entry.units.get(address);
            let applications = [
                physical
                    .and_then(|unit| unit.fields.get("Application"))
                    .or_else(|| database.and_then(|unit| unit.fields.get("Application"))),
                physical
                    .and_then(|unit| unit.fields.get("Application2"))
                    .or_else(|| database.and_then(|unit| unit.fields.get("Application2"))),
            ]
            .into_iter()
            .flatten()
            .filter_map(|application| application.parse::<u8>().ok())
            .collect::<Vec<_>>();
            let widget_groups = byte_list(
                physical
                    .and_then(|unit| unit.fields.get("WidgetGroups"))
                    .or_else(|| database.and_then(|unit| unit.fields.get("WidgetGroups")))
                    .or_else(|| physical.and_then(|unit| unit.fields.get("Groups")))
                    .or_else(|| database.and_then(|unit| unit.fields.get("Groups")))
                    .map(String::as_str),
            );
            if let Some(application) = applications
                .first()
                .copied()
                .filter(|application| *application != 255 && !widget_groups.is_empty())
            {
                groups.entry(application).or_default().extend(widget_groups);
            }
        }

        if !xml {
            let mut lines = vec![
                format!(
                    "320- Network name:{} type={} address={} state={state}",
                    wire_text(&entry.name),
                    wire_text(&entry.iface_type.to_ascii_lowercase()),
                    wire_text(&entry.iface_addr)
                ),
                format!("320-  Unit count={physical_count}"),
                "320- Units:".to_string(),
            ];
            for address in &addrs {
                let physical = entry.physical.get(address);
                let database = entry.units.get(address);
                let unit = physical
                    .or(database)
                    .expect("address came from one inventory layer");
                let applications = [
                    physical
                        .and_then(|unit| unit.fields.get("Application"))
                        .or_else(|| database.and_then(|unit| unit.fields.get("Application"))),
                    physical
                        .and_then(|unit| unit.fields.get("Application2"))
                        .or_else(|| database.and_then(|unit| unit.fields.get("Application2"))),
                ]
                .into_iter()
                .flatten()
                .filter_map(|application| application.parse::<u8>().ok())
                .collect::<Vec<_>>();
                let apps = applications
                    .iter()
                    .map(|application| format!("{application}(${application:x})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let widget_groups = byte_list(
                    physical
                        .and_then(|unit| unit.fields.get("WidgetGroups"))
                        .or_else(|| database.and_then(|unit| unit.fields.get("WidgetGroups")))
                        .or_else(|| physical.and_then(|unit| unit.fields.get("Groups")))
                        .or_else(|| database.and_then(|unit| unit.fields.get("Groups")))
                        .map(String::as_str),
                )
                .into_iter()
                .map(|group| group.to_string())
                .collect::<Vec<_>>()
                .join(",");
                let unit_state = {
                    let value = unit.field("State");
                    if value.is_empty() {
                        state.to_string()
                    } else {
                        value
                    }
                };
                lines.push(format!(
                    "320-//{resolved_project}/{net}/p/{address} (${address:x}) type={} app={apps} state={unit_state} groups={widget_groups}",
                    wire_text(&unit.unit_type),
                    unit_state = wire_text(&unit_state)
                ));
            }
            lines.push("320-Applications:".to_string());
            for (application, application_groups) in &groups {
                let (application_type, grouped, render_children) = match *application {
                    25 => ("temperature", false, true),
                    48..=95 => ("lighting", true, true),
                    172 => ("aircon", false, false),
                    192 => ("mediatransport", false, false),
                    202 => ("trigger", false, true),
                    203 => ("enable", false, true),
                    205 => ("audio", true, true),
                    208 => ("security", false, true),
                    223 => ("clock", false, false),
                    224 => ("telephony", false, false),
                    228 => ("measurement", false, true),
                    238 => ("application", true, true),
                    _ => ("application", false, true),
                };
                lines.push(format!(
                    "320- Application {application} (${application:x}) [{application_type}]"
                ));
                lines.push(if grouped {
                    "320- Groups:".to_string()
                } else {
                    "320- Net Vars:".to_string()
                });
                if !render_children {
                    continue;
                }
                for group in application_groups {
                    let path = format!("//{resolved_project}/{net}/{application}/{group}");
                    let level = entry
                        .levels
                        .get(&(*application, *group))
                        .copied()
                        .or_else(|| {
                            self.db_fields
                                .get(&format!("{path}/Level"))
                                .and_then(|level| level.parse::<u8>().ok())
                        })
                        .unwrap_or(0);
                    let mut units = addrs
                        .iter()
                        .filter_map(|address| {
                            let physical = entry.physical.get(address);
                            let database = entry.units.get(address);
                            let primary = physical
                                .and_then(|unit| unit.fields.get("Application"))
                                .or_else(|| {
                                    database.and_then(|unit| unit.fields.get("Application"))
                                })
                                .and_then(|value| value.parse::<u8>().ok());
                            let unit_groups = byte_list(
                                physical
                                    .and_then(|unit| unit.fields.get("WidgetGroups"))
                                    .or_else(|| {
                                        database.and_then(|unit| unit.fields.get("WidgetGroups"))
                                    })
                                    .or_else(|| physical.and_then(|unit| unit.fields.get("Groups")))
                                    .or_else(|| database.and_then(|unit| unit.fields.get("Groups")))
                                    .map(String::as_str),
                            );
                            (primary == Some(*application) && unit_groups.contains(group))
                                .then_some(*address)
                        })
                        .collect::<Vec<_>>();
                    units.sort_unstable();
                    let units = units
                        .into_iter()
                        .map(|unit| unit.to_string())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let phantom = if self
                        .db_fields
                        .contains_key(&format!("{path}/PhantomInitialLevel"))
                    {
                        "(phantom)"
                    } else {
                        ""
                    };
                    if grouped {
                        lines.push(format!(
                            "320-  {path} (${group:x}) level={level} state={state} units={units} {phantom}"
                        ));
                    } else {
                        lines.push(format!(
                            "320-  {path} (${group:x}) level={level} state={state}"
                        ));
                    }
                }
            }
            return Response {
                tag: tag.to_string(),
                lines,
                final_text: "320 -end-".to_string(),
                status: 320,
            };
        }

        let mut lines = vec![
            "343-Begin XML Snippet".to_string(),
            "347-<Network>".to_string(),
        ];
        for address in addrs {
            let physical = entry.physical.get(&address);
            let database = entry.units.get(&address);
            let unit = physical
                .or(database)
                .expect("address came from one inventory layer");
            let value = |names: &[&str]| {
                names
                    .iter()
                    .find_map(|name| {
                        physical
                            .and_then(|unit| unit.fields.get(*name))
                            .filter(|value| !value.is_empty())
                    })
                    .or_else(|| {
                        names.iter().find_map(|name| {
                            database
                                .and_then(|unit| unit.fields.get(*name))
                                .filter(|value| !value.is_empty())
                        })
                    })
                    .cloned()
                    .unwrap_or_default()
            };
            let applications = [
                physical
                    .and_then(|unit| unit.fields.get("Application"))
                    .or_else(|| database.and_then(|unit| unit.fields.get("Application"))),
                physical
                    .and_then(|unit| unit.fields.get("Application2"))
                    .or_else(|| database.and_then(|unit| unit.fields.get("Application2"))),
            ]
            .into_iter()
            .flatten()
            .filter_map(|application| application.parse::<u8>().ok())
            .map(|application| application.to_string())
            .collect::<Vec<_>>()
            .join(", ");
            let widget_groups = byte_list(
                physical
                    .and_then(|unit| unit.fields.get("WidgetGroups"))
                    .or_else(|| database.and_then(|unit| unit.fields.get("WidgetGroups")))
                    .or_else(|| physical.and_then(|unit| unit.fields.get("Groups")))
                    .or_else(|| database.and_then(|unit| unit.fields.get("Groups")))
                    .map(String::as_str),
            )
            .into_iter()
            .map(|group| group.to_string())
            .collect::<Vec<_>>()
            .join(",");
            let unit_type = if unit.unit_type.is_empty() {
                database.map_or_else(String::new, |unit| unit.unit_type.clone())
            } else {
                unit.unit_type.clone()
            };
            let firmware = if unit.firmware.is_empty() {
                database.map_or_else(String::new, |unit| unit.firmware.clone())
            } else {
                unit.firmware.clone()
            };
            let catalogue = {
                let value = value(&["CatalogNumber"]);
                if value.is_empty() {
                    match (unit_type.as_str(), firmware.as_str()) {
                        ("DIMMER4", "1.0.00") => "5104D750".to_string(),
                        ("RELAY4", "1.0.00") => "5504RDP".to_string(),
                        _ => value,
                    }
                } else {
                    value
                }
            };
            let part_name = value(&["PartName", "UnitName", "TagName"]);
            let burden = match value(&["BurdenActive", "HardwareBurdenMarker"]).as_str() {
                "" | "0" | "false" | "no" => "no".to_string(),
                _ => "yes".to_string(),
            };
            let clock = match value(&["ClockGenActive", "GeneratingClock", "ClockActive"]).as_str()
            {
                "1" | "true" | "yes" => "yes".to_string(),
                _ => "no".to_string(),
            };
            let serial = if unit.serial.is_empty() {
                let value = value(&["Serial", "SerialNumber"]);
                if value.is_empty() {
                    if unit.created_by_new {
                        "{none}".to_string()
                    } else {
                        "0.0".to_string()
                    }
                } else {
                    value
                }
            } else {
                unit.serial.clone()
            };
            for row in [
                " <Unit>".to_string(),
                format!("  <Type>{}</Type>", xml_text(&unit_type)),
                format!(
                    "  <CatalogueNumber>{}</CatalogueNumber>",
                    xml_text(&catalogue)
                ),
                format!("  <Version>{}</Version>", xml_text(&firmware)),
                format!("  <SerialNo>{}</SerialNo>", xml_text(&serial)),
                format!("  <Address>{address}</Address>"),
                format!("  <PartName>{}</PartName>", xml_text(&part_name)),
                format!("  <Application>{applications}</Application>"),
                format!("  <Groups>{widget_groups}</Groups>"),
                format!(
                    "  <Voltage>{}</Voltage>",
                    xml_text(&value(&["NetVoltage", "Voltage"]))
                ),
                format!("  <Burden>{burden}</Burden>"),
                format!("  <Clock>{clock}</Clock>"),
            ] {
                lines.push(format!("347-{row}"));
            }
            if detail {
                let unit_state = {
                    let observed = value(&["State"]);
                    if observed.is_empty() {
                        state.to_string()
                    } else {
                        observed
                    }
                };
                lines.push(format!("347-  <State>{}</State>", xml_text(&unit_state)));
                let online_status = {
                    let observed = value(&["OnlineStatus"]);
                    if observed.is_empty() {
                        if physical.is_some() {
                            "new".to_string()
                        } else {
                            "unknown".to_string()
                        }
                    } else {
                        observed
                    }
                };
                lines.push(format!(
                    "347-  <OnlineStatus>{}</OnlineStatus>",
                    xml_text(&online_status)
                ));
            }
            lines.push("347- </Unit>".to_string());
        }
        lines.push("347-</Network>".to_string());
        Response {
            tag: tag.to_string(),
            lines,
            final_text: "344 End XML Snippet".to_string(),
            status: 344,
        }
    }

    /// Java Cy emits object identity, immediate parent identity and type in order.
    /// Resolve exact database paths only. Physical-only units have no database OID.
    fn dbgetmeta(&self, tag: &str, words: &[&str]) -> Response {
        let Some(path) = words.get(1).map(|p| p.trim_end_matches('/')) else {
            return err(tag, 400, "400 Syntax Error.");
        };
        let Some((oid, parent, kind)) = self.database_identity(path) else {
            return err(tag, 401, "401 Bad object or device ID.");
        };
        Response {
            tag: tag.to_string(),
            status: 342,
            lines: vec![
                format!("{path}/OID={oid}"),
                format!("{path}/ParentOID={parent}"),
            ],
            final_text: format!("342 {path}/Type={kind}"),
        }
    }

    fn database_identity(&self, path: &str) -> Option<(&str, &str, &str)> {
        let parts = path.strip_prefix("//")?.split('/').collect::<Vec<_>>();
        let project = *parts.first()?;
        let record = self.projects.get(project)?;
        let root = self.named_project_oid(project).unwrap_or("null");
        if parts.len() == 1 {
            return Some((root, "null", "Project"));
        }
        let network = record.networks.get(&parts[1].parse::<u8>().ok()?)?;
        if parts.len() == 2 {
            return Some((&network.oid, root, "Network"));
        }
        if parts[2].eq_ignore_ascii_case("p") && parts.len() == 4 {
            let unit = network.units.get(&parts[3].parse::<u8>().ok()?)?;
            return Some((&unit.oid, &network.oid, "Unit"));
        }
        let lookup = |target: &str| {
            self.db_pending
                .values()
                .find(|row| row.project == project && row.path.as_deref() == Some(target))
        };
        let object = lookup(path)?;
        let parent = if parts.len() == 3 {
            network.oid.as_str()
        } else {
            lookup(path.rsplit_once('/')?.0)?.oid.as_str()
        };
        let kind = match object.element.as_str() {
            "NetVar" => "NetworkVariable",
            other => other,
        };
        Some((&object.oid, parent, kind))
    }

    fn dbget(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(tag, status::BAD_REQUEST, "400 DBGET requires a path");
        }
        let xml = words[0].eq_ignore_ascii_case("DBGETXML");
        let path = words[1];
        if path.is_empty() || path.contains('#') {
            return err(tag, status::BAD_REQUEST, "400 Invalid DBGET path");
        }
        if !xml {
            if let Some(response) = self.try_ordinary_level_value_command(tag, words) {
                return response;
            }
        }
        // `!OID/...` identity paths address objects outside the
        // project/network tree. `!oid/OID` resolves issued OIDs with the
        // native 342 reply the level initializer requires; `!oid/Value`
        // reads a level's initialized byte (`null` while native NULL);
        // `DBGETXML !oid` reports the level document whose root tag the
        // copy flow probes. Anything else is accepted opaquely without
        // claiming resolution.
        if let Some(rest) = path.strip_prefix('!') {
            let addressed_oid = rest.split('/').next().unwrap_or("");
            if self.known_oids.contains(addressed_oid)
                && !self.oid_in_current_project(addressed_oid)
            {
                return err(tag, status::ABSENT, "401 Object not found");
            }
            if rest.contains("/OID") {
                let oid = rest.split('/').next().unwrap_or("");
                if !self.known_oids.contains(oid) || !self.oid_in_current_project(oid) {
                    return err(tag, status::ABSENT, "401 Object not found");
                }
                // Single 342 line in the exact native shape: collectors
                // require exactly `342 !oid/OID=oid` as the only line.
                return Response {
                    tag: tag.to_string(),
                    lines: Vec::new(),
                    final_text: format!("342 !{oid}/OID={oid}"),
                    status: 342,
                };
            }
            if !xml {
                let mut segments = rest.splitn(2, '/');
                let oid = segments.next().unwrap_or("");
                let field = segments.next();
                if let Some(field) = field {
                    if let Some(project) = self.current.as_deref() {
                        if let Some(unit) = self.last_unit_by_oid(project, oid) {
                            let value = unit.field(field);
                            return if value.is_empty() {
                                err(
                                    tag,
                                    status::ABSENT,
                                    "401 Bad object or device ID: Object is null",
                                )
                            } else {
                                Response {
                                    tag: tag.to_string(),
                                    lines: Vec::new(),
                                    final_text: format!("342 {path}={value}"),
                                    status: 342,
                                }
                            };
                        }
                        if let Some(object) = self.pending_object(project, oid) {
                            // A copied typed NULL Level also has a pending
                            // mirror. Keep its existing NULL getter without
                            // discarding that mirror or its LOAD-time metadata.
                            if field == "Value"
                                && object.element == "Level"
                                && !object.fields.contains_key("Value")
                                && self.level(oid).is_some_and(|level| {
                                    !level.netvar
                                        && level.value.is_none()
                                        && level.raw_value.is_none()
                                        && object.path.as_deref()
                                            == Some(
                                                format!("{}/{}", level.parent, level.address)
                                                    .as_str(),
                                            )
                                })
                            {
                                return Response {
                                    tag: tag.to_string(),
                                    lines: Vec::new(),
                                    final_text: format!("342 {path}=null"),
                                    status: 342,
                                };
                            }
                            let value = object
                                .path
                                .as_deref()
                                .filter(|_| {
                                    matches!(object.element.as_str(), "Application" | "Group")
                                })
                                .and_then(|object_path| {
                                    self.db_fields.get(&format!("{object_path}/{field}"))
                                })
                                .or_else(|| object.fields.get(field))
                                .cloned()
                                .unwrap_or_default();
                            return if value.is_empty() {
                                err(
                                    tag,
                                    status::ABSENT,
                                    "401 Bad object or device ID: Object is null",
                                )
                            } else {
                                Response {
                                    tag: tag.to_string(),
                                    lines: Vec::new(),
                                    final_text: format!("342 {path}={value}"),
                                    status: 342,
                                }
                            };
                        }
                    }
                }
                if field == Some("Value") {
                    if let Some(level) = self.level(oid) {
                        let value = level
                            .effective_value()
                            .unwrap_or_else(|| "null".to_string());
                        // Space final like the `!oid/OID` probe: a
                        // dash-final would read as a continuation and
                        // never complete the reply on the wire.
                        return Response {
                            tag: tag.to_string(),
                            lines: Vec::new(),
                            final_text: format!("342 {path}={value}"),
                            status: 342,
                        };
                    }
                    return err(tag, status::ABSENT, "401 Object not found");
                }
                if let Some(field) = field {
                    if let Some(level) = self.level(oid) {
                        let value = match field {
                            "Address" => Some(level.address.to_string()),
                            "TagName" => Some(level.tag.clone()),
                            _ => self.db_fields.get(path).cloned(),
                        };
                        return match value.filter(|value| !value.is_empty()) {
                            Some(value) => Response {
                                tag: tag.to_string(),
                                lines: Vec::new(),
                                final_text: format!("342 {path}={value}"),
                                status: 342,
                            },
                            None => err(
                                tag,
                                status::ABSENT,
                                "401 Bad object or device ID: Object is null",
                            ),
                        };
                    }
                    if let Some(project) = self
                        .current
                        .as_ref()
                        .and_then(|name| self.projects.get(name))
                    {
                        for network in project.networks.values() {
                            if network.oid == oid {
                                let value = match field {
                                    "Address" | "NetworkNumber" => network.address.to_string(),
                                    "TagName" => network.name.clone(),
                                    "InterfaceType" => network.iface_type.clone(),
                                    "InterfaceAddress" => network.iface_addr.clone(),
                                    _ => self.db_fields.get(path).cloned().unwrap_or_default(),
                                };
                                return if value.is_empty() {
                                    err(
                                        tag,
                                        status::ABSENT,
                                        "401 Bad object or device ID: Object is null",
                                    )
                                } else {
                                    Response {
                                        tag: tag.to_string(),
                                        lines: Vec::new(),
                                        final_text: format!("342 {path}={value}"),
                                        status: 342,
                                    }
                                };
                            }
                            if let Some(unit) = network.units.values().find(|unit| unit.oid == oid)
                            {
                                let value = unit.field(field);
                                return if value.is_empty() {
                                    err(
                                        tag,
                                        status::ABSENT,
                                        "401 Bad object or device ID: Object is null",
                                    )
                                } else {
                                    Response {
                                        tag: tag.to_string(),
                                        lines: Vec::new(),
                                        final_text: format!("342 {path}={value}"),
                                        status: 342,
                                    }
                                };
                            }
                        }
                    }
                    return err(tag, status::ABSENT, "401 Object not found");
                }
            }
            if xml && !rest.contains('/') {
                if let Some(project) = self.current.as_deref() {
                    if let Some(unit) = self.last_unit_by_oid(project, rest) {
                        return Self::db_xml_response(tag, self.unit_xml_document(project, unit));
                    }
                    if let Some(object) = self.pending_object(project, rest) {
                        if matches!(
                            object.element.as_str(),
                            "Level" | "NetVar" | "Group" | "Application"
                        ) && object.path.is_some()
                        {
                            let document = self.pending_db_xml_document(project, object);
                            return Self::db_xml_response(tag, document);
                        }
                        let mut fields = object.fields.iter().collect::<Vec<_>>();
                        fields.sort_by_key(|(field, _)| *field);
                        let mut document = format!("<{}><OID>{}</OID>", object.element, object.oid);
                        for (name, value) in fields {
                            document.push_str(&format!("<{name}>{}</{name}>", xml_escape(value)));
                        }
                        document.push_str(&format!("</{}>", object.element));
                        return Self::db_xml_response(tag, document);
                    }
                    if let Some(network) = self.projects.get(project).and_then(|record| {
                        record.networks.values().find(|network| network.oid == rest)
                    }) {
                        return self.network_xml(tag, project, network.address);
                    }
                }
                if let Some(level) = self.level(rest) {
                    let project = self.current.as_deref().unwrap_or_default();
                    return self.level_xml(tag, project, level);
                }
                return err(tag, status::ABSENT, "401 Object not found");
            }
            return ok(tag, vec![format!("path={path}")], "200 OK");
        }
        // A project-qualified snapshot is independent of this connection's
        // current selection. It is a modeled Installation/Project projection,
        // not a lossless vendor archive or an implicit PROJECT USE.
        if xml {
            if let Some(project) = path.strip_prefix("//") {
                if !project.is_empty() && !project.contains('/') {
                    return self.project_xml(tag, project);
                }
            }
        }
        let current = self.current.clone().unwrap_or_default();
        // `//PROJECT/NET[/APP[/GROUP]]`: the project and network must exist.
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() < 2 {
            return err(tag, status::BAD_REQUEST, "400 Invalid DBGET path");
        }
        let Some(proj) = self.projects.get(&current) else {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        };
        if parts[0] != current {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let net: i64 = parts[1].parse().unwrap_or(-1);
        if !(0..=255).contains(&net) || !proj.networks.contains_key(&(net as u8)) {
            return err(tag, status::ABSENT, "401 Network not found");
        }
        // XML first: DBGETXML on a unit path answers the 347 snippet, not
        // the 342 field rows below.
        if xml {
            // `xml_text` collects 347-tagged snippet rows; `copy()` parses
            // the root tag. Network paths report a real document built
            // from model state (address, interface, per-unit identity);
            // unit paths report their kind; group paths report the
            // `<Group>`/`<NetVar>` document of recorded levels (tag
            // resolution parses exactly this shape). A direct Level under a
            // Group returns its document; the captured NetVar/Level path
            // answers 500. Other paths remain generic objects.
            if parts.len() == 2 && Self::split_unit(path).is_none() {
                return self.network_xml(tag, parts[0], net as u8);
            }
            if parts.len() == 3 && Self::split_unit(path).is_none() {
                return self.application_xml(tag, parts[0], path);
            }
            if parts.len() == 4 && Self::split_unit(path).is_none() {
                return self.group_xml(tag, parts[0], path);
            }
            if parts.len() == 5 {
                if let Some(level) = self.db_pending.values().find(|object| {
                    object.project == parts[0]
                        && object.element == "Level"
                        && object.path.as_deref() == Some(path)
                }) {
                    let parent_kind = self.db_pending.values().find(|object| {
                        object.project == parts[0]
                            && object.path.as_deref() == Some(level.parent.as_str())
                    });
                    match parent_kind.map(|object| object.element.as_str()) {
                        Some("Group") => {
                            return Self::db_xml_response(
                                tag,
                                self.pending_db_xml_document(parts[0], level),
                            );
                        }
                        Some("NetVar") => {
                            // Original build 2001 fails this direct selector
                            // even though !LevelOID readback succeeds.
                            return err(tag, 500, "500 Internal error.");
                        }
                        _ => {}
                    }
                }
            }
            let snippet = if let Some((_, _, addr)) = Self::split_unit(path) {
                let Some(unit) = proj.networks[&(net as u8)].units.get(&addr) else {
                    return err(
                        tag,
                        status::ABSENT,
                        &format!("401 Bad object or device ID: Element {addr} not found."),
                    );
                };
                self.unit_xml_document(parts[0], unit)
            } else {
                format!("<Object path=\"{}\"/>", xml_escape(path))
            };
            return Response {
                tag: tag.to_string(),
                lines: vec![format!("347-{snippet}")],
                final_text: "200 OK".to_string(),
                status: status::OK,
            };
        }
        // A bare unit path (`//P/N/p/A`) answers with one 342 row per
        // database field: session `/db/` LOAD identity seeding collects
        // UnitType/FirmwareVersion/CatalogNumber from exactly these rows.
        if parts.len() == 4 {
            if let Some((_, _, addr)) = Self::split_unit(path) {
                if let Some(unit) = proj.networks[&(net as u8)].units.get(&addr) {
                    let mut names: Vec<&String> = unit.fields.keys().collect();
                    names.sort_by_key(|name| name.to_ascii_lowercase());
                    // Rows carry their own 342 envelope (the formatter
                    // passes coded lines through untouched).
                    let mut lines: Vec<String> = names
                        .into_iter()
                        .map(|k| format!("342-{path}/{k}={}", unit.fields[k]))
                        .collect();
                    if !unit.fields.contains_key("CatalogNumber") {
                        lines.push(format!("342-{path}/CatalogNumber=null"));
                    }
                    return Response {
                        tag: tag.to_string(),
                        lines,
                        final_text: "200 OK".to_string(),
                        status: status::OK,
                    };
                }
                return err(tag, status::ABSENT, "401 Unit not found");
            }
        }
        // Unit-field paths (`//P/N/p/A/Field`) answer with a 342 row so
        // session SAVE binding and `/db/` LOAD identity seeding observe
        // database values; the final status stays 200.
        if parts.len() >= 5 {
            if let Some((_, _, addr)) = Self::split_unit(path) {
                if let Some(unit) = proj.networks[&(net as u8)].units.get(&addr) {
                    let field = parts[4..].join("/");
                    let mut value = unit.field(&field);
                    if value.is_empty()
                        && !self.db_fields.contains_key(path)
                        && field == "CatalogNumber"
                    {
                        value = "null".to_string();
                    }
                    return Response {
                        tag: tag.to_string(),
                        lines: vec![format!("342-{path}={value}")],
                        final_text: "200 OK".to_string(),
                        status: status::OK,
                    };
                }
                return err(tag, status::ABSENT, "401 Unit not found");
            }
        }
        ok(tag, vec![format!("path={path}")], "200 OK")
    }

    /// Modeled network inventory under the observed native Installation/Project
    /// wrapper. Vendor wrapper OIDs, timestamps and other unmodeled project
    /// metadata are deliberately omitted; this is not a native project archive.
    fn project_xml(&self, tag: &str, project_name: &str) -> Response {
        let Some(project) = self.projects.get(project_name) else {
            return err(tag, status::ABSENT, "401 Project not found");
        };
        if self.named_tag_xml_null(project_name) {
            return err(tag, 444, "444 Unable to get XML: Object is null");
        }
        let schema = if project.tag_networks.is_empty() {
            ""
        } else {
            "<DBVersion>2.3</DBVersion>"
        };
        let mut document = format!(
            "<Installation>{schema}<Project><TagName>{0}</TagName><Address>{0}</Address>",
            xml_escape(&project.name)
        );
        let networks = match self.project_network_documents(project_name) {
            Ok(networks) => networks,
            Err(error) => return err(tag, 408, &format!("408 Operation failed: {error}")),
        };
        for network in networks {
            document.push_str(&network);
        }
        document.push_str("</Project></Installation>");
        Self::db_xml_response(tag, document)
    }

    /// Native network document for `DBGETXML //PROJECT/NET`.
    ///
    /// A single-line document the addressing inventory and physical
    /// database checks parse: network address/interface plus one `Unit`
    /// element per database unit (address, type, serial, name, OID).
    /// Values come from model state; catalogue-backed details beyond
    /// these fields are not modeled (documented limit).
    fn network_xml(&self, tag: &str, proj_name: &str, net: u8) -> Response {
        let Some(network) = self
            .projects
            .get(proj_name)
            .and_then(|p| p.networks.get(&net))
        else {
            return err(tag, status::ABSENT, "401 Network not found");
        };
        Self::db_xml_response(tag, self.network_xml_document(proj_name, net, network))
    }

    fn network_xml_document(&self, proj_name: &str, net: u8, network: &Network) -> String {
        let mut doc = self.db_xml_open(proj_name, &network.oid, "Network", &[]);
        doc.push_str(&format!(
            "<OID>{}</OID><TagName>{}</TagName><Address>{net}</Address><NetworkNumber>{net}</NetworkNumber>",
            xml_escape(&network.oid),
            xml_escape(&network.name),
        ));
        doc.push_str(&self.db_xml_open(proj_name, &network.interface_oid, "Interface", &[]));
        doc.push_str(&format!(
            "<OID>{}</OID><InterfaceType>{}</InterfaceType><InterfaceAddress>{}</InterfaceAddress>",
            xml_escape(&network.interface_oid),
            xml_escape(&network.iface_type),
            xml_escape(&network.iface_addr),
        ));
        self.append_db_xml_extensions(proj_name, &network.interface_oid, &mut doc);
        doc.push_str("</Interface>");
        let network_path = format!("//{proj_name}/{net}");
        for application in self.db_xml_children(proj_name, &network_path, &["Application"]) {
            doc.push_str(&self.pending_db_xml_document(proj_name, application));
        }
        let mut addrs = network
            .unit_xml_order
            .iter()
            .copied()
            .filter(|address| network.units.contains_key(address))
            .collect::<Vec<_>>();
        let mut untracked = network
            .units
            .keys()
            .copied()
            .filter(|address| !addrs.contains(address))
            .collect::<Vec<_>>();
        untracked.sort();
        addrs.extend(untracked);
        for addr in addrs {
            let unit = &network.units[&addr];
            doc.push_str(&self.unit_xml_document(proj_name, unit));
        }
        self.append_db_xml_extensions(proj_name, &network.oid, &mut doc);
        doc.push_str("</Network>");
        doc
    }

    pub(crate) fn db_xml_response(tag: &str, document: String) -> Response {
        Response {
            tag: tag.to_string(),
            lines: vec![format!("347-{document}")],
            final_text: "200 OK".to_string(),
            status: status::OK,
        }
    }

    fn db_xml_open(
        &self,
        project: &str,
        oid: &str,
        element: &str,
        standard_attributes: &[(&str, String)],
    ) -> String {
        let extras = self
            .db_xml_extras
            .get(&Self::unit_document_key(project, oid));
        let mut output = format!("<{element}");
        if let Some(extras) = extras {
            for (prefix, uri) in &extras.namespaces {
                output.push_str(&format!(" xmlns:{prefix}=\"{}\"", xml_escape(uri)));
            }
        }
        for (name, value) in standard_attributes {
            output.push_str(&format!(" {name}=\"{}\"", xml_escape(value)));
        }
        if let Some(extras) = extras {
            for (name, value) in &extras.attributes {
                output.push_str(&format!(" {name}=\"{}\"", xml_escape(value)));
            }
        }
        output.push('>');
        output
    }

    fn append_db_xml_extensions(&self, project: &str, oid: &str, output: &mut String) {
        if let Some(extras) = self
            .db_xml_extras
            .get(&Self::unit_document_key(project, oid))
        {
            for child in &extras.children {
                output.push_str(child);
            }
        }
    }

    fn db_xml_children<'a>(
        &'a self,
        project: &str,
        parent: &str,
        elements: &[&str],
    ) -> Vec<&'a DbPendingObject> {
        let mut children = self
            .db_pending
            .values()
            .filter(|object| {
                object.project == project
                    && elements.contains(&object.element.as_str())
                    && object.path.as_ref().is_some_and(|path| {
                        path.rsplit_once('/').map(|(value, _)| value) == Some(parent)
                    })
            })
            .collect::<Vec<_>>();
        children.sort_by_key(|object| {
            let address = object
                .fields
                .get("Address")
                .and_then(|address| address.parse::<u8>().ok())
                .unwrap_or_default();
            if object.element == "Application" {
                object
                    .xml_order
                    .map_or((1, u16::from(address), address), |order| {
                        (0, order, address)
                    })
            } else {
                (1, u16::from(address), address)
            }
        });
        children
    }

    fn pending_db_xml_document(&self, project: &str, object: &DbPendingObject) -> String {
        let value = object
            .fields
            .get("Value")
            .map(|value| vec![("Value", value.clone())])
            .unwrap_or_default();
        let attributes = if object.element == "Level" {
            value.as_slice()
        } else {
            &[]
        };
        let mut output = self.db_xml_open(project, &object.oid, &object.element, attributes);
        let current_tag = object
            .path
            .as_deref()
            .and_then(|path| self.db_fields.get(&format!("{path}/TagName")))
            .or_else(|| object.fields.get("TagName"))
            .map(String::as_str)
            .unwrap_or("");
        output.push_str(&format!(
            "<OID>{}</OID><TagName>{}</TagName><Address>{}</Address>",
            xml_escape(&object.oid),
            xml_escape(current_tag),
            xml_escape(
                object
                    .fields
                    .get("Address")
                    .map(String::as_str)
                    .unwrap_or("")
            ),
        ));
        if matches!(object.element.as_str(), "Application" | "Group") {
            // Owned-model placement after Address (#75); native order is not
            // captured. The canonical scalar readback wins over creation-time
            // fields so DBGET and DBGETXML always agree.
            let description = object
                .path
                .as_deref()
                .and_then(|path| self.db_fields.get(&format!("{path}/Description")))
                .or_else(|| object.fields.get("Description"))
                .filter(|value| !value.is_empty());
            if let Some(description) = description {
                output.push_str("<Description>");
                output.push_str(&xml_escape(description));
                output.push_str("</Description>");
            }
        }
        if let Some(path) = object.path.as_deref() {
            let children = match object.element.as_str() {
                "Application" => self.db_xml_children(project, path, &["Group", "NetVar"]),
                "Group" | "NetVar" => self.db_xml_children(project, path, &["Level"]),
                _ => Vec::new(),
            };
            for child in children {
                output.push_str(&self.pending_db_xml_document(project, child));
            }
            if object.element == "Application" {
                let pending_oids = self
                    .db_pending
                    .values()
                    .filter(|candidate| candidate.project == project)
                    .map(|candidate| candidate.oid.as_str())
                    .collect::<HashSet<_>>();
                let mut variables = self
                    .db_levels
                    .values()
                    .filter(|level| {
                        level.parent == path
                            && level.netvar
                            && !pending_oids.contains(level.oid.as_str())
                    })
                    .collect::<Vec<_>>();
                variables.sort_by_key(|level| (level.address, &level.oid));
                for variable in variables {
                    output.push_str(&self.typed_netvar_xml_document(project, variable));
                }
            }
            if matches!(object.element.as_str(), "Group" | "NetVar") {
                let pending_oids = self
                    .db_pending
                    .values()
                    .filter(|candidate| candidate.project == project)
                    .map(|candidate| candidate.oid.as_str())
                    .collect::<HashSet<_>>();
                let mut legacy = self
                    .db_levels
                    .values()
                    .filter(|level| {
                        level.parent == path
                            && !level.netvar
                            && !pending_oids.contains(level.oid.as_str())
                    })
                    .collect::<Vec<_>>();
                legacy.sort_by_key(|level| level.address);
                for level in legacy {
                    output.push_str(&self.level_xml_document(project, level));
                }
            }
        }
        self.append_db_xml_extensions(project, &object.oid, &mut output);
        output.push_str(&format!("</{}>", object.element));
        output
    }

    // SAFE numeric NetVars can precede any pending mirror. Their identity and
    // children must participate in the owning Application projection, or a
    // later associated Network rename would retire them while re-syncing it.
    fn typed_netvar_xml_document(&self, project: &str, variable: &DbLevel) -> String {
        let mut output = self.db_xml_open(project, &variable.oid, "NetVar", &[]);
        output.push_str(&format!(
            "<OID>{}</OID><TagName>{}</TagName><Address>{}</Address>",
            xml_escape(&variable.oid),
            xml_escape(&variable.tag),
            variable.address,
        ));
        let path = format!("{}/{}", variable.parent, variable.address);
        let children = self.db_xml_children(project, &path, &["Level"]);
        let pending_oids = children
            .iter()
            .map(|child| child.oid.as_str())
            .collect::<HashSet<_>>();
        for child in &children {
            output.push_str(&self.pending_db_xml_document(project, child));
        }
        let mut levels = self
            .db_levels
            .values()
            .filter(|level| {
                level.parent == path && !level.netvar && !pending_oids.contains(level.oid.as_str())
            })
            .collect::<Vec<_>>();
        levels.sort_by_key(|level| (level.address, &level.oid));
        for level in levels {
            output.push_str(&self.level_xml_document(project, level));
        }
        self.append_db_xml_extensions(project, &variable.oid, &mut output);
        output.push_str("</NetVar>");
        output
    }

    /// Project one durable Unit as native object XML. DBSETXML stores a plain
    /// scalar/PP template after dropping unmodeled markup. Values are read from
    /// current state so later DBSET/PP SAVE operations cannot leave it stale.
    fn unit_xml_document(&self, project: &str, unit: &Unit) -> String {
        let document_key = self.stored_unit_document_key(project, &unit.oid, unit.address);
        let pp_values = self.stored_unit_pp_values(project, unit);
        let pp = self
            .unit_pp_fields
            .get(&document_key)
            .cloned()
            .unwrap_or_default();
        let scalar = |name: &str| -> Option<String> {
            if pp.contains(name) && !DB_XML_UNIT_SCALARS.contains(&name) {
                return None;
            }
            match name {
                "OID" => Some(unit.oid.clone()),
                "Address" => Some(unit.address.to_string()),
                "TagName" => Some(
                    unit.fields
                        .get("TagName")
                        .or_else(|| unit.fields.get("UnitName"))
                        .cloned()
                        .unwrap_or_default(),
                ),
                "UnitType" => Some(unit.field("UnitType")),
                "FirmwareVersion" => Some(unit.field("FirmwareVersion")),
                "CatalogNumber" => Some(unit.field("CatalogNumber")),
                "SerialNumber" => Some(unit.field("SerialNumber")),
                _ => unit.fields.get(name).cloned(),
            }
        };
        let core = [
            "OID",
            "TagName",
            "Address",
            "Description",
            "UnitType",
            "UnitName",
            "SerialNumber",
            "FirmwareVersion",
            "CatalogNumber",
        ];
        let append_missing =
            |output: &mut String, seen_scalars: &BTreeSet<String>, seen_pp: &BTreeSet<String>| {
                for name in core {
                    if !seen_scalars.contains(name) {
                        if matches!(
                            name,
                            "Description" | "UnitName" | "SerialNumber" | "CatalogNumber"
                        ) && !unit.fields.contains_key(name)
                        {
                            continue;
                        }
                        if let Some(value) = scalar(name) {
                            output.push_str(&format!("<{name}>{}</{name}>", xml_escape(&value)));
                        }
                    }
                }
                let mut extra = unit
                    .fields
                    .keys()
                    .filter(|name| {
                        !core.contains(&name.as_str())
                            && name.as_str() != "UnitName"
                            && !pp.contains(*name)
                            && !seen_scalars.contains(*name)
                    })
                    .collect::<Vec<_>>();
                extra.sort();
                for name in extra {
                    output.push_str(&format!(
                        "<{name}>{}</{name}>",
                        xml_escape(&unit.fields[name])
                    ));
                }
                for name in &pp {
                    if !seen_pp.contains(name) {
                        let Some(value) = pp_values.get(name) else {
                            continue;
                        };
                        output.push_str(&format!(
                            "<PP Name=\"{}\" Value=\"{}\"/>",
                            xml_escape(name),
                            xml_escape(value)
                        ));
                    }
                }
            };

        if let Some(template) = self.unit_documents.get(&document_key) {
            if let Ok(document) = roxmltree::Document::parse(template) {
                let root = document.root_element();
                let range = root.range();
                if root.tag_name().name() == "Unit" {
                    // Native build 2001 serializes a plain Unit through its
                    // schema, regardless of submitted element order. Keep the
                    // existing template path for extension markup whose
                    // placement cannot be inferred from that schema.
                    let native_scalar = [
                        "OID",
                        "TagName",
                        "Address",
                        "Description",
                        "UnitType",
                        "UnitName",
                        "SerialNumber",
                        "FirmwareVersion",
                        "CatalogNumber",
                    ];
                    let plain = root.attributes().len() == 0
                        && root.children().all(|child| {
                            if child.is_text() {
                                return child.text().is_none_or(|text| text.trim().is_empty());
                            }
                            if !child.is_element() || child.tag_name().namespace().is_some() {
                                return false;
                            }
                            match child.tag_name().name() {
                                "PP" => {
                                    child.attributes().len() == 2
                                        && !child.children().any(|node| node.is_element())
                                }
                                name if native_scalar.contains(&name) => {
                                    child.attributes().len() == 0
                                        && !child.children().any(|node| node.is_element())
                                }
                                _ => false,
                            }
                        });
                    if plain {
                        let mut output = "<Unit>".to_string();
                        for name in [
                            "OID",
                            "TagName",
                            "Address",
                            "Description",
                            "UnitType",
                            "UnitName",
                            "SerialNumber",
                            "FirmwareVersion",
                        ] {
                            if root.children().any(|child| child.has_tag_name(name))
                                || (matches!(name, "Description" | "SerialNumber")
                                    && unit.fields.contains_key(name))
                            {
                                let value = scalar(name).unwrap_or_default();
                                output
                                    .push_str(&format!("<{name}>{}</{name}>", xml_escape(&value)));
                            }
                        }
                        let mut seen_pp = BTreeSet::new();
                        for child in root.children().filter(|child| child.has_tag_name("PP")) {
                            if let Some(name) = child.attribute("Name") {
                                let Some(value) = pp_values.get(name).filter(|_| pp.contains(name))
                                else {
                                    continue;
                                };
                                output.push_str(&format!(
                                    "<PP Name=\"{}\" Value=\"{}\"/>",
                                    xml_escape(name),
                                    xml_escape(value),
                                ));
                                seen_pp.insert(name.to_string());
                            }
                        }
                        for name in &pp {
                            if !seen_pp.contains(name) {
                                let Some(value) = pp_values.get(name) else {
                                    continue;
                                };
                                output.push_str(&format!(
                                    "<PP Name=\"{}\" Value=\"{}\"/>",
                                    xml_escape(name),
                                    xml_escape(value),
                                ));
                            }
                        }
                        if root
                            .children()
                            .any(|child| child.has_tag_name("CatalogNumber"))
                            || unit.fields.contains_key("CatalogNumber")
                        {
                            let value = scalar("CatalogNumber").unwrap_or_default();
                            output.push_str(&format!(
                                "<CatalogNumber>{}</CatalogNumber>",
                                xml_escape(&value)
                            ));
                        }
                        let mut extra = unit
                            .fields
                            .keys()
                            .filter(|name| {
                                !native_scalar.contains(&name.as_str()) && !pp.contains(*name)
                            })
                            .collect::<Vec<_>>();
                        extra.sort();
                        for name in extra {
                            output.push_str(&format!(
                                "<{name}>{}</{name}>",
                                xml_escape(&unit.fields[name])
                            ));
                        }
                        output.push_str("</Unit>");
                        return output;
                    }
                    if let Some(open_end) = xml_open_tag_end(template, range.start) {
                        if let Some(relative_close) = template[open_end + 1..range.end].rfind("</")
                        {
                            let close = open_end + 1 + relative_close;
                            let mut output = template[range.start..=open_end].to_string();
                            let mut cursor = open_end + 1;
                            let mut seen_scalars = BTreeSet::new();
                            let mut seen_pp = BTreeSet::new();
                            for child in root.children() {
                                let child_range = child.range();
                                if child_range.start < cursor || child_range.end > close {
                                    continue;
                                }
                                output.push_str(&template[cursor..child_range.start]);
                                if child.is_element()
                                    && child.tag_name().namespace().is_none()
                                    && child.tag_name().name() == "PP"
                                {
                                    if let Some(name) = child.attribute("Name") {
                                        if let Some(value) =
                                            pp_values.get(name).filter(|_| pp.contains(name))
                                        {
                                            let source = &template[child_range.clone()];
                                            output.push_str(
                                                &xml_replace_opening_attribute(
                                                    source, "Value", value,
                                                )
                                                .unwrap_or_else(|| source.to_string()),
                                            );
                                            seen_pp.insert(name.to_string());
                                        }
                                    } else {
                                        output.push_str(&template[child_range.clone()]);
                                    }
                                } else if child.is_element()
                                    && child.tag_name().namespace().is_none()
                                    && (!child.children().any(|node| node.is_element())
                                        || child.tag_name().name() == "UnitName")
                                {
                                    let name = child.tag_name().name();
                                    if let Some(value) = scalar(name) {
                                        output.push_str(&format!(
                                            "<{name}>{}</{name}>",
                                            xml_escape(&value)
                                        ));
                                        seen_scalars.insert(name.to_string());
                                    } else {
                                        output.push_str(&template[child_range.clone()]);
                                    }
                                } else {
                                    if child.is_element()
                                        && child.tag_name().namespace().is_none()
                                        && core.contains(&child.tag_name().name())
                                    {
                                        seen_scalars.insert(child.tag_name().name().to_string());
                                    }
                                    output.push_str(&template[child_range.clone()]);
                                }
                                cursor = child_range.end;
                            }
                            output.push_str(&template[cursor..close]);
                            append_missing(&mut output, &seen_scalars, &seen_pp);
                            output.push_str(&template[close..range.end]);
                            return output;
                        }
                    }
                }
            }
        }

        let mut output = "<Unit>".to_string();
        append_missing(&mut output, &BTreeSet::new(), &BTreeSet::new());
        output.push_str("</Unit>");
        output
    }

    /// Native group document for `DBGETXML //PROJECT/NET/APP/GROUP`.
    ///
    /// One `<Level>` row per recorded level under the parent path, in
    /// selector order, with the evidenced shape only (`Value` attribute
    /// plus `TagName` child). An uninitialized level carries no `Value`
    /// attribute (native NULL), which tag resolution rejects as having
    /// no valid byte value. The root is `NetVar` when every recorded row
    /// is a NetVar, else `Group`.
    fn application_xml(&self, tag: &str, project: &str, path: &str) -> Response {
        let Some(object) = self.db_pending.values().find(|object| {
            object.project == project
                && object.element == "Application"
                && object.path.as_deref() == Some(path)
        }) else {
            let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
            let live_application = match parts.as_slice() {
                [_, network, application] => network
                    .parse::<u8>()
                    .ok()
                    .zip(application.parse::<u8>().ok())
                    .is_some_and(|(network, application)| {
                        self.projects
                            .get(project)
                            .and_then(|record| record.networks.get(&network))
                            .is_some_and(|network| {
                                network
                                    .levels
                                    .keys()
                                    .any(|(candidate, _)| *candidate == application)
                            })
                    }),
                _ => false,
            };
            if self.db_fields.contains_key(&format!("{path}/TagName"))
                || self.objects.contains(path)
                || live_application
            {
                return Self::db_xml_response(
                    tag,
                    format!("<Object path=\"{}\"/>", xml_escape(path)),
                );
            }
            return err(tag, status::ABSENT, "401 Application not found");
        };
        Self::db_xml_response(tag, self.pending_db_xml_document(project, object))
    }

    fn group_xml(&self, tag: &str, project: &str, path: &str) -> Response {
        if let Some(object) = self.db_pending.values().find(|object| {
            object.project == project
                && matches!(object.element.as_str(), "Group" | "NetVar")
                && object.path.as_deref() == Some(path)
        }) {
            return Self::db_xml_response(tag, self.pending_db_xml_document(project, object));
        }
        let mut rows: Vec<&DbLevel> = self
            .db_levels
            .values()
            .filter(|l| l.parent == path)
            .collect();
        if rows.is_empty() && !self.db_fields.contains_key(&format!("{path}/TagName")) {
            return err(tag, status::ABSENT, "401 Group not found");
        }
        rows.sort_by_key(|l| (l.address, l.oid.clone()));
        let root = if !rows.is_empty() && rows.iter().all(|l| l.netvar) {
            "NetVar"
        } else {
            "Group"
        };
        let mut doc = format!("<{root}>");
        for level in rows {
            doc.push_str(&self.level_xml_document(project, level));
        }
        doc.push_str(&format!("</{root}>"));
        Self::db_xml_response(tag, doc)
    }

    /// Native level document for `DBGETXML !oid`: the single evidenced
    /// row as the document root (`Level`; `NetVar` wrapping the row for
    /// NetVar records, whose kind probe must not read `Level`).
    pub(crate) fn level_xml(&self, tag: &str, project: &str, level: &DbLevel) -> Response {
        let row = self.level_xml_document(project, level);
        let doc = if level.netvar {
            format!("<NetVar>{row}</NetVar>")
        } else {
            row
        };
        Self::db_xml_response(tag, doc)
    }

    /// One evidenced `<Level>` row: `Value` attribute (absent while
    /// native NULL) plus `TagName` child. No other level fields are
    /// modeled, so none are emitted.
    fn level_xml_document(&self, project: &str, level: &DbLevel) -> String {
        let attributes = level
            .effective_value()
            .map(|value| vec![("Value", value)])
            .unwrap_or_default();
        let mut output = self.db_xml_open(project, &level.oid, "Level", &attributes);
        output.push_str(&format!(
            "<OID>{}</OID><TagName>{}</TagName><Address>{}</Address>",
            xml_escape(&level.oid),
            xml_escape(&level.tag),
            level.address,
        ));
        self.append_db_xml_extensions(project, &level.oid, &mut output);
        output.push_str("</Level>");
        output
    }

    /// Native lighting verbs as sent by `SceneExecutor` and `NativeLabels`:
    /// `LIGHTING ON|OFF|STOP address`, `LIGHTING RAMP address level
    /// ramp-seconds`, and the `LIGHTING LABEL|UNICODELABEL ...` family with
    /// opaque trailing arguments.
    fn lighting(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 3 || !words[0].eq_ignore_ascii_case("LIGHTING") {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Lighting command requires a verb and address",
            );
        }
        let verb = words[1].to_ascii_uppercase();
        if verb == "LABEL" || verb == "UNICODELABEL" {
            return self.lighting_label(tag, words);
        }
        if !matches!(verb.as_str(), "ON" | "OFF" | "RAMP" | "STOP") {
            return err(tag, status::BAD_REQUEST, "400 Unknown lighting verb");
        }
        if !valid_target(words[2]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid lighting address");
        }
        let Some((proj_name, net, app, group)) = Self::split_lighting(words[2]) else {
            return err(tag, status::BAD_REQUEST, "400 Invalid lighting address");
        };
        if proj_name != self.current.clone().unwrap_or_default() {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        // Levels apply instantly (documented mock behavior): ON=255,
        // OFF=0, RAMP=level, STOP holds the current level.
        let applied = match verb.as_str() {
            "ON" | "OFF" | "STOP" => {
                if words.len() != 3 {
                    return err(
                        tag,
                        status::BAD_REQUEST,
                        "400 Lighting command takes an address only",
                    );
                }
                None
            }
            _ => {
                // RAMP carries a byte level and native ramp seconds
                // (signed 32-bit range, mirroring `SceneAction`).
                if words.len() != 5 {
                    return err(
                        tag,
                        status::BAD_REQUEST,
                        "400 Lighting RAMP requires an address, level and ramp seconds",
                    );
                }
                let level: i64 = words[3].parse().unwrap_or(-1);
                if !valid_lighting_level(level) {
                    return err(tag, status::BAD_REQUEST, "400 Invalid lighting level");
                }
                let ramp: i64 = words[4].parse().unwrap_or(-1);
                if !(0..=2147483647).contains(&ramp) {
                    return err(tag, status::BAD_REQUEST, "400 Invalid ramp seconds");
                }
                Some(level as u8)
            }
        };
        let Some(network) = self
            .projects
            .get_mut(&proj_name)
            .and_then(|p| p.networks.get_mut(&net))
        else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        let level = match verb.as_str() {
            "ON" => 255,
            "OFF" => 0,
            "STOP" => match network.levels.get(&(app, group)).copied() {
                // A hold with no prior level is a no-op: no state is
                // created and no event is emitted for a transition that
                // never happened.
                None => return ok(tag, vec![], "200 OK"),
                Some(current) => current,
            },
            _ => applied.expect("RAMP level validated"),
        };
        network.levels.insert((app, group), level);
        // The event preserves the verb and ramp intent so observers can
        // distinguish `ON` from `RAMP 255` and instant from timed ramps
        // (state itself still applies instantly per the mock contract).
        let detail = if verb == "RAMP" {
            format!(" RAMP {} {}", level, words[4])
        } else {
            format!(" {verb} {level}")
        };
        self.push_event(format!("#e# lighting {}{detail}", words[2]));
        ok(tag, vec![], "200 OK")
    }

    /// Split a lighting address `//PROJECT/NET/APP/GROUP` into parts.
    ///
    /// Identity (`!oid`) paths are never lighting addresses natively, so a
    /// leading `!` is rejected up front with `400` rather than surfacing as
    /// a project mismatch further down.
    fn split_lighting(path: &str) -> Option<(String, u8, u8, u8)> {
        if path.starts_with('!') {
            return None;
        }
        let t = path.trim_start_matches('/');
        let parts: Vec<&str> = t.split('/').collect();
        if parts.len() != 4 {
            return None;
        }
        Some((
            parts[0].to_string(),
            parts[1].parse().ok()?,
            parts[2].parse().ok()?,
            parts[3].parse().ok()?,
        ))
    }

    /// `TRIGGER|ENABLE LABEL|UNICODELABEL application language group
    /// action Fvariant ...`: structural prefix check, opaque remainder.
    /// C-Gate 3.4 ENABLE has no UNICODELABEL command.
    fn lighting_label(&mut self, tag: &str, words: &[&str]) -> Response {
        let family = words[0].to_ascii_uppercase();
        let verb = words[1].to_ascii_uppercase();
        if words.len() < 7 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Label command requires application, language, group, action and flags",
            );
        }
        if family == "ENABLE" && verb == "UNICODELABEL" {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 ENABLE has no UNICODELABEL command",
            );
        }
        for word in &words[2..7] {
            if word.is_empty() || word.contains('#') {
                return err(tag, status::BAD_REQUEST, "400 Invalid label address");
            }
        }
        ok(tag, vec![], "200 OK")
    }

    /// Native `TRIGGER EVENT group selector [FORCE]`.
    fn trigger(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(4..=5).contains(&words.len())
            || !words[0].eq_ignore_ascii_case("TRIGGER")
            || !words[1].eq_ignore_ascii_case("EVENT")
        {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 TRIGGER EVENT requires a group, selector and optional FORCE",
            );
        }
        if !valid_target(words[2]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid trigger group");
        }
        if !valid_byte(words[3]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid trigger selector");
        }
        if words.len() == 5 && !words[4].eq_ignore_ascii_case("FORCE") {
            return err(tag, status::BAD_REQUEST, "400 Unknown trigger argument");
        }
        self.push_event(format!("#e# trigger {}", words[2]));
        ok(tag, vec![], "200 OK")
    }

    /// Native `TRIGGER INDICATORKILL group`.
    fn trigger_kill(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 TRIGGER INDICATORKILL requires a group",
            );
        }
        if !valid_target(words[2]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid trigger group");
        }
        self.push_event(format!("#e# trigger-kill {}", words[2]));
        ok(tag, vec![], "200 OK")
    }

    /// Native `ENABLE SET address value [FORCE]`.
    fn enable_set(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(4..=5).contains(&words.len())
            || !words[0].eq_ignore_ascii_case("ENABLE")
            || !words[1].eq_ignore_ascii_case("SET")
        {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 ENABLE SET requires an address, value and optional FORCE",
            );
        }
        if !valid_target(words[2]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid enable address");
        }
        if !valid_byte(words[3]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid enable value");
        }
        if words.len() == 5 && !words[4].eq_ignore_ascii_case("FORCE") {
            return err(tag, status::BAD_REQUEST, "400 Unknown enable argument");
        }
        ok(tag, vec![], "200 OK")
    }

    /// Native programming verbs (`PP ...`).
    ///
    /// Session operations address open sessions (`PP <OP> <session>
    /// [tail]`); catalogue, raw-memory and patch verbs have no model
    /// behind them and answer with an explicit error rather than
    /// invented content.
    fn programming(&mut self, tag: &str, words: &[&str]) -> Response {
        if !self.allow_programming
            || matches!(self.access, AccessLevel::Admin | AccessLevel::Monitor)
        {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        let op = words.get(1).map(|w| w.to_ascii_uppercase());
        match op.as_deref() {
            None | Some("?") => Self::pp_help(tag),
            Some("LOCK") => self.pp_lock(tag, words),
            Some("UNLOCK") => self.pp_unlock(tag, words),
            Some("CANCEL_LOCK") => self.pp_cancel_lock(tag, words),
            Some("LIST_LOCK") => self.pp_list_lock(tag, words),
            Some("UNITS") => self.pp_units(tag, words),
            Some("START") => self.pp_start(tag, words),
            Some("END") => self.pp_end(tag, words),
            Some("NEW") => self.pp_new(tag, words),
            Some("LOAD") => self.pp_load(tag, words),
            Some("LOAD_FROM_FILE") => self.pp_load_file(tag, words),
            Some("SAVE") => self.pp_save(tag, words),
            Some("SAVE_TO_SOURCE") => self.pp_save_to_source(tag, words),
            Some("GET") => self.pp_get(tag, words),
            Some("SET") => self.pp_set(tag, words),
            Some("INFO") => self.pp_info(tag, words),
            Some("RESET_TO_DEFAULTS") => self.pp_reset(tag, words),
            Some("QUICKGET") => self.pp_quickget(tag, words),
            Some("COPY") => self.pp_copy(tag, words),
            Some("CATALOG_INFO") => self.pp_catalog_info(tag, words),
            Some("DEBUG") => self.pp_debug(tag, words),
            Some("GET_RAW_DATA") => self.pp_get_raw_data(tag, words),
            Some("GET_UNIT_CATALOG") => self.pp_get_unit_catalog(tag, words),
            Some("GET_UNIT_SPEC") => self.pp_get_unit_spec(tag, words),
            Some("LIST_CATALOG_NUMBERS") => self.pp_list_catalog_numbers(tag, words),
            Some("PATCH_VERSION") => self.pp_patch_version(tag),
            Some("RELOAD_CATALOG") => self.pp_reload_catalog(tag, words),
            Some("SET_RAW_DATA") => self.pp_set_raw_data(tag, words),
            _ => err(
                tag,
                status::BAD_REQUEST,
                "400 PP verb is not emulated by this model",
            ),
        }
    }

    fn pp_help(tag: &str) -> Response {
        const COMMANDS: &[&str] = &[
            "? Help for these commands",
            "CANCEL_LOCK - ",
            "CATALOG_INFO - ",
            "COPY - ",
            "DEBUG - ",
            "END - ",
            "GET - ",
            "GET_RAW_DATA - ",
            "GET_UNIT_CATALOG - ",
            "GET_UNIT_SPEC - ",
            "INFO - ",
            "LIST_CATALOG_NUMBERS - ",
            "LIST_LOCK - ",
            "LOAD - ",
            "LOAD_FROM_FILE - ",
            "LOCK - ",
            "NEW - ",
            "PATCH_VERSION - ",
            "QUICKGET - ",
            "RELOAD_CATALOG - ",
            "RESET_TO_DEFAULTS - ",
            "SAVE - ",
            "SAVE_TO_SOURCE - ",
            "SET - ",
            "SET_RAW_DATA - ",
            "START - ",
            "UNITS - ",
            "UNLOCK - ",
            "WRITE_PATCH - ",
        ];
        let mut rows = vec!["Help: PP commands:".to_string()];
        rows.extend(
            COMMANDS
                .iter()
                .map(|command| format!("Help:  PP {command}")),
        );
        data_reply(tag, 101, rows, "Help: PP commands:")
    }

    fn pp_catalog_info(&mut self, tag: &str, _words: &[&str]) -> Response {
        let catalog = match self.catalog() {
            Ok(catalog) => catalog,
            Err(error) => {
                return err(
                    tag,
                    status::CONFLICT_STATE,
                    &format!("408 Error retrieving catalog information: {error}"),
                )
            }
        };
        data_reply(
            tag,
            133,
            vec![
                format!("SpecVersion={}", catalog.info.spec_version),
                format!("Author={}", catalog.info.author),
                format!("Status={}", catalog.info.status),
                format!("ApprovalDate={}", catalog.info.approval_date),
            ],
            "Catalogue metadata is empty",
        )
    }

    fn pp_xml_reply(tag: &str, xml_lines: impl IntoIterator<Item = String>) -> Response {
        let mut lines = vec!["343-Begin XML Snippet".to_string()];
        lines.extend(xml_lines.into_iter().map(|line| format!("347-{line}")));
        Response {
            tag: tag.to_string(),
            lines,
            final_text: "344 End XML Snippet".to_string(),
            status: 344,
        }
    }

    fn pp_get_unit_catalog(&mut self, tag: &str, _words: &[&str]) -> Response {
        match self.catalog() {
            Ok(catalog) => Self::pp_xml_reply(tag, catalog.xml_lines),
            // Toolkit's PPGetUnitSpecCatalog class records exactly this row
            // as the catalogue failure (issue #160); a complete 4xx row
            // without a loaded catalogue remains the mock's modelled shape.
            Err(_) => err(tag, status::CONFLICT_STATE, "408 No Catalog Available"),
        }
    }

    fn pp_get_unit_spec(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let Some(dir) = self.unitspec_dir.as_deref() else {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Unit catalogue is not configured",
            );
        };
        match unitspec::load_spec_document(dir, words[2]) {
            Ok(xml) => Self::pp_xml_reply(
                tag,
                [
                    "<?xml version=\"1.0\" encoding=\"utf-8\"?>".to_string(),
                    xml,
                ],
            ),
            Err(_) => err(
                tag,
                status::CONFLICT_STATE,
                &format!(
                    "408 Operation failed: Unit spec file {} not found",
                    words[2]
                ),
            ),
        }
    }

    fn pp_list_catalog_numbers(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let catalog = match self.catalog() {
            Ok(catalog) => catalog,
            Err(error) => return err(tag, status::CONFLICT_STATE, &format!("408 {error}")),
        };
        let rows = catalog
            .matching(words[2], words[3])
            .into_iter()
            .map(|entry| {
                format!(
                    "catalogNumber={} description={}",
                    entry.catalog_number, entry.description
                )
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            err(
                tag,
                status::CONFLICT_STATE,
                "408 No matching catalog numbers",
            )
        } else {
            data_reply(tag, 133, rows, "No matching catalogue numbers")
        }
    }

    fn pp_patch_version(&self, tag: &str) -> Response {
        err(
            tag,
            status::CONFLICT_STATE,
            "408 Operation failed: Exception reading patch set: com.clipsal.cgate.cbus.pp.patch.PatchException: Unable to load patch set: Patch set patchset.zip not Found",
        )
    }

    fn pp_reload_catalog(&mut self, tag: &str, _words: &[&str]) -> Response {
        self.spec_cache.clear();
        self.catalog_cache = None;
        ok(tag, vec![], "200 OK.")
    }

    fn pp_get_raw_data(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 5 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let (_, session) = match self.pp_admin_session(tag, words) {
            Ok(session) => session,
            Err(response) => return response,
        };
        let Ok(start) = words[3].parse::<usize>() else {
            return err(tag, status::CONFLICT_STATE, "408 Invalid start address");
        };
        let Ok(count) = words[4].parse::<usize>() else {
            return err(tag, status::CONFLICT_STATE, "408 Invalid byte count");
        };
        let Some(end) = start.checked_add(count) else {
            return err(tag, status::CONFLICT_STATE, "408 Byte count out of range");
        };
        if start >= session.raw.len() {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Start address out of range",
            );
        }
        if count == 0 || end >= session.raw.len() {
            return err(tag, status::CONFLICT_STATE, "408 Byte count out of range");
        }
        let data = session.raw[start..end]
            .iter()
            .map(|byte| byte.map_or_else(|| "??".to_string(), |byte| format!("{byte:02x}")))
            .collect::<String>();
        err(tag, 316, &format!("316 RawData={data}"))
    }

    fn pp_set_raw_data(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 5 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let (_, mut session) = match self.pp_admin_session(tag, words) {
            Ok(session) => session,
            Err(response) => return response,
        };
        let Ok(start) = words[3].parse::<usize>() else {
            return err(tag, status::CONFLICT_STATE, "408 Invalid start address");
        };
        let hex = words[4];
        if !hex.len().is_multiple_of(2) {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Bad byte pairs (length not even)",
            );
        }
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Bad byte string (invalid value)",
            );
        }
        let data = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16))
            .collect::<Result<Vec<_>, _>>()
            .expect("hex was validated");
        let Some(end) = start.checked_add(data.len()) else {
            return err(tag, status::CONFLICT_STATE, "408 Byte count out of range");
        };
        if start >= session.raw.len() {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Start address out of range",
            );
        }
        if data.is_empty() || end >= session.raw.len() {
            return err(tag, status::CONFLICT_STATE, "408 Byte count out of range");
        }
        for (offset, byte) in data.into_iter().enumerate() {
            session.raw[start + offset] = Some(byte);
            session.raw_changed.insert(start + offset);
        }
        if let Some(unit_type) = session.unit_type.clone() {
            if let Some(spec) = self.spec_for(&unit_type) {
                for parameter in spec {
                    let Ok(layout) = unitspec::ParameterLayout::for_param(&parameter) else {
                        continue;
                    };
                    let (parameter_start, count) = layout.logical_range();
                    let parameter_end = parameter_start.saturating_add(count);
                    if parameter_end <= start || parameter_start >= end {
                        continue;
                    }
                    let Some(bytes) = session.raw.get(parameter_start..parameter_end) else {
                        continue;
                    };
                    let Some(bytes) = bytes.iter().copied().collect::<Option<Vec<_>>>() else {
                        continue;
                    };
                    if let Ok(value) = layout.decode(&parameter, &bytes) {
                        session.params.insert(parameter.name.clone(), value);
                        session.dirty.insert(parameter.name);
                    }
                }
            }
        }
        self.pp_store(tag, session)
    }

    fn pp_debug(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 5 || !words[2].eq_ignore_ascii_case("mem") {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let (_, session) = match self.pp_admin_session(tag, &[words[0], words[1], words[3]]) {
            Ok(session) => session,
            Err(response) => return response,
        };
        let address_text = words[4]
            .strip_prefix("0x")
            .or_else(|| words[4].strip_prefix('$'))
            .unwrap_or(words[4]);
        let Ok(start) = usize::from_str_radix(address_text, 16) else {
            return err(tag, status::CONFLICT_STATE, "408 Bad address");
        };
        if start >= session.raw.len() {
            return err(tag, status::CONFLICT_STATE, "408 Bad address");
        };
        let end = start.saturating_add(16).min(session.raw.len());
        let cells = |values: Vec<String>| format!("{}|", values.join("|"));
        let addresses = (start..end)
            .map(|address| format!("{:02x}", address & 0xff))
            .collect();
        let current = session.raw[start..end]
            .iter()
            .map(|byte| byte.map_or_else(|| "??".to_string(), |byte| format!("{byte:02x}")))
            .collect();
        let unit = session.raw_unit[start..end]
            .iter()
            .map(|byte| byte.map_or_else(|| "??".to_string(), |byte| format!("{byte:02x}")))
            .collect();
        let changed = (start..end)
            .map(|address| {
                if session.raw_changed.contains(&address) {
                    "ff"
                } else {
                    "00"
                }
                .to_string()
            })
            .collect();
        let repeated = |value: &str| vec![value.to_string(); end - start];
        data_reply(
            tag,
            199,
            vec![
                format!("--------|{}", cells(addresses)),
                format!("    unit>{}", cells(unit)),
                format!("  toLoad>{}", cells(repeated("nn"))),
                format!("   valid>{}", cells(repeated("00"))),
                format!(" current>{}", cells(current)),
                format!("  change>{}", cells(changed)),
                format!(" protect>{}", cells(repeated("00"))),
                format!(" pmethod>{}", cells(repeated("00"))),
                format!("endparam>{}", cells(repeated("nn"))),
            ],
            "",
        )
    }

    fn programmer(&mut self, tag: &str, words: &[&str], body: &str) -> Response {
        if !self.allow_programming
            || matches!(self.access, AccessLevel::Admin | AccessLevel::Monitor)
        {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        let arguments = match dequoted_arguments(body) {
            Ok(arguments) => arguments,
            Err(()) => {
                return err(
                    tag,
                    status::BAD_REQUEST,
                    "400 Syntax Error: Invalid number of parameters",
                )
            }
        };
        let op = words.get(1).map(|word| word.to_ascii_uppercase());
        match op.as_deref() {
            None | Some("?") => Self::programmer_help(tag),
            Some("CREATE") => self.programmer_create(tag, &arguments),
            Some("DELETE") => self.programmer_delete(tag, &arguments),
            Some("LIST") => self.programmer_list(tag, &arguments),
            Some("STATUS") => self.programmer_status(tag, &arguments),
            Some("TEST") => self.programmer_test(tag, &arguments),
            Some("ADD_INSTRUCTION") => self.programmer_add(tag, &arguments),
            Some("CANCEL_INSTRUCTION") => self.programmer_cancel(tag, &arguments),
            Some("TRIGGER") => self.programmer_trigger(tag, &arguments),
            _ => err(
                tag,
                status::BAD_REQUEST,
                "400 PROGRAMMER verb is not emulated by this model",
            ),
        }
    }

    fn programmer_help(tag: &str) -> Response {
        data_reply(
            tag,
            101,
            vec![
                "Help: PROGRAMMER commands:".to_string(),
                "Help:  PROGRAMMER ? Help for these commands".to_string(),
                "Help:  PROGRAMMER ADD_INSTRUCTION - Add instructions into programmer queue."
                    .to_string(),
                "Help:  PROGRAMMER CANCEL_INSTRUCTION - Cancels specified instruction in programmer queue."
                    .to_string(),
                "Help:  PROGRAMMER CREATE - Creates a mangeable programmer priority queue."
                    .to_string(),
                "Help:  PROGRAMMER DELETE - Deletes existing programmer.".to_string(),
                "Help:  PROGRAMMER LIST - List of programmer available with short summary."
                    .to_string(),
                "Help:  PROGRAMMER STATUS - Display status info for programmer.".to_string(),
                "Help:  PROGRAMMER TEST - Add test instruction into programmer queue."
                    .to_string(),
                "Help:  PROGRAMMER TRIGGER - Trigger state change for programmer.".to_string(),
            ],
            "Help: PROGRAMMER commands:",
        )
    }

    fn programmer_key(name: &str) -> String {
        name.to_lowercase()
    }

    fn programmer_not_found(tag: &str, name: &str) -> Response {
        Response {
            tag: tag.to_string(),
            lines: vec!["451-programmer does not exist.".to_string()],
            final_text: format!(
                "400 Syntax Error: Invalid parameter for <programmer-name>: {name}"
            ),
            status: status::BAD_REQUEST,
        }
    }

    fn programmer_create(&mut self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() != 5 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let name = &arguments[2];
        if name.is_empty() || arguments[3].is_empty() || arguments[4].is_empty() {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid parameter",
            );
        }
        let key = Self::programmer_key(name);
        if self.programmers.contains_key(&key) {
            return err(tag, 452, "452 unique programmer name required.");
        }
        let serial = self.next_programmer_serial;
        self.next_programmer_serial += 1;
        self.programmers.insert(
            key.clone(),
            Programmer {
                serial,
                name: name.clone(),
                task_name: arguments[3].clone(),
                task_route: arguments[4].clone(),
                state: ProgrammerState::Init,
                instructions: Vec::new(),
                next_id: 1,
                created_time: Self::deployment_timestamp(),
                started_time: None,
                ended_time: None,
            },
        );
        self.programmer_order.push(key);
        ok(tag, vec![], "200 OK: created")
    }

    fn programmer_delete(&mut self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let key = Self::programmer_key(&arguments[2]);
        let Some(programmer) = self.programmers.remove(&key) else {
            return err(tag, 451, "451 programmer does not exist.");
        };
        self.programmer_order.retain(|candidate| candidate != &key);
        // Native registry deletion leaves any queued task group in place,
        // still running if active. From here the entry's own copy is the
        // task group, so bring it up to date with the last registry state.
        if let Some(entry) = self
            .deploy_queue
            .iter_mut()
            .find(|entry| entry.programmer.serial == programmer.serial)
        {
            entry.programmer = programmer;
        }
        ok(tag, vec![], "200 OK: deleted")
    }

    fn programmer_summary(programmer: &Programmer) -> String {
        format!(
            "{{\"progName\":{},\"progState\":\"{}\",\"taskName\":{},\"taskRoute\":{},\"remainingSeconds\":{},\"queueCount\":{}}}",
            serde_json::to_string(&programmer.name).expect("string JSON cannot fail"),
            programmer.state.as_str(),
            serde_json::to_string(&programmer.task_name).expect("string JSON cannot fail"),
            serde_json::to_string(&programmer.task_route).expect("string JSON cannot fail"),
            programmer.remaining_seconds(),
            programmer.queue_count(),
        )
    }

    fn programmer_status_json(programmer: &Programmer) -> String {
        format!(
            "{{\"progState\":\"{}\",\"queueCount\":{},\"totalCount\":{},\"remainingSeconds\":{}}}",
            programmer.state.as_str(),
            programmer.queue_count(),
            programmer.instructions.len(),
            programmer.remaining_seconds(),
        )
    }

    fn programmer_json_reply(tag: &str, rows: Vec<String>) -> Response {
        Response {
            tag: tag.to_string(),
            lines: rows.into_iter().map(|row| format!("130-{row}")).collect(),
            final_text: "200 OK.".to_string(),
            status: status::OK,
        }
    }

    fn programmer_list(&self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() != 2 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Too many parameters",
            );
        }
        if self.programmers.is_empty() {
            return err(tag, 450, "450 no programmers registered.");
        }
        Self::programmer_json_reply(
            tag,
            self.programmer_order
                .iter()
                .filter_map(|name| self.programmers.get(name))
                .map(Self::programmer_summary)
                .collect(),
        )
    }

    fn programmer_status(&self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let Some(programmer) = self.programmers.get(&Self::programmer_key(&arguments[2])) else {
            return Self::programmer_not_found(tag, &arguments[2]);
        };
        Self::programmer_json_reply(tag, vec![Self::programmer_status_json(programmer)])
    }

    fn programmer_queue(
        programmer: &mut Programmer,
        kind: String,
        arguments: Vec<String>,
        priority: i32,
        seconds: u64,
        origin: Option<(u64, String)>,
    ) -> u64 {
        let id = programmer.next_id;
        programmer.next_id += 1;
        let instruction = ProgrammerInstruction {
            id,
            kind,
            arguments,
            priority,
            seconds,
            cancelled: false,
            completed: false,
            active: false,
            remaining_seconds: seconds,
            failed: false,
            origin,
        };
        let position = programmer
            .instructions
            .iter()
            .position(|queued| queued.priority > priority)
            .unwrap_or(programmer.instructions.len());
        programmer.instructions.insert(position, instruction);
        id
    }

    fn programmer_test(&mut self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() < 4 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let key = Self::programmer_key(&arguments[2]);
        let Some(programmer) = self.programmers.get_mut(&key) else {
            return Self::programmer_not_found(tag, &arguments[2]);
        };
        let id = Self::programmer_queue(
            programmer,
            "TEST".to_string(),
            arguments[3..].to_vec(),
            0,
            3,
            None,
        );
        ok(tag, vec![], &format!("200 OK: id: {id}"))
    }

    fn programmer_add(&mut self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() < 5 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let name = &arguments[2];
        let key = Self::programmer_key(name);
        if !self.programmers.contains_key(&key) {
            return Self::programmer_not_found(tag, name);
        }
        let mut index = 3;
        let mut priority = 0i32;
        let priority_argument = arguments[index].to_ascii_uppercase();
        if let Some(value) = priority_argument.strip_prefix("PRIORITY=") {
            priority = match value {
                "" | "DEFAULT" => 0,
                "FIRST" => i32::MIN,
                "LAST" => i32::MAX,
                _ => match value.parse::<i32>() {
                    Ok(priority) => priority,
                    Err(_) => {
                        return err(tag, status::BAD_REQUEST, "400 failed parse <priority-type>")
                    }
                },
            };
            index += 1;
        }
        let Some(kind) = arguments.get(index).map(|value| value.to_ascii_uppercase()) else {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        };
        const TYPES: &[&str] = &[
            "PP_COPY",
            "PP_SAVE",
            "PP_SET",
            "PP_END",
            "PP_UNLOCK",
            "DALI_READ",
            "DALI_PROGRAM",
            "DALI",
        ];
        if !TYPES.contains(&kind.as_str()) {
            return err(
                tag,
                status::BAD_REQUEST,
                &format!("400 failed parse <instruction-type>: {kind}"),
            );
        }
        let instruction_arguments = arguments.get(index + 1..).unwrap_or_default();
        if instruction_arguments.is_empty() {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let arity_ok = match kind.as_str() {
            "PP_COPY" => instruction_arguments.len() >= 3,
            "PP_SAVE" => instruction_arguments.len() >= 2,
            "PP_SET" => instruction_arguments.len() >= 3,
            "PP_END" | "PP_UNLOCK" | "DALI_READ" | "DALI_PROGRAM" => {
                instruction_arguments.len() == 1
            }
            "DALI" => instruction_arguments.len() >= 2,
            _ => unreachable!("instruction type was validated"),
        };
        if !arity_ok {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let programmer = self
            .programmers
            .get_mut(&key)
            .expect("programmer presence was checked before parsing");
        if matches!(
            programmer.state,
            ProgrammerState::Stopped | ProgrammerState::Error
        ) {
            return err(
                tag,
                402,
                "402 Operation not supported by: failed: programmer in unsupported state",
            );
        }
        // Every native queued instruction uses mT's one-second default;
        // PROGRAMMER TEST is the sole observed three-second instruction.
        let seconds = 1;
        let origin = self
            .command_session
            .map(|session| (session, tag.to_string()));
        let id = Self::programmer_queue(
            programmer,
            kind,
            instruction_arguments.to_vec(),
            priority,
            seconds,
            origin,
        );
        ok(tag, vec![], &format!("200 OK: id: {id}"))
    }

    fn programmer_cancel(&mut self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() != 4 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let key = Self::programmer_key(&arguments[2]);
        if !self.programmers.contains_key(&key) {
            return Self::programmer_not_found(tag, &arguments[2]);
        }
        let Ok(id) = arguments[3].parse::<u64>() else {
            return err(
                tag,
                status::BAD_REQUEST,
                &format!(
                    "400 Syntax Error: Invalid parameter for <instruction-id>: {}",
                    arguments[3]
                ),
            );
        };
        let programmer = self
            .programmers
            .get_mut(&key)
            .expect("programmer presence was checked before id parsing");
        let Some(instruction) = programmer
            .instructions
            .iter_mut()
            .find(|item| item.id == id)
        else {
            return err(
                tag,
                402,
                "402 Operation not supported by: failed: command not found",
            );
        };
        // Native cancellation is idempotent: an already-cancelled
        // instruction reports success again. Completed and failed
        // instructions cannot change state (403 uses the native Response
        // prefix table, whose 403 label is unrelated to programmers).
        if instruction.completed && !instruction.cancelled || instruction.failed {
            return err(
                tag,
                403,
                "403 Unsupported ramp level: failed: command state could not be changed",
            );
        }
        instruction.cancelled = true;
        ok(tag, vec![], "200 OK: cancelled")
    }

    fn programmer_trigger(&mut self, tag: &str, arguments: &[String]) -> Response {
        if arguments.len() != 4 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let key = Self::programmer_key(&arguments[2]);
        let Some(programmer) = self.programmers.get_mut(&key) else {
            return Self::programmer_not_found(tag, &arguments[2]);
        };
        let trigger = arguments[3].to_ascii_uppercase();
        if !matches!(
            trigger.as_str(),
            "START" | "STOP" | "PAUSE" | "RESUME" | "ERROR"
        ) {
            return err(
                tag,
                status::BAD_REQUEST,
                &format!(
                    "400 Syntax Error: failed parse <trigger-type>: {}",
                    arguments[3]
                ),
            );
        }
        if trigger == "START" && programmer.state == ProgrammerState::Init {
            return err(
                tag,
                502,
                "502 Programmer execution backend is not implemented; queue remains unchanged",
            );
        }
        let next = match (programmer.state, trigger.as_str()) {
            (ProgrammerState::Init | ProgrammerState::Running, "PAUSE") => ProgrammerState::Paused,
            (ProgrammerState::Paused, "RESUME") => ProgrammerState::Running,
            (
                ProgrammerState::Running | ProgrammerState::Paused | ProgrammerState::Stopped,
                "STOP",
            ) => ProgrammerState::Stopped,
            (_, "ERROR") => ProgrammerState::Error,
            (state, _) => return Self::programmer_transition_refused(tag, &trigger, state),
        };
        programmer.state = next;
        ok(tag, vec![], "200 OK: triggered")
    }

    /// Native ProgrammerTransitionStateException text behind the 400 prefix.
    fn programmer_transition_refused(tag: &str, trigger: &str, state: ProgrammerState) -> Response {
        err(
            tag,
            status::BAD_REQUEST,
            &format!(
                "400 Syntax Error: failed: transition of {trigger} is not allowed on {}",
                state.as_str()
            ),
        )
    }

    fn deployment_timestamp() -> String {
        Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true)
    }

    fn deployment_event(channel: &str, message: &str) -> String {
        format!(
            "#event {{\"name\":{},\"msg\":{message}}}",
            serde_json::to_string(channel).expect("static event channel serializes")
        )
    }

    fn deployment_updated_event(&mut self, message: &str) {
        self.push_event(Self::deployment_event(
            "deploy-queue.updated-entries",
            &serde_json::to_string(message).expect("deployment message serializes"),
        ));
    }

    fn deployment_started_event(&mut self, programmer: &Programmer) {
        let message = format!(
            "{{\"name\":{},\"task\":{}}}",
            serde_json::to_string(&programmer.name).expect("programmer name serializes"),
            serde_json::to_string(&programmer.task_name).expect("task name serializes"),
        );
        self.push_event(Self::deployment_event("deploy-queue.started", &message));
    }

    fn deployment_ended_event(&mut self, programmer: &Programmer) {
        let message = format!(
            "{{\"name\":{},\"task\":{},\"status\":{}}}",
            serde_json::to_string(&programmer.name).expect("programmer name serializes"),
            serde_json::to_string(&programmer.task_name).expect("task name serializes"),
            serde_json::to_string(programmer.state.as_str()).expect("programmer state serializes"),
        );
        self.push_event(Self::deployment_event("deploy-queue.ended", &message));
    }

    fn deploy_queue(&mut self, tag: &str, words: &[&str]) -> Response {
        if !self.allow_programming
            || matches!(self.access, AccessLevel::Admin | AccessLevel::Monitor)
        {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        let op = words.get(1).map(|word| word.to_ascii_uppercase());
        match op.as_deref() {
            None | Some("?") => Self::deploy_queue_help(tag),
            Some("ADD") => self.deploy_queue_add(tag, words),
            Some("DELETE") => self.deploy_queue_delete(tag, words),
            Some("DELETE_ALL") => self.deploy_queue_delete_all(tag, words),
            Some("LIST") => self.deploy_queue_list(tag, words),
            Some("RETRY") => self.deploy_queue_retry(tag, words),
            _ => err(
                tag,
                status::BAD_REQUEST,
                "400 DEPLOY_QUEUE verb is not emulated by this model",
            ),
        }
    }

    fn deploy_queue_help(tag: &str) -> Response {
        data_reply(
            tag,
            101,
            vec![
                "Help: DEPLOY_QUEUE commands:".to_string(),
                "Help:  DEPLOY_QUEUE ? Help for these commands".to_string(),
                "Help:  DEPLOY_QUEUE ADD - Adds a programmer/task group into deployment queue"
                    .to_string(),
                "Help:  DEPLOY_QUEUE DELETE - Deletes programmer entry from queue.".to_string(),
                "Help:  DEPLOY_QUEUE DELETE_ALL - Deletes pending programmer entries from queue."
                    .to_string(),
                "Help:  DEPLOY_QUEUE LIST - List of task groups in queue with short summary."
                    .to_string(),
                "Help:  DEPLOY_QUEUE RETRY - Retry programmer entry from queue.".to_string(),
            ],
            "Help: DEPLOY_QUEUE commands:",
        )
    }

    /// The task group a queue entry represents: the live registry programmer
    /// while it still exists, otherwise the entry's orphaned copy.
    fn deployment_programmer<'a>(&'a self, entry: &'a DeploymentEntry) -> &'a Programmer {
        self.programmers
            .get(&entry.key)
            .filter(|programmer| programmer.serial == entry.programmer.serial)
            .unwrap_or(&entry.programmer)
    }

    /// Mutable view of the task group identified by `serial`, preferring the
    /// registry and falling back to an orphaned queue entry.
    fn programmer_by_serial(&mut self, key: &str, serial: u64) -> Option<&mut Programmer> {
        if self
            .programmers
            .get(key)
            .is_some_and(|programmer| programmer.serial == serial)
        {
            return self.programmers.get_mut(key);
        }
        self.deploy_queue
            .iter_mut()
            .find(|entry| entry.programmer.serial == serial)
            .map(|entry| &mut entry.programmer)
    }

    fn deployment_index(&self, serial: u64) -> Option<usize> {
        self.deploy_queue
            .iter()
            .position(|entry| entry.programmer.serial == serial)
    }

    /// Move a finished active or admitted-terminal entry into native's failed
    /// or completed collection, in completion order, and publish `ended`.
    fn file_deployment_entry(&mut self, serial: u64) {
        let Some(index) = self.deployment_index(serial) else {
            return;
        };
        let mut entry = self.deploy_queue.remove(index);
        let programmer = self.deployment_programmer(&entry).clone();
        entry.phase = if programmer.state == ProgrammerState::Error {
            DeploymentPhase::Failed
        } else {
            DeploymentPhase::Completed
        };
        entry.programmer = programmer.clone();
        self.deploy_queue.push(entry);
        self.deployment_ended_event(&programmer);
    }

    /// Native ADD only registers the task group as pending. A single queue
    /// worker then starts INIT entries in order; an entry that is already
    /// STOPPED or ERROR is filed immediately without execution. This model
    /// has no execution backend: only a task group without runnable work is
    /// admitted here (cmqttd's service owns the physical worker).
    fn deploy_queue_add(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let key = Self::programmer_key(words[2]);
        let Some(programmer) = self.programmers.get(&key) else {
            return Self::programmer_not_found(tag, words[2]);
        };
        let serial = programmer.serial;
        if self.deployment_index(serial).is_some() {
            return err(
                tag,
                501,
                "501 can't add programmer into queue if it already exists.",
            );
        }
        let runnable = programmer.state == ProgrammerState::Init
            && programmer
                .instructions
                .iter()
                .any(|instruction| !instruction.cancelled);
        if runnable
            || matches!(
                programmer.state,
                ProgrammerState::Running | ProgrammerState::Paused
            )
        {
            return err(
                tag,
                502,
                "502 Programmer execution backend is not implemented; deployment queue remains unchanged",
            );
        }
        let snapshot = programmer.clone();
        self.deploy_queue.push(DeploymentEntry {
            key: key.clone(),
            programmer: snapshot.clone(),
            phase: DeploymentPhase::Pending,
        });
        self.deployment_updated_event(&format!("addTaskGroup: {}", snapshot.name));
        if snapshot.state == ProgrammerState::Init {
            let now = Self::deployment_timestamp();
            let programmer = self
                .programmers
                .get_mut(&key)
                .expect("programmer presence was validated");
            programmer.state = ProgrammerState::Stopped;
            programmer.started_time = Some(now.clone());
            programmer.ended_time = Some(now);
            let started = programmer.clone();
            self.deployment_started_event(&started);
        }
        self.file_deployment_entry(serial);
        ok(tag, vec![], "200 OK: added")
    }

    fn deploy_queue_delete(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            );
        }
        let key = Self::programmer_key(words[2]);
        let Some(programmer) = self.programmers.get(&key) else {
            return Self::programmer_not_found(tag, words[2]);
        };
        let (name, serial) = (programmer.name.clone(), programmer.serial);
        // The active task group is not in any removable collection.
        let Some(index) = self
            .deployment_index(serial)
            .filter(|index| self.deploy_queue[*index].phase != DeploymentPhase::Active)
        else {
            return err(tag, 502, "502 failed: could not remove programmer");
        };
        self.deploy_queue.remove(index);
        self.deployment_updated_event(&format!("removeTaskGroup: {name}"));
        self.programmers.remove(&key);
        self.programmer_order.retain(|candidate| candidate != &key);
        ok(tag, vec![], "200 OK: deleted")
    }

    fn deploy_queue_delete_all(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() > 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Too many parameters",
            );
        }
        let delete_type = words
            .get(2)
            .map(|value| value.to_ascii_uppercase())
            .unwrap_or_else(|| "ALL".to_string());
        // Native drains pending, then failed, then completed; the active task
        // group is never bulk-deleted.
        let (phases, event_verb): (&[DeploymentPhase], &str) = match delete_type.as_str() {
            "ALL" => (
                &[
                    DeploymentPhase::Pending,
                    DeploymentPhase::Failed,
                    DeploymentPhase::Completed,
                ],
                "removeAllTaskGroups",
            ),
            "PENDING" => (&[DeploymentPhase::Pending], "removeAllPendingTaskGroups"),
            "FAILED" => (&[DeploymentPhase::Failed], "removeAllFailedTaskGroups"),
            "COMPLETED" => (
                &[DeploymentPhase::Completed],
                "removeAllCompletedTaskGroups",
            ),
            _ => {
                return err(
                    tag,
                    status::BAD_REQUEST,
                    &format!("400 Syntax Error: failed parse [delete-type]: {}", words[2]),
                )
            }
        };
        let mut removed = Vec::new();
        for phase in phases {
            let mut index = 0;
            while index < self.deploy_queue.len() {
                if self.deploy_queue[index].phase == *phase {
                    removed.push(self.deploy_queue.remove(index));
                } else {
                    index += 1;
                }
            }
        }
        self.deployment_updated_event(&format!("{event_verb}: {}", removed.len()));
        let mut lines = Vec::new();
        for entry in removed {
            let registered = self
                .programmers
                .get(&entry.key)
                .is_some_and(|programmer| programmer.serial == entry.programmer.serial);
            if registered {
                self.programmers.remove(&entry.key);
                self.programmer_order
                    .retain(|candidate| candidate != &entry.key);
                lines.push(format!("120-deleted: {}", entry.programmer.name));
            } else {
                lines.push(format!(
                    "501-failed: could not delete programmer: {}",
                    entry.programmer.name
                ));
            }
        }
        Response {
            tag: tag.to_string(),
            lines,
            final_text: "200 OK: done".to_string(),
            status: status::OK,
        }
    }

    fn deployment_summary(programmer: &Programmer) -> String {
        format!(
            "{{\"progName\":{},\"progState\":{},\"taskName\":{},\"taskRoute\":{},\"createdTime\":{},\"startedTime\":{},\"endedTime\":{},\"remainingSeconds\":{}}}",
            serde_json::to_string(&programmer.name).expect("programmer name serializes"),
            serde_json::to_string(programmer.state.as_str()).expect("state serializes"),
            serde_json::to_string(&programmer.task_name).expect("task name serializes"),
            serde_json::to_string(&programmer.task_route).expect("task route serializes"),
            serde_json::to_string(&programmer.created_time).expect("timestamp serializes"),
            serde_json::to_string(&programmer.started_time).expect("timestamp serializes"),
            serde_json::to_string(&programmer.ended_time).expect("timestamp serializes"),
            programmer.remaining_seconds(),
        )
    }

    fn deploy_queue_list(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Too many parameters",
            );
        }
        if self.deploy_queue.is_empty() {
            return err(tag, 450, "450 no programmers registered.");
        }
        let mut rows = Vec::new();
        for phase in [
            DeploymentPhase::Failed,
            DeploymentPhase::Completed,
            DeploymentPhase::Active,
            DeploymentPhase::Pending,
        ] {
            rows.extend(
                self.deploy_queue
                    .iter()
                    .filter(|entry| entry.phase == phase)
                    .map(|entry| Self::deployment_summary(self.deployment_programmer(entry))),
            );
        }
        Self::programmer_json_reply(tag, rows)
    }

    /// Validate native DEPLOY_QUEUE RETRY admission. On success the finished
    /// entry has been removed (publishing `removeTaskGroup`), the programmer
    /// reinitialized and a new pending entry appended (`addTaskGroup`); the
    /// caller then owns execution. Returns the programmer serial.
    fn deploy_queue_requeue(&mut self, tag: &str, words: &[&str]) -> Result<u64, Response> {
        if words.len() != 3 {
            return Err(err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Invalid number of parameters",
            ));
        }
        let key = Self::programmer_key(words[2]);
        let Some(programmer) = self.programmers.get(&key) else {
            return Err(Self::programmer_not_found(tag, words[2]));
        };
        if !matches!(
            programmer.state,
            ProgrammerState::Stopped | ProgrammerState::Error
        ) {
            return Err(err(
                tag,
                502,
                &format!("502 illegal state: {}", programmer.state.as_str()),
            ));
        }
        let serial = programmer.serial;
        let Some(index) = self.deployment_index(serial).filter(|index| {
            matches!(
                self.deploy_queue[*index].phase,
                DeploymentPhase::Failed | DeploymentPhase::Completed
            )
        }) else {
            return Err(err(tag, 501, "501 failed: could not retry programmer"));
        };
        let name = programmer.name.clone();
        self.deploy_queue.remove(index);
        self.deployment_updated_event(&format!("removeTaskGroup: {name}"));
        let programmer = self
            .programmers
            .get_mut(&key)
            .expect("programmer presence was validated");
        programmer.reinitialize(Self::deployment_timestamp());
        let snapshot = programmer.clone();
        self.deploy_queue.push(DeploymentEntry {
            key,
            programmer: snapshot,
            phase: DeploymentPhase::Pending,
        });
        self.deployment_updated_event(&format!("addTaskGroup: {name}"));
        Ok(serial)
    }

    fn deploy_queue_retry(&mut self, tag: &str, words: &[&str]) -> Response {
        // Validate without mutating: this model has no execution backend for
        // the instructions a retry would re-queue.
        let key = Self::programmer_key(words.get(2).copied().unwrap_or_default());
        if words.len() == 3 {
            if let Some(programmer) = self.programmers.get(&key) {
                let retryable = matches!(
                    programmer.state,
                    ProgrammerState::Stopped | ProgrammerState::Error
                ) && self.deployment_index(programmer.serial).is_some_and(
                    |index| self.deploy_queue[index].phase != DeploymentPhase::Pending,
                );
                if retryable && !programmer.instructions.is_empty() {
                    return err(
                        tag,
                        502,
                        "502 Programmer retry backend is not implemented; deployment queue remains unchanged",
                    );
                }
            }
        }
        match self.deploy_queue_requeue(tag, words) {
            Err(response) => response,
            Ok(serial) => {
                // An empty task group completes without bus I/O.
                let now = Self::deployment_timestamp();
                if let Some(programmer) = self.programmer_by_serial(&key, serial) {
                    programmer.state = ProgrammerState::Stopped;
                    programmer.started_time = Some(now.clone());
                    programmer.ended_time = Some(now);
                    let started = programmer.clone();
                    self.deployment_started_event(&started);
                }
                self.file_deployment_entry(serial);
                ok(tag, vec![], "200 OK: retry added")
            }
        }
    }

    /// Native `PP LOCK name address`.
    fn pp_lock(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 || !valid_target(words[2]) || !valid_target(words[3]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP LOCK requires a name and address",
            );
        }
        if self.locks.contains_key(words[2]) {
            // The reply text is recorded: #167's PPLock class rejects with
            // `425 Lock failed`, and the authorization probe
            // (rust/testdata/fixtures/native_cgate_authorization_probe.json,
            // Clipsal/Max PP LOCK) captures the same refusal text. The
            // duplicate-lock trigger-to-reply mapping is a deliberate mock
            // model choice (the probe's refusal is a role gate, not a
            // duplicate-lock capture), replacing the modelled 409 row of
            // issue #160's probe table.
            return err(tag, 425, "425 Lock failed");
        }
        let address = self.pp_lock_address(words[3]);
        self.locks.insert(words[2].to_string(), address);
        ok(tag, vec![], "200 OK")
    }

    /// Native `PP UNLOCK name`.
    fn pp_unlock(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(tag, status::BAD_REQUEST, "400 PP UNLOCK requires a name");
        }
        if self.locks.remove(words[2]).is_none() {
            // Native programming probe: an unlock without its lock answers
            // `426 Unlock failed` (issue #167's recovered PPUnlock check).
            return err(tag, 426, "426 Unlock failed");
        }
        ok(tag, vec![], "200 OK")
    }

    /// Native `PP CANCEL_LOCK address`.
    fn pp_cancel_lock(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 || !valid_target(words[2]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP CANCEL_LOCK requires an address",
            );
        }
        let address = self.pp_lock_address(words[2]);
        let before = self.locks.len();
        self.locks.retain(|_, candidate| candidate != &address);
        if before == self.locks.len() {
            err(tag, 427, "427 Cancel lock failed")
        } else {
            ok(tag, vec![], "200 OK")
        }
    }

    fn pp_lock_address(&self, address: &str) -> String {
        let (project, network) = split_network(address);
        if network.parse::<u8>().is_err() {
            return address.to_string();
        }
        let project = if project.is_empty() {
            self.current.as_deref().unwrap_or("")
        } else {
            &project
        };
        if project.is_empty() {
            address.to_string()
        } else {
            format!("//{project}/{network}")
        }
    }

    /// Native `PP LIST_LOCK`.
    fn pp_list_lock(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP LIST_LOCK takes no arguments",
            );
        }
        let mut names: Vec<&String> = self.locks.keys().collect();
        names.sort();
        let lines: Vec<String> = names
            .into_iter()
            .map(|name| format!("name={name} address={}", self.locks[name]))
            .collect();
        if lines.is_empty() {
            err(tag, 122, "122 no open locks")
        } else {
            data_reply(tag, 121, lines, "no open locks")
        }
    }

    /// Native `PP UNITS`: sessions currently open (documented reading —
    /// the verb's exact native inventory is not modeled).
    fn pp_units(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(tag, status::BAD_REQUEST, "400 PP UNITS takes no arguments");
        }
        let mut names: Vec<&String> = self.sessions.keys().collect();
        names.sort();
        let lines: Vec<String> = names
            .into_iter()
            .map(|name| {
                let address = self
                    .sessions
                    .get(name)
                    .and_then(|session| self.locks.get(&session.lock))
                    .map(String::as_str)
                    .unwrap_or("null");
                format!("name={name} address={address}")
            })
            .collect();
        if lines.is_empty() {
            err(tag, 122, "122 no open sessions")
        } else {
            data_reply(tag, 121, lines, "no open sessions")
        }
    }

    /// Native `PP START name lock`.
    fn pp_start(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP START requires a name and lock",
            );
        }
        if self.sessions.contains_key(words[2]) {
            return err(tag, status::CONFLICT_EXISTS, "409 Session already open");
        }
        if !self.locks.contains_key(words[3]) {
            // Native programming probe (native_cgate_programming_authorization_probe.json,
            // Clipsal/Max roles): a start whose lock is missing answers
            // `408 Operation failed: Unable to create programming session`.
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Operation failed: Unable to create programming session",
            );
        }
        self.sessions.insert(
            words[2].to_string(),
            PpSession {
                name: words[2].to_string(),
                lock: words[3].to_string(),
                source: None,
                unit_type: None,
                firmware: None,
                catalog_number: None,
                physical_load: PpPhysicalLoadState::NotPhysical,
                physical_load_attempt: 0,
                params: HashMap::new(),
                dirty: HashSet::new(),
                raw: vec![None; 2048],
                raw_unit: vec![None; 2048],
                raw_changed: HashSet::new(),
            },
        );
        ok(tag, vec![], "200 OK")
    }

    /// Native `PP END name`.
    fn pp_end(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(tag, status::BAD_REQUEST, "400 PP END requires a name");
        }
        if self.sessions.remove(words[2]).is_none() {
            return err(tag, status::NOT_FOUND, "404 Session not found");
        }
        ok(tag, vec![], "200 OK")
    }

    fn pp_session(&mut self, tag: &str, words: &[&str]) -> Result<(String, PpSession), Response> {
        if words.len() < 3 {
            return Err(err(
                tag,
                status::BAD_REQUEST,
                "400 PP command requires a session",
            ));
        }
        match self.sessions.get(words[2]) {
            // Mock strictness: the starting lock must still be held.
            // Correct flows always END before UNLOCK, so only misuse
            // (use-after-release, wrong-session reuse) hits this.
            Some(session) if self.locks.contains_key(&session.lock) => {
                Ok((tag.to_string(), session.clone()))
            }
            Some(_) => Err(err(tag, status::CONFLICT_EXISTS, "409 Lock not held")),
            None => Err(err(tag, status::NOT_FOUND, "404 Session not found")),
        }
    }

    fn pp_admin_session(
        &mut self,
        tag: &str,
        words: &[&str],
    ) -> Result<(String, PpSession), Response> {
        self.pp_session(tag, words).map_err(|response| {
            if response.status == status::NOT_FOUND {
                err(
                    tag,
                    status::CONFLICT_STATE,
                    "408 Operation failed: Programming session not found",
                )
            } else {
                response
            }
        })
    }

    fn pp_store(&mut self, tag: &str, session: PpSession) -> Response {
        self.sessions.insert(session.name.clone(), session);
        ok(tag, vec![], "200 OK")
    }

    /// Native `PP NEW name unit-type firmware [catalog-number]`.
    fn pp_new(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(5..=6).contains(&words.len()) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP NEW requires a session, unit type and firmware",
            );
        }
        let (_, mut session) = match self.pp_admin_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        session.source = None;
        session.physical_load = PpPhysicalLoadState::NotPhysical;
        session.unit_type = Some(words[3].to_string());
        session.firmware = Some(words[4].to_string());
        session.catalog_number = words.get(5).map(|s| s.to_string());
        // Identity lives in the session struct, not the parameter
        // namespace: native `PP GET *` carries no UnitType/
        // FirmwareVersion/CatalogNumber rows (the eDLT snapshotter
        // requires an exact parameter set), and export/snapshot flows
        // read identity from the session itself. Catalogue defaults seed
        // the namespace when a matching spec is configured.
        if let Some(spec) = self.spec_for(words[3]) {
            for param in &spec {
                if let Some(default) = param.get("DefaultValue") {
                    session
                        .params
                        .entry(param.name.clone())
                        .or_insert_with(|| default.to_string());
                }
            }
            session.raw = Self::pp_default_raw(&spec, &session.params);
        } else {
            session.raw = vec![Some(0); 2048];
        }
        session.raw_unit = vec![Some(0); session.raw.len()];
        session.dirty = session.params.keys().cloned().collect();
        session.raw_changed = (0..session.raw.len()).collect();
        self.pp_store(tag, session)
    }

    /// Native `PP LOAD name source [tags...]`.
    fn pp_load(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 4 || !valid_target(words[3]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP LOAD requires a session and source",
            );
        }
        let (_, mut session) = match self.pp_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let mut warnings = Vec::new();
        session.source = Some(words[3].to_string());
        session.physical_load = PpPhysicalLoadState::NotPhysical;
        session.params.clear();
        session.dirty.clear();
        session.unit_type = None;
        session.firmware = None;
        session.catalog_number = None;
        session.raw = vec![None; 2048];
        session.raw_unit = vec![None; 2048];
        session.raw_changed.clear();
        // A `/db/` source seeds identity and values from the database
        // record; anything else loads unverified (documented limit).
        if let Some(path) = words[3].strip_prefix("/db") {
            let path = if path.starts_with('/') || path.starts_with("!") {
                path.to_string()
            } else {
                format!("/{path}")
            };
            let Some((proj_name, net, addr)) = self.unit_of(&path) else {
                return err(tag, status::NOT_FOUND, "404 Unit not found");
            };
            let Some(unit) = self
                .projects
                .get(&proj_name)
                .and_then(|p| p.networks.get(&net))
                .and_then(|n| n.units.get(&addr))
                .cloned()
            else {
                return err(tag, status::NOT_FOUND, "404 Unit not found");
            };
            session.unit_type = non_empty(unit.field("UnitType"));
            session.firmware = non_empty(unit.field("FirmwareVersion"));
            session.catalog_number = non_empty(unit.field("CatalogNumber"));
            // Database identity fields are not PP parameters: keep them
            // out of the staged namespace (see pp_new) while preserving
            // every genuine parameter for the session.
            session.params = unit
                .fields
                .iter()
                .filter(|(k, _)| {
                    !DB_XML_UNIT_SCALARS.contains(&k.as_str())
                        && !matches!(k.as_str(), "Type" | "Version")
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            session
                .params
                .extend(self.stored_unit_pp_values(&proj_name, &unit));
            if session.unit_type.is_none() || session.firmware.is_none() {
                // Match the client's own guard with a clear server-side
                // error: identity-free records cannot seed a session.
                return err(
                    tag,
                    status::CONFLICT_STATE,
                    "408 Database source provides no unit identity",
                );
            }
            // Catalogue defaults fill whatever the record lacks, mirroring
            // native schema-backed loads; database values always win.
            // Without a matching spec the session stays sparse. Only
            // parameters declaring a DefaultValue seed (an absent default
            // is not invented).
            if let Some(unit_type) = session.unit_type.clone() {
                if let Some(spec) = self.spec_for(&unit_type) {
                    let stored = session
                        .params
                        .iter()
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect();
                    session.params =
                        match unitspec::database_pp_values_with_warnings(&spec, &stored) {
                            Ok((values, advisories)) => {
                                warnings = advisories;
                                values.into_iter().collect()
                            }
                            Err(message) => {
                                return err(tag, status::CONFLICT_STATE, &format!("408 {message}"))
                            }
                        };
                    session.raw = Self::pp_default_raw(&spec, &session.params);
                    session.raw_unit = session.raw.clone();
                    session.raw_changed.clear();
                }
            }
        }
        let mut response = self.pp_store(tag, session);
        response.lines = warnings
            .into_iter()
            .map(|message| format!("462-{message}"))
            .collect();
        response
    }

    /// Native `PP LOAD_FROM_FILE name filename`, restricted to the configured
    /// unit-specification directory (never an arbitrary host path).
    fn pp_load_file(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 || !valid_target(words[3]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP LOAD_FROM_FILE requires a session and filename",
            );
        }
        let (_, mut session) = match self.pp_admin_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let Some(dir) = self.unitspec_dir.clone() else {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Unit catalogue is not configured",
            );
        };
        let filename = words[3];
        if !filename.to_ascii_lowercase().ends_with(".xml") || filename.contains(['/', '\\']) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Invalid unit specification filename",
            );
        }
        let unit_type = &filename[..filename.len() - 4];
        let spec = match unitspec::load_spec(&dir, unit_type) {
            Ok(spec) => spec,
            Err(error) => return err(tag, status::CONFLICT_STATE, &format!("408 {error}")),
        };
        session.source = None;
        session.physical_load = PpPhysicalLoadState::NotPhysical;
        session.unit_type = Some(unit_type.to_string());
        session.firmware = None;
        session.catalog_number = None;
        session.params = spec
            .iter()
            .filter_map(|parameter| {
                parameter
                    .get("DefaultValue")
                    .map(|value| (parameter.name.clone(), value.to_string()))
            })
            .collect();
        session.raw = Self::pp_default_raw(&spec, &session.params);
        session.raw_unit = vec![Some(0); session.raw.len()];
        session.raw_changed.clear();
        session.dirty.clear();
        self.pp_store(tag, session)
    }

    /// Persist staged values to a `/db/` unit record.
    ///
    /// Database-only by design: physical transfer to the device is a
    /// separate unverified step, so programmed values stay invisible to
    /// scans until then (this asymmetry with the mirroring `DBSETSAFE`
    /// path is intentional, not a missing sync).
    fn pp_persist(&mut self, session: &PpSession) -> Result<(), Response> {
        let empty = String::new();
        let dest = session.source.as_ref().unwrap_or(&empty);
        let path = dest.strip_prefix("/db").unwrap_or(dest);
        let path = if path.starts_with('/') || path.starts_with('!') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        let Some((proj_name, net, addr)) = self.unit_of(&path) else {
            return Err(err("", status::NOT_FOUND, "404 Unit not found"));
        };
        let Some(existing) = self
            .projects
            .get(&proj_name)
            .and_then(|project| project.networks.get(&net))
            .and_then(|network| network.units.get(&addr))
            .cloned()
        else {
            return Err(err("", status::NOT_FOUND, "404 Unit not found"));
        };
        let document_key = self.stored_unit_document_key(&proj_name, &existing.oid, addr);
        let spec = session
            .unit_type
            .as_deref()
            .and_then(|name| self.spec_for(name));
        // Native SAVE replaces the complete parameter list in specification
        // order. Without a specification retain the staged namespace in a
        // deterministic order; no byte-memory normalization is implied.
        let pp_values: Vec<_> = if let Some(spec) = spec {
            spec.into_iter()
                .filter_map(|param| {
                    session
                        .params
                        .get(&param.name)
                        .map(|value| (param.name, value.clone()))
                })
                .collect()
        } else {
            let mut values = session
                .params
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect::<Vec<_>>();
            values.sort_by(|left, right| left.0.cmp(&right.0));
            values
        };
        let old_names = self
            .unit_pp_fields
            .get(&document_key)
            .cloned()
            .unwrap_or_default();
        let old_document = self.unit_xml_document(&proj_name, &existing);
        let pp_xml = pp_values
            .iter()
            .map(|(name, value)| {
                format!(
                    "<PP Name=\"{}\" Value=\"{}\"/>",
                    xml_escape(name),
                    xml_escape(value)
                )
            })
            .collect::<String>();
        // Replace only the PP children, preserving scalar and channel metadata.
        let document = roxmltree::Document::parse(&old_document).expect("generated Unit XML");
        let root = document.root_element();
        let mut replacement = String::new();
        let mut cursor = 0;
        let mut inserted = false;
        for child in root.children().filter(|child| {
            child.is_element()
                && child.tag_name().namespace().is_none()
                && child.tag_name().name() == "PP"
        }) {
            let range = child.range();
            replacement.push_str(&old_document[cursor..range.start]);
            if !inserted {
                replacement.push_str(&pp_xml);
                inserted = true;
            }
            cursor = range.end;
        }
        if inserted {
            replacement.push_str(&old_document[cursor..]);
        } else {
            let close = old_document
                .rfind("</Unit>")
                .expect("generated Unit closing tag");
            replacement.push_str(&old_document[..close]);
            replacement.push_str(&pp_xml);
            replacement.push_str(&old_document[close..]);
        }
        let Some(unit) = self
            .projects
            .get_mut(&proj_name)
            .and_then(|p| p.networks.get_mut(&net))
            .and_then(|n| n.units.get_mut(&addr))
        else {
            return Err(err("", status::NOT_FOUND, "404 Unit not found"));
        };
        for name in old_names.iter().filter(|name| {
            !DB_XML_UNIT_SCALARS.contains(&name.as_str())
                && !matches!(name.as_str(), "Type" | "Version")
        }) {
            unit.fields.remove(name);
            self.db_fields
                .remove(&format!("//{proj_name}/{net}/p/{addr}/{name}"));
        }
        for (key, value) in pp_values.iter().filter(|(key, _)| {
            !DB_XML_UNIT_SCALARS.contains(&key.as_str())
                && !matches!(key.as_str(), "Type" | "Version")
        }) {
            unit.fields.insert(key.clone(), value.clone());
            self.db_fields
                .insert(format!("//{proj_name}/{net}/p/{addr}/{key}"), value.clone());
        }
        let oid = unit.oid.clone();
        let key = self.stored_unit_document_key(&proj_name, &oid, addr);
        self.replace_unit_pp_values(&proj_name, &oid, addr, pp_values);
        self.unit_documents.insert(key, replacement);
        Ok(())
    }

    /// Native `PP SAVE name destination [tags...]`.
    fn pp_save(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 4 || !valid_target(words[3]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP SAVE requires a session and destination",
            );
        }
        let (_, session) = match self.pp_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        if !words[3].starts_with("/db/") && !words[3].starts_with("/db//") {
            // Live-hardware programming has no model behind it; refuse
            // loudly rather than reporting a programming success.
            return err(
                tag,
                status::BAD_REQUEST,
                "400 SAVE destination must be a database path in this model",
            );
        }
        let mut session = session;
        session.source = Some(words[3].to_string());
        if let Err(mut e) = self.pp_persist(&session) {
            e.tag = tag.to_string();
            return e;
        }
        session.dirty.clear();
        session.raw_changed.clear();
        session.raw_unit = session.raw.clone();
        self.push_event(format!("#e# pp save {}", session.name));
        self.pp_store(tag, session)
    }

    /// Native `PP SAVE_TO_SOURCE name [tags...]`.
    fn pp_save_to_source(&mut self, tag: &str, words: &[&str]) -> Response {
        let (_, mut session) = match self.pp_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let Some(source) = session.source.clone() else {
            return err(
                tag,
                status::CONFLICT_STATE,
                "408 Session has no loaded source",
            );
        };
        if !source.starts_with("/db/") {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 SAVE_TO_SOURCE needs a database source in this model",
            );
        }
        if let Err(mut e) = self.pp_persist(&session) {
            e.tag = tag.to_string();
            return e;
        }
        session.dirty.clear();
        session.raw_changed.clear();
        session.raw_unit = session.raw.clone();
        self.push_event(format!("#e# pp save {}", session.name));
        self.pp_store(tag, session)
    }

    /// Native `PP GET name [parameter]`; parameter values travel as 315 rows.
    fn pp_get(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(3..=4).contains(&words.len()) {
            return err(tag, status::BAD_REQUEST, "400 PP GET requires a session");
        }
        let (_, session) = match self.pp_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let wanted = words.get(3).copied().unwrap_or("*");
        if wanted == "*" {
            let mut names: Vec<&String> = session.params.keys().collect();
            names.sort();
            let lines = names
                .into_iter()
                .map(|k| format!("{k}={}", session.params[k]))
                .collect();
            return parameter_reply(tag, lines);
        }
        match session.params.get(wanted) {
            Some(value) => parameter_reply(tag, vec![format!("{wanted}={value}")]),
            // Native C-Gate 3.4.0.2001 (owned capture, P8.05 diagnostics).
            None => err(tag, 460, &format!("460 No such parameter: {wanted}")),
        }
    }

    /// Native `PP SET name parameter value...`.
    fn pp_set(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 5 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP SET requires a session, parameter and value",
            );
        }
        if words[3].is_empty() || words[3].contains('#') {
            return err(tag, status::BAD_REQUEST, "400 Invalid parameter name");
        }
        let (_, mut session) = match self.pp_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        // Values arrive mK-quoted (`quote_value`: `"a\ b\"c\\d"`); native
        // dequotes on store, so readback observes the raw value. The
        // remainder of the line after the parameter name is the value.
        let raw = words[4..].join(" ");
        let value = dequote_value(&raw);
        session.params.insert(words[3].to_string(), value.clone());
        session.dirty.insert(words[3].to_string());
        if let Some(unit_type) = session.unit_type.clone() {
            if let Some(spec) = self.spec_for(&unit_type) {
                if let Some(parameter) = spec.iter().find(|parameter| parameter.name == words[3]) {
                    if let Ok(layout) = unitspec::ParameterLayout::for_param(parameter) {
                        let (start, count) = layout.logical_range();
                        if let Some(end) = start.checked_add(count).filter(|end| *end <= 65_536) {
                            if session.raw.len() < end {
                                session.raw.resize(end, Some(0));
                                session.raw_unit.resize(end, None);
                            }
                            let mut bytes = session.raw[start..end]
                                .iter()
                                .map(|byte| byte.unwrap_or(0))
                                .collect::<Vec<_>>();
                            if layout.encode_into(parameter, &value, &mut bytes).is_ok() {
                                for (offset, byte) in bytes.into_iter().enumerate() {
                                    session.raw[start + offset] = Some(byte);
                                    session.raw_changed.insert(start + offset);
                                }
                            }
                        }
                    }
                }
            }
        }
        self.pp_store(tag, session)
    }

    /// Native `PP INFO name [parameter]`: schema envelope.
    ///
    /// With a unitspec directory configured and a matching `<Type>.xml`,
    /// elements come from the real specification (names, types, layout
    /// and ranges verbatim); otherwise scalar-int elements are
    /// synthesized with no `Address`, so spaced-byte flows fail with an
    /// explicit schema error instead of guessing hardware layout.
    fn pp_info(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(3..=4).contains(&words.len()) {
            return err(tag, status::BAD_REQUEST, "400 PP INFO requires a session");
        }
        let (_, session) = match self.pp_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        if session.physical_load == PpPhysicalLoadState::Invalidated {
            return err(
                tag,
                408,
                "408 Physical PP loaded identity is invalidated; LOAD again",
            );
        }
        let wanted = words.get(3).copied().unwrap_or("*");
        let unit_type = match &session.physical_load {
            PpPhysicalLoadState::Loaded(identity) => Some(identity.unit_type.clone()),
            _ => session.unit_type.clone(),
        };
        if let Some(unit_type) = unit_type {
            if let Some(spec) = self.spec_for(&unit_type) {
                return self.spec_info(tag, &session, &spec, wanted);
            }
        }
        let mut names: Vec<&String> = if wanted == "*" {
            session.params.keys().collect()
        } else {
            match session.params.keys().find(|k| *k == wanted) {
                Some(k) => vec![k],
                None => return err(tag, status::NOT_FOUND, "404 Parameter not found"),
            }
        };
        names.sort();
        let mut xml = Self::pp_info_root(&session);
        for name in names {
            xml.push_str(&format!(
                "<Param><Name>{}</Name><Type>int</Type><BitSize>8</BitSize><ArraySize>1</ArraySize><BitAddress>0</BitAddress><MinValue>0</MinValue><MaxValue>255</MaxValue><Value>{}</Value></Param>",
                xml_escape(name),
                xml_escape(&session.params[name]),
            ));
        }
        xml.push_str("</Parameters>");
        Self::info_envelope(tag, &xml)
    }

    fn pp_info_root(session: &PpSession) -> String {
        match &session.physical_load {
            PpPhysicalLoadState::Loaded(identity) => format!(
                "<Parameters UnitType=\"{}\" FirmwareVersion=\"{}\" Source=\"{}\">",
                xml_escape(&identity.unit_type),
                xml_escape(&identity.firmware),
                xml_escape(&identity.source),
            ),
            _ => "<Parameters>".to_string(),
        }
    }

    /// Schema envelope shared by both INFO sources.
    fn info_envelope(tag: &str, xml: &str) -> Response {
        Response {
            tag: tag.to_string(),
            lines: vec!["343-Begin XML snippet".to_string(), format!("347-{xml}")],
            final_text: "344 End XML snippet".to_string(),
            status: 344,
        }
    }

    /// INFO rows straight from a parsed specification document.
    fn spec_info(
        &self,
        tag: &str,
        session: &PpSession,
        spec: &[unitspec::SpecParam],
        wanted: &str,
    ) -> Response {
        let selected: Vec<&unitspec::SpecParam> = if wanted == "*" {
            spec.iter().collect()
        } else {
            match spec.iter().find(|p| p.name == wanted) {
                Some(p) => vec![p],
                None => {
                    return err(tag, status::NOT_FOUND, "404 Parameter not found");
                }
            }
        };
        let mut xml = Self::pp_info_root(session);
        for param in selected {
            xml.push_str("<Param>");
            for (key, value) in &param.document_fields {
                xml.push_str(&format!("<{key}>{}</{key}>", xml_escape(value)));
            }
            // Current staged value rides along for readback coherence.
            if let Some(value) = session.params.get(&param.name) {
                xml.push_str(&format!("<Value>{}</Value>", xml_escape(value)));
            }
            xml.push_str("</Param>");
        }
        xml.push_str("</Parameters>");
        Self::info_envelope(tag, &xml)
    }

    /// Native `PP RESET_TO_DEFAULTS name`.
    ///
    /// With a matching specification configured, parameters reset to
    /// catalogue defaults (native behavior); otherwise the reset keeps
    /// identity only, since defaults are unknown (documented limit).
    fn pp_reset(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP RESET_TO_DEFAULTS requires a session",
            );
        }
        let (_, mut session) = match self.pp_admin_session(tag, words) {
            Ok(v) => v,
            Err(r) => return r,
        };
        if let Some(unit_type) = session.unit_type.clone() {
            if let Some(spec) = self.spec_for(&unit_type) {
                session.params = spec
                    .iter()
                    .filter_map(|p| {
                        p.get("DefaultValue")
                            .map(|d| (p.name.clone(), d.to_string()))
                    })
                    .collect();
                session.dirty = session.params.keys().cloned().collect();
                session.raw = Self::pp_default_raw(&spec, &session.params);
                if session.raw_unit.len() < session.raw.len() {
                    session.raw_unit.resize(session.raw.len(), None);
                }
                session.raw_changed = (0..session.raw.len()).collect();
                return self.pp_store(tag, session);
            }
        }
        session
            .params
            .retain(|k, _| matches!(k.as_str(), "UnitType" | "FirmwareVersion" | "CatalogNumber"));
        session.dirty = session.params.keys().cloned().collect();
        self.pp_store(tag, session)
    }

    /// Native `PP QUICKGET database-unit [parameter]`.
    fn pp_quickget(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(3..=4).contains(&words.len()) || !valid_target(words[2]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP QUICKGET requires a database unit",
            );
        }
        // Toolkit's QuickGet class rejects the recorded NP fragment
        // `401 Element … not found` (issues #161/#167); the mock phrases its
        // missing-unit refusals in the same canonical DB family shape the
        // native records capture
        // (rust/testdata/fixtures/native_cgate_cross_kind_oid_mutations.json:
        // `401 Bad object or device ID: Element <element> not found.`).
        let element_not_found = || {
            err(
                tag,
                status::ABSENT,
                &format!(
                    "401 Bad object or device ID: Element {requested} not found.",
                    requested = words[2]
                ),
            )
        };
        let Some((proj_name, net, addr)) = self.unit_of(words[2]) else {
            return element_not_found();
        };
        if proj_name != self.current.clone().unwrap_or_default() {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let Some(unit) = self
            .projects
            .get(&proj_name)
            .and_then(|p| p.networks.get(&net))
            .and_then(|n| n.units.get(&addr))
        else {
            return element_not_found();
        };
        let pp_values = self.stored_unit_pp_values(&proj_name, unit);
        let wanted = words.get(3).copied().unwrap_or("*");
        if wanted == "*" {
            let mut values = unit.fields.clone();
            values.extend(pp_values);
            let mut names: Vec<&String> = values.keys().collect();
            names.sort();
            let lines = names
                .into_iter()
                .map(|k| format!("{k}={}", values[k]))
                .collect();
            return parameter_reply(tag, lines);
        }
        if let Some(value) = pp_values.get(wanted) {
            return parameter_reply(tag, vec![format!("{wanted}={value}")]);
        }
        // Same fallback as database reads so both paths agree.
        let value = unit.field(wanted);
        if value.is_empty() && !unit.fields.contains_key(wanted) {
            if wanted == "CatalogNumber" {
                return parameter_reply(tag, vec!["CatalogNumber=null".to_string()]);
            }
            return err(tag, status::NOT_FOUND, "404 Parameter not found");
        }
        parameter_reply(tag, vec![format!("{wanted}={value}")])
    }

    /// Native `PP COPY lock source destination [tags...]`: lock-gated
    /// acceptance; byte-copy semantics are not modeled (documented).
    fn pp_copy(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 5 || !valid_target(words[3]) || !valid_target(words[4]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 PP COPY requires a lock, source and destination",
            );
        }
        if !self.locks.contains_key(words[2]) {
            return err(tag, status::NOT_FOUND, "404 Lock not found");
        }
        ok(tag, vec![], "200 OK")
    }

    /// Native label clear helpers. `CLEAREDLT` is the guarded OEM unit
    /// operation; `CLEAR application unit [key]` is the standard
    /// confirmation-only point-to-point cache command.
    fn label_clear(&mut self, tag: &str, words: &[&str]) -> Response {
        if words
            .get(1)
            .is_some_and(|word| word.eq_ignore_ascii_case("CLEAR"))
        {
            if !matches!(words.len(), 4 | 5) {
                return err(
                    tag,
                    status::BAD_REQUEST,
                    "400 LABEL CLEAR requires an application, unit-id and optional key-number",
                );
            }
            let parts = words[2]
                .trim_start_matches('/')
                .split('/')
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>();
            let application = match parts.as_slice() {
                [_, application] | [_, _, application] => {
                    application.strip_prefix('$').map_or_else(
                        || application.parse::<u8>().ok(),
                        |hex| u8::from_str_radix(hex, 16).ok(),
                    )
                }
                _ => None,
            };
            let Some(application) = application else {
                return err(tag, status::BAD_REQUEST, "400 Invalid label application");
            };
            if !((48..=95).contains(&application) || matches!(application, 202 | 203)) {
                return err(tag, 402, "402 Application does not support labels");
            }
            let Ok(_unit) = words[3].parse::<u8>() else {
                return err(tag, status::BAD_REQUEST, "400 Invalid label unit-id");
            };
            let _key = match words.get(4) {
                Some(word) => match word.parse::<u8>() {
                    Ok(key @ 1..=8) => Some(key),
                    _ => {
                        return err(
                            tag,
                            status::BAD_REQUEST,
                            "400 Label key-number must be in 1..8",
                        )
                    }
                },
                None => None,
            };
            return ok(tag, vec![], "200 OK");
        }

        if words.len() != 3 || !words[1].eq_ignore_ascii_case("CLEAREDLT") {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 LABEL only supports CLEAR or CLEAREDLT in this model",
            );
        }
        if !valid_target(words[2]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid clear target");
        }
        self.push_event(format!("#e# labels cleared {}", words[2]));
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: "200 OK.".to_string(),
            status: status::OK,
        }
    }

    /// Native scalar `SET`. The one evidenced network-runtime form is
    /// `SET //PROJECT/NET Retries 0`; every other non-Address form remains
    /// closed. `SET source-path Address new-address` is the independent
    /// physical-address mutation below.
    fn scalar_set(&mut self, tag: &str, words: &[&str]) -> Response {
        if words
            .get(2)
            .is_some_and(|field| field.eq_ignore_ascii_case("Retries"))
        {
            return self.scalar_set_retries(tag, words);
        }
        if words.len() != 4 || !words[2].eq_ignore_ascii_case("Address") {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 SET requires a source path and Address destination",
            );
        }
        if !valid_target(words[1]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid source path");
        }
        let addr: i64 = words[3].parse().unwrap_or(-1);
        if !(0..=255).contains(&addr) {
            return err(tag, status::BAD_REQUEST, "400 Invalid destination address");
        }
        let Some((proj_name, net, src)) = self.unit_of(words[1]) else {
            return err(tag, status::NOT_FOUND, "404 Unit not found");
        };
        if proj_name != self.current.clone().unwrap_or_default() {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let addr = addr as u8;
        let parent = words[1]
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or(words[1]);
        let dest = format!("{parent}/{addr}");
        // Existence before occupancy so a missing source is never masked
        // by an occupied destination. The move is physical-only: the
        // database record stays put, so verification observes
        // `database_unchanged`, exactly like native.
        {
            let network = self
                .projects
                .get_mut(&proj_name)
                .and_then(|p| p.networks.get_mut(&net));
            match network {
                None => return err(tag, status::NOT_FOUND, "404 Network not found"),
                Some(network) => {
                    if !network.physical.contains_key(&src) {
                        return err(tag, status::ABSENT, "401 Unit not found");
                    }
                    if network.physical.contains_key(&addr) {
                        return err(tag, status::CONFLICT_EXISTS, "409 Destination occupied");
                    }
                    let mut unit = network
                        .physical
                        .remove(&src)
                        .expect("source presence checked");
                    unit.address = addr;
                    network.physical.insert(addr, unit);
                }
            }
        }
        self.push_event(format!("#e# unit moved {src} {addr}"));
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("200 OK: {dest}"),
            status: status::OK,
        }
    }

    /// Native-evidenced volatile retry preparation used by guarded Toolkit
    /// physical workflows. The exact accepted value is zero; it causes no
    /// PCI traffic, database mutation or event.
    fn scalar_set_retries(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 || words[3] != "0" {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 SET network Retries requires the exact value 0",
            );
        }
        let Some(path) = words[1].strip_prefix("//") else {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 SET network Retries requires an exact //PROJECT/NET path",
            );
        };
        let parts = path.split('/').collect::<Vec<_>>();
        let [project, network] = parts.as_slice() else {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 SET network Retries requires an exact //PROJECT/NET path",
            );
        };
        if project.is_empty() || !valid_name(project) {
            return err(tag, status::BAD_REQUEST, "400 Invalid network path");
        }
        let Ok(network) = network.parse::<u8>() else {
            return err(tag, status::BAD_REQUEST, "400 Invalid network path");
        };
        if self.current.as_deref() != Some(*project) {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let Some(record) = self
            .projects
            .get_mut(*project)
            .and_then(|project| project.networks.get_mut(&network))
        else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        record.retries = 0;
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("200 OK: //{project}/{network}"),
            status: status::OK,
        }
    }

    /// Mock-only `MOCK BUS-DEL network-path address`: drop one
    /// physical-bus record while leaving the database untouched.
    ///
    /// There is deliberately no native counterpart — physical presence
    /// is physical reality, not a C-Gate command. Fixture setup (and the
    /// serial-commissioning topology, which needs a database unit with
    /// no physical counterpart) is its only use. The database record,
    /// if any, is left alone.
    fn mock_bus_del(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 MOCK BUS-DEL requires a network path and address",
            );
        }
        let addr: i64 = words[3].parse().unwrap_or(-1);
        if !(0..=255).contains(&addr) {
            return err(tag, status::BAD_REQUEST, "400 Invalid bus address");
        }
        let (project, net) = match self.resolve_network_mut(words) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return e;
            }
        };
        let current = self.current.clone().unwrap_or_default();
        if !project.is_empty() && project != current {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let Some(network) = self
            .projects
            .get_mut(&current)
            .and_then(|p| p.networks.get_mut(&net))
        else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        if network.physical.remove(&(addr as u8)).is_none() {
            return err(tag, status::NOT_FOUND, "404 No physical unit at address");
        }
        self.push_event(format!("#e# mock bus-del {addr}"));
        ok(tag, vec![], "200 OK")
    }

    /// Record one newly materialized durable Application, never a runtime
    /// announcement of a label already present after LOAD.
    pub(crate) fn record_application_created(
        &mut self,
        project: &str,
        network: u8,
        application: u8,
    ) {
        if let Some(owner) = self
            .projects
            .get_mut(project)
            .and_then(|project| project.networks.get_mut(&network))
        {
            owner.application_creation_order.record(application);
        }
    }

    fn application_path_parts(path: &str) -> Option<(&str, u8, u8)> {
        let parts = path.strip_prefix("//")?.split('/').collect::<Vec<_>>();
        let [project, network, application] = parts.as_slice() else {
            return None;
        };
        Some((project, network.parse().ok()?, application.parse().ok()?))
    }

    fn record_application_path(&mut self, path: &str) {
        if let Some((project, network, application)) = Self::application_path_parts(path) {
            self.record_application_created(project, network, application);
        }
    }

    fn forget_application_path(&mut self, path: &str) {
        if let Some((project, network, application)) = Self::application_path_parts(path) {
            if let Some(owner) = self
                .projects
                .get_mut(project)
                .and_then(|project| project.networks.get_mut(&network))
            {
                owner.application_creation_order.forget(application);
            }
        }
    }

    fn record_new_application_label(&mut self, field: &str) {
        if !self.db_fields.contains_key(field) {
            if let Some(path) = field.strip_suffix("/TagName") {
                self.record_application_path(path);
            }
        }
    }

    /// Retain known owner positions through a complete replacement. Unique
    /// OIDs can identify readdresses, but never supply creation chronology.
    /// Unknown existing labels remain unknown; only genuinely new children
    /// acquire the submitted creation order.
    fn replacement_application_order(
        &self,
        target: &DbXmlTarget,
        object: &ParsedDbXmlObject,
    ) -> Option<(u8, ApplicationCreationOrder)> {
        if target.kind == DbXmlKind::Application {
            let (project, network, source) = Self::application_path_parts(&target.path)?;
            let mut order = self
                .projects
                .get(project)?
                .networks
                .get(&network)?
                .application_creation_order
                .clone();
            order.readdress(source, object.address);
            return Some((network, order));
        }
        if target.kind != DbXmlKind::Network {
            return None;
        }
        let source = target.path.rsplit_once('/')?.1.parse::<u8>().ok()?;
        let previous = self.projects.get(&target.project)?.networks.get(&source)?;
        let prefix = format!("//{}/{source}/", target.project);
        let old = self
            .db_fields
            .keys()
            .filter_map(|field| {
                field
                    .strip_prefix(&prefix)?
                    .strip_suffix("/TagName")?
                    .parse::<u8>()
                    .ok()
            })
            .collect::<std::collections::BTreeSet<_>>();
        let submitted = object
            .children
            .iter()
            .filter(|child| child.kind == DbXmlKind::Application)
            .collect::<Vec<_>>();
        let destinations = submitted
            .iter()
            .map(|child| child.address)
            .collect::<HashSet<_>>();
        let old_identities = self
            .db_pending
            .values()
            .filter(|pending| {
                pending.project == target.project
                    && pending.element == "Application"
                    && pending
                        .path
                        .as_deref()
                        .and_then(Self::application_path_parts)
                        .is_some_and(|(project, network, _)| {
                            project == target.project && network == source
                        })
            })
            .collect::<Vec<_>>();
        let mut mapping = HashMap::new();
        let mut retained = HashSet::new();
        // Only one-to-one identity matches may carry a readdressed position.
        // Repeated-OID XML selection remains the separate existing xml_order.
        for pending in &old_identities {
            if old_identities
                .iter()
                .filter(|other| other.oid == pending.oid)
                .count()
                != 1
            {
                continue;
            }
            let matches = submitted
                .iter()
                .filter(|child| child.oid == pending.oid)
                .collect::<Vec<_>>();
            if let [child] = matches.as_slice() {
                if let Some(address) = pending
                    .path
                    .as_deref()
                    .and_then(Self::application_path_parts)
                    .map(|(_, _, address)| address)
                    .filter(|address| old.contains(address))
                {
                    mapping.insert(address, child.address);
                    retained.insert(child.address);
                }
            }
        }
        // CGL labels can have no typed/OID mirror; their stable address still
        // identifies the same retained owner during a complete replacement.
        for address in old {
            if !mapping.contains_key(&address)
                && destinations.contains(&address)
                && retained.insert(address)
            {
                mapping.insert(address, address);
            }
        }
        let mut order = previous.application_creation_order.clone();
        order.addresses = order
            .addresses
            .iter()
            .filter_map(|address| mapping.get(address).copied())
            .collect();
        for child in submitted {
            if !retained.contains(&child.address) {
                order.record(child.address);
            }
        }
        Some((object.address, order))
    }

    /// Remap `db_fields`/`objects` keys from one unit path to another,
    /// using an exact-or-`/` boundary (shared by renames and moves).
    fn remap_prefix(&mut self, from: &str, to: &str) {
        if let (
            Some((project, network, source)),
            Some((destination_project, destination_network, destination)),
        ) = (
            Self::application_path_parts(from),
            Self::application_path_parts(to),
        ) {
            if project == destination_project && network == destination_network {
                if let Some(owner) = self
                    .projects
                    .get_mut(project)
                    .and_then(|project| project.networks.get_mut(&network))
                {
                    owner
                        .application_creation_order
                        .readdress(source, destination);
                }
            }
        }
        let application_aliases = Self::application_path_parts(from)
            .zip(Self::application_path_parts(to))
            .filter(
                |((project, network, _), (destination_project, destination_network, _))| {
                    project == destination_project && network == destination_network
                },
            )
            .map(|((project, network, source), (_, _, destination))| {
                (
                    format!("//{project}/{network}-APPLICATION-{source}"),
                    format!("//{project}/{network}-APPLICATION-{destination}"),
                    format!("{from}-GROUP-"),
                    format!("{to}-GROUP-"),
                )
            });
        // Group moves carry their own hyphen alias
        // (`//P/N/A-GROUP-G`); slash remapping alone leaves it stale.
        let group_alias = Self::group_path_parts(from)
            .zip(Self::group_path_parts(to))
            .filter(
                |(
                    (project, network, application, _),
                    (destination_project, destination_network, destination_application, _),
                )| {
                    project == destination_project
                        && network == destination_network
                        && application == destination_application
                },
            )
            .map(
                |((project, network, application, source), (_, _, _, destination))| {
                    (
                        format!("//{project}/{network}/{application}-GROUP-{source}"),
                        format!("//{project}/{network}/{application}-GROUP-{destination}"),
                    )
                },
            );
        let slash = format!("{from}/");
        self.db_fields = std::mem::take(&mut self.db_fields)
            .into_iter()
            .map(|(k, v)| {
                if k == from {
                    (to.to_string(), v)
                } else if let Some(rest) = k.strip_prefix(&slash) {
                    (format!("{to}/{rest}"), v)
                } else {
                    (k, v)
                }
            })
            .collect();
        self.objects = std::mem::take(&mut self.objects)
            .into_iter()
            .map(|k| {
                if let Some((old_root, new_root, old_group, new_group)) = &application_aliases {
                    if &k == old_root {
                        return new_root.clone();
                    }
                    if let Some(rest) = k.strip_prefix(old_group) {
                        return format!("{new_group}{rest}");
                    }
                }
                if let Some((old_group, new_group)) = &group_alias {
                    if &k == old_group {
                        return new_group.clone();
                    }
                }
                if k == from {
                    to.to_string()
                } else if let Some(rest) = k.strip_prefix(&slash) {
                    format!("{to}/{rest}")
                } else {
                    k
                }
            })
            .collect();
        self.cgl_runtime = std::mem::take(&mut self.cgl_runtime)
            .into_iter()
            .map(|key| {
                if key == from {
                    to.to_string()
                } else if let Some(rest) = key.strip_prefix(&slash) {
                    format!("{to}/{rest}")
                } else {
                    key
                }
            })
            .collect();
        // Level parents travel with the rename; identities are unchanged.
        for level in self.db_levels.values_mut() {
            if level.parent == from {
                level.parent = to.to_string();
            } else if let Some(rest) = level.parent.strip_prefix(&slash) {
                level.parent = format!("{to}/{rest}");
            }
        }
        let renamed_project = if from.matches('/').count() == 2 {
            Some((
                from.trim_start_matches('/').to_string(),
                to.trim_start_matches('/').to_string(),
            ))
        } else {
            None
        };
        for object in self.db_pending.values_mut() {
            if object.parent == from {
                object.parent = to.to_string();
            } else if let Some(rest) = object.parent.strip_prefix(&slash) {
                object.parent = format!("{to}/{rest}");
            }
            if let Some(path) = object.path.as_mut() {
                if *path == from {
                    *path = to.to_string();
                } else if let Some(rest) = path.strip_prefix(&slash) {
                    *path = format!("{to}/{rest}");
                }
            }
            if let Some((source, destination)) = &renamed_project {
                if object.project == *source {
                    object.project = destination.clone();
                }
            }
        }
        if renamed_project.is_some() {
            let pending = std::mem::take(&mut self.db_pending);
            for object in pending.into_values() {
                self.insert_db_pending_object(object);
            }
        }
    }

    /// Native `ENABLE REMOVE address`.
    fn enable_remove(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 ENABLE REMOVE requires an address",
            );
        }
        if !valid_target(words[2]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid enable address");
        }
        ok(tag, vec![], "200 OK")
    }

    /// Native `EVENT ON|OFF|e[+0-9]s[0-9]c[0-9]`: accept a subscription.
    ///
    /// Setting is stateless here (200 on any valid mode); the per-
    /// connection mode lives with the transport, which filters delivery
    /// and answers a bare `EVENT` query (`306 <mode>`) from session
    /// state — this shared model holds no per-connection modes.
    fn event_sub(&mut self, tag: &str, words: &[&str]) -> Response {
        let Some(word) = words.get(1) else {
            return err(tag, status::BAD_REQUEST, "400 EVENT requires a mode");
        };
        let mut mode = EventMode::OFF;
        match mode.apply_native(word) {
            Ok(()) => ok(tag, vec![], "200 OK."),
            Err(reason) => err(tag, 408, &format!("408 Operation failed: {reason}")),
        }
    }

    /// Native `GETSTATE address`: snapshot of an already loaded network.
    ///
    /// Lines are plain `state=`/`level=` observations (no consumer parses
    /// them structurally today); the reply status carries completion.
    fn getstate(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 || !valid_target(words[1]) {
            return err(tag, status::BAD_REQUEST, "400 GETSTATE requires an address");
        }
        let Some((proj_name, net)) = self.network_of(words[1]) else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        if proj_name != self.current.clone().unwrap_or_default() {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let Some(network) = self
            .projects
            .get(&proj_name)
            .and_then(|p| p.networks.get(&net))
        else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        let state = match network.state {
            NetworkState::Closed => "closed",
            NetworkState::Open => "open",
            NetworkState::Syncing => "syncing",
            NetworkState::Ok => "ok",
        };
        let mut lines = vec![format!("state={state}")];
        let mut levels: Vec<(&(u8, u8), &u8)> = network.levels.iter().collect();
        levels.sort();
        lines.extend(
            levels
                .into_iter()
                .map(|((app, group), level)| format!("level={app}/{group}={level}")),
        );
        ok(tag, lines, "200 OK")
    }

    /// Handle a here-document command: the `COMMAND << DELIMITER` line plus
    /// the already-collected document body (delimiter line excluded).
    /// Supports scalar and evidenced complete typed-object `DBSETXML path`
    /// plus bounded CGL 1.1 `CGL IMPORT project` label-graph documents.
    pub fn handle_document(&mut self, line: &str, document: &str) -> Response {
        self.pending_exit = None;
        let response = self.handle_document_command(line, document);
        if response.status < 400 {
            self.rebuild_oid_index_after(line);
        }
        response
    }

    fn handle_document_command(&mut self, line: &str, document: &str) -> Response {
        let cmd = match parse_command(line) {
            Ok(c) => c,
            Err(e) => {
                return Response {
                    tag: String::new(),
                    lines: Vec::new(),
                    final_text: format!("400 {e}"),
                    status: status::BAD_REQUEST,
                }
            }
        };
        if self.access == AccessLevel::Config {
            return err(
                &cmd.tag,
                status::CONNECTION_REFUSED,
                "421 Access refused for interface level",
            );
        }
        let words: Vec<&str> = cmd.body.split_whitespace().collect();
        let upper: Vec<String> = words.iter().map(|w| w.to_ascii_uppercase()).collect();
        if upper.first().is_some_and(|word| word == "FILE") {
            return crate::file::command(self, tag_of(&cmd), &cmd.body, Some(document));
        }
        if upper.len() >= 2 && upper[0] == "DBSETXML" {
            if words.len() != 2 || !valid_target(words[1]) {
                return err(
                    tag_of(&cmd),
                    status::BAD_REQUEST,
                    "400 DBSETXML requires a path",
                );
            }
            if let Some(response) = self.tag_database_document(tag_of(&cmd), words[1], document) {
                return response;
            }
            let parts = words[1]
                .trim_start_matches('/')
                .split('/')
                .collect::<Vec<_>>();
            if parts.len() == 4 && parts[2].eq_ignore_ascii_case("p") {
                return self.dbsetxml_unit(tag_of(&cmd), words[1], document);
            }
            if let Some(oid) = words[1].strip_prefix('!') {
                if !oid.contains('/') {
                    if let Some(path) = self
                        .selected_duplicate_unit_path(oid)
                        .or_else(|| self.unique_unit_path_by_oid(oid))
                    {
                        return self.dbsetxml_unit(tag_of(&cmd), &path, document);
                    }
                }
            }
            let typed_path = words[1].starts_with('!')
                || matches!(parts.as_slice(), [network] if network.parse::<u8>().is_ok())
                || matches!(parts.as_slice(), [_, network] if network.parse::<u8>().is_ok())
                || matches!(parts.as_slice(), [_, network, application]
                    if network.parse::<u8>().is_ok() && application.parse::<u8>().is_ok())
                || matches!(parts.as_slice(), [_, network, application, group]
                    if network.parse::<u8>().is_ok()
                        && application.parse::<u8>().is_ok()
                        && group.parse::<u8>().is_ok())
                || matches!(parts.as_slice(), [_, network, application, group, level]
                    if network.parse::<u8>().is_ok()
                        && application.parse::<u8>().is_ok()
                        && group.parse::<u8>().is_ok()
                        && level.parse::<u8>().is_ok());
            if typed_path {
                return self.dbsetxml_typed(tag_of(&cmd), words[1], document);
            }
            self.db_fields
                .insert(words[1].to_string(), document.to_string());
            self.mirror_unit_field(words[1], document.trim_end_matches('\n'));
            return ok(tag_of(&cmd), vec![], "200 OK");
        }
        if upper.len() >= 2 && upper[0] == "CGL" && upper[1] == "IMPORT" {
            return service::cgl::import(self, tag_of(&cmd), &words, document);
        }
        err(
            tag_of(&cmd),
            status::BAD_REQUEST,
            "400 Command does not accept a document",
        )
    }

    /// Replace one complete database Unit from a bounded XML document.
    ///
    /// Native DBSETXML is an object replacement, not a PP transfer. The
    /// document may therefore move the database address or replace its OID,
    /// while the physical inventory remains untouched. Known scalar and PP
    /// rows are decoded into the durable model. A normalized scalar/PP
    /// template is retained for later DBGETXML projection; the observed
    /// original mapper discards comments and unmodeled namespaced markup.
    fn dbsetxml_unit(&mut self, tag: &str, path: &str, document: &str) -> Response {
        if document.len() > 16 * 1024 * 1024 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBSETXML document exceeds 16 MiB",
            );
        }
        let upper = document.to_ascii_uppercase();
        if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBSETXML does not accept DTD or entity declarations",
            );
        }
        // Native C-Gate reports every SAX failure as 446 without mutation.
        let parsed = match roxmltree::Document::parse(document) {
            Ok(parsed) => parsed,
            Err(error) => return err(tag, 446, &format!("446 Unable to set XML: {error}")),
        };
        let root = parsed.root_element();
        if let Some(detail) = native_unit_validation_failure(root) {
            return err(tag, 446, &format!("446 Unable to set XML: {detail}"));
        }
        if root.tag_name().namespace().is_some() || root.tag_name().name() != "Unit" {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBSETXML complete object must have a Unit root",
            );
        }
        let Some((project_name, network_address, old_address)) = Self::split_unit(path) else {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBSETXML requires a unit path",
            );
        };
        if !self.projects.contains_key(&project_name) {
            return err(tag, 440, NO_TAG_DATABASE);
        }
        if self.current.as_deref() != Some(project_name.as_str()) {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let Some(old_unit) = self
            .projects
            .get(&project_name)
            .and_then(|project| project.networks.get(&network_address))
            .and_then(|network| network.units.get(&old_address))
            .cloned()
        else {
            return err(tag, status::ABSENT, "401 Unit not found");
        };

        let parsed_unit = match parse_db_xml_unit(root) {
            Ok(unit) => unit,
            Err(error) if error == DB_XML_UNIT_NAME_REQUIRED => {
                return db_xml_missing_unit_name(tag, false)
            }
            Err(error) => return err(tag, status::BAD_REQUEST, &format!("400 {error}")),
        };
        let oid = parsed_unit.oid.clone();
        let new_address = parsed_unit.address;
        let network = &self.projects[&project_name].networks[&network_address];
        if new_address != old_address && network.units.contains_key(&new_address) {
            return err(
                tag,
                status::CONFLICT_EXISTS,
                "409 DBSETXML destination unit address already exists",
            );
        }
        if oid != old_unit.oid && self.active_db_oids(&project_name).contains(&oid) {
            return err(
                tag,
                status::CONFLICT_EXISTS,
                "409 DBSETXML OID already exists in the selected project",
            );
        }

        let fields = parsed_unit.fields;
        let unit_type = fields.get("UnitType").cloned().unwrap_or_default();
        let firmware = fields.get("FirmwareVersion").cloned().unwrap_or_default();
        let serial = fields.get("SerialNumber").cloned().unwrap_or_default();
        let new_unit = Unit {
            address: new_address,
            unit_type,
            serial,
            serial_alternates: Vec::new(),
            firmware,
            fields,
            oid: oid.clone(),
            created_by_new: old_unit.created_by_new,
        };
        let network = self
            .projects
            .get_mut(&project_name)
            .and_then(|project| project.networks.get_mut(&network_address))
            .expect("validated DBSETXML network");
        network.units.remove(&old_address);
        network.units.insert(new_address, new_unit.clone());
        if old_address != new_address {
            if let Some(address) = network
                .unit_xml_order
                .iter_mut()
                .find(|address| **address == old_address)
            {
                *address = new_address;
            }
        }
        let pending_key = format!("{project_name}\u{1f}{}", old_unit.oid);
        if self.db_pending.get(&pending_key).is_some_and(|pending| {
            pending.element == "Unit" && pending.path.as_deref() == Some(path)
        }) {
            self.db_pending.remove(&pending_key);
        }
        self.known_oids.insert(oid.clone());
        self.remove_unit_document_metadata(&project_name, &old_unit.oid, old_address);
        let document_key = Self::addressed_unit_document_key(&project_name, &oid, new_address);
        self.unit_documents
            .insert(document_key.clone(), parsed_unit.document);
        self.unit_pp_fields
            .insert(document_key.clone(), parsed_unit.pp_fields);
        self.unit_pp_values
            .insert(document_key, parsed_unit.pp_values);

        let old_prefix = format!("//{project_name}/{network_address}/p/{old_address}");
        let new_prefix = format!("//{project_name}/{network_address}/p/{new_address}");
        self.db_fields.retain(|key, _| {
            !(key == &old_prefix
                || key.starts_with(&(old_prefix.clone() + "/"))
                || key == &new_prefix
                || key.starts_with(&(new_prefix.clone() + "/")))
        });
        for (name, value) in &new_unit.fields {
            self.db_fields
                .insert(format!("{new_prefix}/{name}"), value.clone());
        }
        self.objects.remove(&old_prefix);
        self.objects.insert(new_prefix);
        self.retire_inactive_db_oids(std::slice::from_ref(&old_unit.oid));
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("301 OID={oid}"),
            status: 301,
        }
    }

    /// Replace one evidenced complete Level, NetVar, Group, Application or
    /// Network tree. Parsing, target resolution, collision checks and the
    /// complete mutation run on a clone; the live model changes only after
    /// every descendant has been accepted.
    fn dbsetxml_typed(&mut self, tag: &str, path: &str, document: &str) -> Response {
        if path.strip_prefix('!').is_some_and(|oid| {
            self.duplicated_unit_oid_in_current_project(oid.split('/').next().unwrap_or(""))
                && self
                    .selected_cross_network_oid_path(oid.split('/').next().unwrap_or(""))
                    .is_none()
        }) {
            return err(
                tag,
                status::CONFLICT_EXISTS,
                "409 Ambiguous duplicate Unit OID; use its path",
            );
        }
        if document.len() > 16 * 1024 * 1024 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBSETXML document exceeds 16 MiB",
            );
        }
        let upper = document.to_ascii_uppercase();
        if upper.contains("<!DOCTYPE") || upper.contains("<!ENTITY") {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBSETXML does not accept DTD or entity declarations",
            );
        }
        let parsed_document = match roxmltree::Document::parse(document) {
            Ok(parsed) => parsed,
            Err(error) => return err(tag, 446, &format!("446 Unable to set XML: {error}")),
        };
        if let Some(response) = self.tag_database_document(tag, path, document) {
            return response;
        }
        let object = match parse_db_xml_object(parsed_document.root_element()) {
            Ok(object) => object,
            Err(error) if error == DB_XML_UNIT_NAME_REQUIRED => {
                return db_xml_missing_unit_name(tag, true)
            }
            Err(error) if error == DB_XML_GROUP_DLT_DUPLICATE_COLLECTION => {
                return err(tag, 446, "446 Unable to set XML: ValidationException: Element 'TagsDLT' occurs more than once. (parent class: com.clipsal.cgate.tag.model.Group  location: /Group/TagsDLT");
            }
            Err(error) => return err(tag, status::BAD_REQUEST, &format!("400 {error}")),
        };
        let target = match self.resolve_db_xml_target(path) {
            Ok(target) => target,
            Err((code, error)) => return err(tag, code, &format!("{code} {error}")),
        };
        if target.kind != object.kind {
            return err(
                tag,
                status::BAD_REQUEST,
                &format!(
                    "400 DBSETXML {} document does not match {} target",
                    object.kind.element(),
                    target.kind.element()
                ),
            );
        }
        let mut staged = self.clone();
        if let Err((code, error)) = staged.apply_db_xml_replacement(&target, &object) {
            return err(tag, code, &format!("{code} {error}"));
        }
        if object.kind == DbXmlKind::Network
            && object
                .extras
                .children
                .iter()
                .any(|xml| xml.starts_with("<Languages>"))
        {
            let sequence = staged.projects[&target.project].networks[&object.address].created_seq;
            let record = match TagNetwork::parse(document, Some(object.address), sequence) {
                Ok(record) => record,
                Err(error) => return err(tag, 400, &format!("400 {error}")),
            };
            staged.register_tag_network(&target.project, record);
        }
        let oid = object.oid.clone();
        *self = staged;
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("301 OID={oid}"),
            status: 301,
        }
    }

    fn resolve_db_xml_target(&self, raw: &str) -> Result<DbXmlTarget, (u16, String)> {
        let Some(project) = self.current.as_deref() else {
            return Err((status::NOT_FOUND, "No project selected".to_string()));
        };
        let pending_target = |object: &DbPendingObject| -> Option<DbXmlTarget> {
            let kind = match object.element.as_str() {
                "Level" => DbXmlKind::Level,
                "NetVar" => DbXmlKind::NetVar,
                "Group" => DbXmlKind::Group,
                "Application" => DbXmlKind::Application,
                _ => return None,
            };
            let path = object.path.clone()?;
            let parent = path
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string())?;
            Some(DbXmlTarget {
                project: project.to_string(),
                path,
                parent,
                kind,
                oid: object.oid.clone(),
            })
        };

        if let Some(oid) = raw
            .strip_prefix('!')
            .and_then(|value| value.split('/').next())
        {
            if let Some(network) = self
                .projects
                .get(project)
                .and_then(|record| record.networks.values().find(|network| network.oid == oid))
            {
                return Ok(DbXmlTarget {
                    project: project.to_string(),
                    path: format!("//{project}/{}", network.address),
                    parent: format!("//{project}/Installation/Project"),
                    kind: DbXmlKind::Network,
                    oid: oid.to_string(),
                });
            }
            if let Some(object) = self.pending_object(project, oid) {
                if let Some(target) = pending_target(object) {
                    return Ok(target);
                }
            }
            if let Some(level) = self.db_levels.values().find(|level| {
                level.oid == oid
                    && level.parent.starts_with(&format!("//{project}/"))
                    && !level.netvar
            }) {
                return Ok(DbXmlTarget {
                    project: project.to_string(),
                    path: format!("{}/{}", level.parent, level.address),
                    parent: level.parent.clone(),
                    kind: DbXmlKind::Level,
                    oid: level.oid.clone(),
                });
            }
            return Err((status::ABSENT, "Object not found".to_string()));
        }

        let path = if raw.starts_with("//") {
            raw.trim_end_matches('/').to_string()
        } else {
            format!("//{project}/{}", raw.trim_matches('/'))
        };
        let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
        if parts.first().copied() != Some(project) {
            if parts
                .first()
                .is_some_and(|name| !self.projects.contains_key(*name))
            {
                return Err((440, NO_TAG_DATABASE[4..].to_string()));
            }
            return Err((status::NOT_FOUND, "Project not selected".to_string()));
        }
        match parts.as_slice() {
            [_, network] => {
                let network = network
                    .parse::<u8>()
                    .map_err(|_| (status::BAD_REQUEST, "Invalid network path".to_string()))?;
                let record = self
                    .projects
                    .get(project)
                    .and_then(|record| record.networks.get(&network))
                    .ok_or_else(|| (status::ABSENT, "Network not found".to_string()))?;
                Ok(DbXmlTarget {
                    project: project.to_string(),
                    path,
                    parent: format!("//{project}/Installation/Project"),
                    kind: DbXmlKind::Network,
                    oid: record.oid.clone(),
                })
            }
            [_, _, _] | [_, _, _, _] => self
                .db_pending
                .values()
                .find(|object| object.project == project && object.path.as_deref() == Some(&path))
                .and_then(pending_target)
                .ok_or_else(|| {
                    (
                        status::ABSENT,
                        "Typed object identity is not available".to_string(),
                    )
                }),
            [_, _, _, _, _] => self
                .db_levels
                .values()
                .find(|level| {
                    !level.netvar && format!("{}/{}", level.parent, level.address) == path
                })
                .map(|level| DbXmlTarget {
                    project: project.to_string(),
                    path,
                    parent: level.parent.clone(),
                    kind: DbXmlKind::Level,
                    oid: level.oid.clone(),
                })
                .ok_or_else(|| (status::ABSENT, "Level not found".to_string())),
            _ => Err((
                status::BAD_REQUEST,
                "Invalid DBSETXML object path".to_string(),
            )),
        }
    }

    fn apply_db_xml_replacement(
        &mut self,
        target: &DbXmlTarget,
        object: &ParsedDbXmlObject,
    ) -> Result<(), (u16, String)> {
        let old_oids = self.db_xml_subtree_oids(target);
        let mut submitted_oids = Vec::new();
        db_xml_object_oids(object, &mut submitted_oids);
        let mut kinds_by_oid: HashMap<&str, Vec<&str>> = HashMap::new();
        for (oid, kind) in &submitted_oids {
            kinds_by_oid.entry(oid).or_default().push(kind);
        }
        // The owned captures admit Application+Unit, repeated Units, and
        // repeated Applications with independently addressed descendants in a
        // complete Network. Other collisions
        // still need a wider identity migration or their own native evidence.
        let unsupported_duplicate = kinds_by_oid.iter().any(|(oid, kinds)| {
            if kinds.len() < 2 {
                return false;
            }
            let units = kinds.iter().filter(|kind| **kind == "Unit").count();
            let applications = kinds.iter().filter(|kind| **kind == "Application").count();
            // Native keeps one OID index in which the object registered last
            // wins, walking Applications (and descendants) before Units in
            // each Network. Any number of same-OID Units, optionally with one
            // leaf Application, is therefore losslessly selectable.
            let unit_shape = units > 0 && applications <= 1 && units + applications == kinds.len();
            let app_list = if object.kind == DbXmlKind::Network && kinds.len() == applications {
                let list = object
                    .children
                    .iter()
                    .filter(|child| child.kind == DbXmlKind::Application && child.oid == **oid)
                    .collect::<Vec<_>>();
                list.len() == applications
                    && list.len() <= u16::MAX as usize
                    && list
                        .iter()
                        .all(|child| child.extras == DbXmlExtras::default())
            } else {
                false
            };
            object.kind != DbXmlKind::Network || !(unit_shape || app_list)
        });
        if unsupported_duplicate {
            return Err((
                status::CONFLICT_EXISTS,
                "DBSETXML document contains unsupported duplicate OIDs".to_string(),
            ));
        }
        let active = self.active_db_oids(&target.project);
        if submitted_oids.iter().any(|(oid, _)| {
            active.contains(oid)
                && (!old_oids.contains(oid)
                    || (target.kind == DbXmlKind::Network
                        && self.selected_cross_network_oid_path(oid).is_some()))
                && !self.admitted_cross_network_oid(target, object, oid)
        }) {
            return Err((
                status::CONFLICT_EXISTS,
                "DBSETXML OID already exists in the selected project".to_string(),
            ));
        }
        let destination = if target.kind == DbXmlKind::Network {
            format!("//{}/{}", target.project, object.address)
        } else {
            format!("{}/{}", target.parent, object.address)
        };
        if target.kind == DbXmlKind::Application
            && self.duplicated_application_oid(&target.project, &target.oid)
            && destination != target.path
        {
            return Err((
                status::CONFLICT_EXISTS,
                "DBSETXML duplicate Application replacement requires the same Address".to_string(),
            ));
        }
        if destination != target.path && self.database_address_exists(&destination) {
            return Err((
                status::CONFLICT_EXISTS,
                "DBSETXML destination Address already exists".to_string(),
            ));
        }

        let old_network = if target.kind == DbXmlKind::Network {
            self.projects
                .get(&target.project)
                .and_then(|project| {
                    target
                        .path
                        .rsplit_once('/')
                        .and_then(|(_, address)| address.parse::<u8>().ok())
                        .and_then(|address| project.networks.get(&address))
                })
                .cloned()
        } else {
            None
        };
        let xml_order = (target.kind == DbXmlKind::Application)
            .then(|| {
                self.db_pending
                    .values()
                    .find(|candidate| {
                        candidate.project == target.project
                            && candidate.path.as_deref() == Some(target.path.as_str())
                    })
                    .and_then(|candidate| candidate.xml_order)
            })
            .flatten();
        let application_order = self.replacement_application_order(target, object);
        self.remove_db_xml_subtree(target, &old_oids);
        if object.kind == DbXmlKind::Network {
            self.insert_db_xml_network(&target.project, object, old_network.as_ref())?;
        } else {
            self.insert_db_xml_object(&target.project, &target.parent, object, xml_order)?;
        }
        if let Some((address, order)) = application_order {
            if let Some(network) = self
                .projects
                .get_mut(&target.project)
                .and_then(|project| project.networks.get_mut(&address))
            {
                network.application_creation_order = order;
            }
        }
        self.retire_inactive_db_oids(&old_oids.into_iter().collect::<Vec<_>>());
        Ok(())
    }

    fn admitted_cross_network_oid(
        &self,
        target: &DbXmlTarget,
        object: &ParsedDbXmlObject,
        oid: &str,
    ) -> bool {
        if target.kind != DbXmlKind::Network || object.kind != DbXmlKind::Network {
            return false;
        }
        let Some(record) = self.projects.get(&target.project) else {
            return false;
        };
        if record.networks.len() != 2 || !record.networks.contains_key(&object.address) {
            return false;
        }
        let Some(other) = record
            .networks
            .keys()
            .copied()
            .find(|address| *address != object.address)
        else {
            return false;
        };
        // Exactly one object in the submitted Network carries this OID;
        // unrelated siblings do not affect the shared identity.
        let mut submitted = Vec::new();
        db_xml_object_oids(object, &mut submitted);
        if submitted
            .iter()
            .filter(|(candidate, _)| candidate == oid)
            .count()
            != 1
        {
            return false;
        }
        let new_unit_record = object.units.iter().find(|unit| unit.oid == oid);
        let new_unit = new_unit_record.is_some();
        let new_application = object.children.iter().any(|child| {
            child.kind == DbXmlKind::Application
                && child.oid == oid
                && child.children.is_empty()
                && child.extras == DbXmlExtras::default()
        });
        if !new_unit && !new_application {
            return false;
        }
        let other_units = record.networks[&other]
            .units
            .values()
            .filter(|unit| unit.oid == oid)
            .collect::<Vec<_>>();
        let other_applications = self
            .db_pending
            .values()
            .filter(|pending| {
                pending.project == target.project
                    && pending.element == "Application"
                    && pending.oid == oid
                    && pending.path.as_deref().is_some_and(|path| {
                        path.rsplit_once('/').is_some_and(|(parent, _)| {
                            parent == format!("//{}/{other}", target.project)
                        })
                    })
            })
            .collect::<Vec<_>>();
        if other_units.len() + other_applications.len() != 1
            || (new_application && !other_applications.is_empty())
        {
            return false;
        }
        if new_unit_record.is_some_and(|unit| {
            other_units
                .first()
                .is_some_and(|other| other.address == unit.address)
        }) {
            return false;
        }
        // Both captured shapes use undecorated leaf Applications; the XML
        // extension store is keyed by OID and cannot retain two different
        // decorations on a shared identity.
        self.db_xml_extras
            .get(&Self::unit_document_key(&target.project, oid))
            .is_none_or(|extras| extras == &DbXmlExtras::default())
    }

    fn active_db_oids(&self, project: &str) -> HashSet<String> {
        let mut output = HashSet::new();
        if let Some(record) = self.projects.get(project) {
            output.extend(self.named_project_oid(project).map(str::to_string));
            output.extend(Self::tag_network_oids(record));
            for network in record.networks.values() {
                output.insert(network.oid.clone());
                output.insert(network.interface_oid.clone());
                output.extend(network.units.values().map(|unit| unit.oid.clone()));
                if let Some(extras) = self
                    .db_xml_extras
                    .get(&Self::unit_document_key(project, &network.oid))
                {
                    let mut language_oids = Vec::new();
                    db_xml_language_oids(extras, &mut language_oids);
                    output.extend(language_oids.into_iter().map(|(oid, _)| oid));
                }
            }
        }
        output.extend(
            self.db_pending
                .values()
                .filter(|object| object.project == project)
                .map(|object| object.oid.clone()),
        );
        output.extend(
            self.db_levels
                .values()
                .filter(|level| level.parent.starts_with(&format!("//{project}/")))
                .map(|level| level.oid.clone()),
        );
        output
    }

    fn retire_inactive_db_oids(&mut self, candidates: &[String]) {
        for oid in candidates {
            let active = self.projects.values().any(|project| {
                self.named_project_oid(&project.name) == Some(oid.as_str())
                    || Self::tag_network_oids(project).contains(oid)
                    || project.networks.values().any(|network| {
                        network.oid == *oid
                            || network.interface_oid == *oid
                            || network.units.values().any(|unit| unit.oid == *oid)
                    })
            }) || self.db_pending.values().any(|object| object.oid == *oid)
                || self.db_levels.values().any(|level| level.oid == *oid);
            if active {
                self.known_oids.insert(oid.clone());
                self.objects.insert(format!("!{oid}"));
                continue;
            }
            self.known_oids.remove(oid);
            self.objects.remove(&format!("!{oid}"));
            let prefix = format!("!{oid}/");
            self.db_fields
                .retain(|path, _| path != &format!("!{oid}") && !path.starts_with(&prefix));
        }
    }

    fn db_xml_subtree_oids(&self, target: &DbXmlTarget) -> HashSet<String> {
        let slash = format!("{}/", target.path);
        let mut output = HashSet::from([target.oid.clone()]);
        output.extend(
            self.db_pending
                .values()
                .filter(|object| {
                    object.project == target.project
                        && object
                            .path
                            .as_ref()
                            .is_some_and(|path| path == &target.path || path.starts_with(&slash))
                })
                .map(|object| object.oid.clone()),
        );
        output.extend(
            self.db_levels
                .values()
                .filter(|level| {
                    let path = format!("{}/{}", level.parent, level.address);
                    path == target.path || path.starts_with(&slash)
                })
                .map(|level| level.oid.clone()),
        );
        if target.kind == DbXmlKind::Network {
            if let Some(network) = self.projects.get(&target.project).and_then(|project| {
                target
                    .path
                    .rsplit_once('/')
                    .and_then(|(_, address)| address.parse::<u8>().ok())
                    .and_then(|address| project.networks.get(&address))
            }) {
                output.insert(network.interface_oid.clone());
                output.extend(network.units.values().map(|unit| unit.oid.clone()));
                if let Some(extras) = self
                    .db_xml_extras
                    .get(&Self::unit_document_key(&target.project, &network.oid))
                {
                    let mut language_oids = Vec::new();
                    db_xml_language_oids(extras, &mut language_oids);
                    output.extend(language_oids.into_iter().map(|(oid, _)| oid));
                }
            }
        }
        output
    }

    fn remove_db_xml_subtree(&mut self, target: &DbXmlTarget, old_oids: &HashSet<String>) {
        if target.kind == DbXmlKind::Application {
            self.forget_application_path(&target.path);
        }
        let slash = format!("{}/", target.path);
        let dash = format!("{}-", target.path);
        let removed_units = if target.kind == DbXmlKind::Network {
            let address = target
                .path
                .rsplit_once('/')
                .and_then(|(_, address)| address.parse::<u8>().ok());
            address
                .and_then(|address| {
                    self.projects
                        .get_mut(&target.project)
                        .and_then(|project| project.networks.remove(&address))
                })
                .map(|network| network.units.into_values().collect::<Vec<_>>())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        for unit in removed_units {
            self.remove_unit_document_metadata(&target.project, &unit.oid, unit.address);
        }
        self.db_fields.retain(|path, _| {
            path != &target.path && !path.starts_with(&slash) && !path.starts_with(&dash)
        });
        self.objects.retain(|path| {
            path != &target.path
                && !path.starts_with(&slash)
                && !path.starts_with(&dash)
                && !path
                    .strip_prefix('!')
                    .is_some_and(|oid| old_oids.contains(oid))
        });
        self.db_pending.retain(|_, object| {
            object.project != target.project
                || !match object.path.as_deref() {
                    Some(path) => path == target.path.as_str() || path.starts_with(&slash),
                    None => old_oids.contains(&object.oid),
                }
        });
        self.db_levels.retain(|_, level| {
            let path = format!("{}/{}", level.parent, level.address);
            path != target.path && !path.starts_with(&slash)
        });
        for oid in old_oids {
            self.db_xml_extras
                .remove(&Self::unit_document_key(&target.project, oid));
        }
    }

    fn store_db_xml_extras(&mut self, project: &str, oid: &str, extras: &DbXmlExtras) {
        let key = Self::unit_document_key(project, oid);
        if extras == &DbXmlExtras::default() {
            self.db_xml_extras.remove(&key);
        } else {
            self.db_xml_extras.insert(key, extras.clone());
        }
    }

    fn insert_db_xml_object(
        &mut self,
        project: &str,
        parent: &str,
        object: &ParsedDbXmlObject,
        xml_order: Option<u16>,
    ) -> Result<String, (u16, String)> {
        let path = format!("{parent}/{}", object.address);
        let mut fields = HashMap::from([
            ("Address".to_string(), object.address.to_string()),
            ("TagName".to_string(), object.tag.clone()),
        ]);
        // Persist an admitted Application/Group Description alongside TagName
        // so scalar DBGET, DBGETXML export and PROJECT SAVE all observe it.
        if let Some(description) = object
            .description
            .as_deref()
            .filter(|text| !text.is_empty())
        {
            fields.insert("Description".to_string(), description.to_string());
        }
        if let Some(value) = object.value {
            fields.insert("Value".to_string(), value.to_string());
        }
        let pending = DbPendingObject {
            oid: object.oid.clone(),
            project: project.to_string(),
            parent: parent.to_string(),
            element: object.kind.element().to_string(),
            fields,
            path: Some(path.clone()),
            xml_order,
        };
        self.insert_db_pending_object(pending);
        self.known_oids.insert(object.oid.clone());
        self.objects.insert(format!("!{}", object.oid));
        self.objects.insert(path.clone());
        self.db_fields
            .insert(format!("{path}/TagName"), object.tag.clone());
        // Use the scalar Description store so DBGET, DBGETXML, PROJECT SAVE
        // and copies observe one value. Replacement already retired the old
        // subtree fields; an omitted Description therefore stays absent,
        // while same-path DBADDSAFE re-creation keeps its canonical value.
        if let Some(description) = &object.description {
            self.db_fields
                .insert(format!("{path}/Description"), description.clone());
            if let Some(pending) = self.db_pending.values_mut().find(|candidate| {
                candidate.project == project
                    && candidate.oid == object.oid
                    && candidate.path.as_deref() == Some(path.as_str())
            }) {
                pending
                    .fields
                    .insert("Description".to_string(), description.clone());
            }
        }
        self.store_db_xml_extras(project, &object.oid, &object.extras);

        match object.kind {
            DbXmlKind::Level => {
                self.db_levels.insert(
                    format!("{project}\u{1f}{}", object.oid),
                    DbLevel {
                        oid: object.oid.clone(),
                        parent: parent.to_string(),
                        address: object.address,
                        tag: object.tag.clone(),
                        value: object.value,
                        raw_value: None,
                        netvar: false,
                    },
                );
            }
            DbXmlKind::NetVar => {
                self.db_levels.insert(
                    format!("{project}\u{1f}{}", object.oid),
                    DbLevel {
                        oid: object.oid.clone(),
                        parent: parent.to_string(),
                        address: object.address,
                        tag: object.tag.clone(),
                        value: None,
                        raw_value: None,
                        netvar: true,
                    },
                );
                for child in &object.children {
                    self.insert_db_xml_object(project, &path, child, None)?;
                }
            }
            DbXmlKind::Group => {
                self.objects
                    .insert(format!("{parent}-GROUP-{}", object.address));
                for child in &object.children {
                    self.insert_db_xml_object(project, &path, child, None)?;
                }
            }
            DbXmlKind::Application => {
                self.record_application_path(&path);
                self.objects
                    .insert(format!("{parent}-APPLICATION-{}", object.address));
                for child in &object.children {
                    self.insert_db_xml_object(project, &path, child, None)?;
                }
            }
            DbXmlKind::Network => {
                return Err((
                    status::BAD_REQUEST,
                    "Nested Network is unsupported".to_string(),
                ));
            }
        }
        Ok(path)
    }

    fn insert_db_xml_network(
        &mut self,
        project: &str,
        object: &ParsedDbXmlObject,
        previous: Option<&Network>,
    ) -> Result<(), (u16, String)> {
        let interface = object.interface.as_ref().ok_or_else(|| {
            (
                status::BAD_REQUEST,
                "DBSETXML Network is missing Interface".to_string(),
            )
        })?;
        let (state, retries, physical, levels) = previous
            .map(|network| {
                (
                    network.state,
                    network.retries,
                    network.physical.clone(),
                    network.levels.clone(),
                )
            })
            .unwrap_or((NetworkState::Closed, 2, HashMap::new(), HashMap::new()));
        let units = object
            .units
            .iter()
            .map(|unit| {
                let unit_type = unit.fields.get("UnitType").cloned().unwrap_or_default();
                let firmware = unit
                    .fields
                    .get("FirmwareVersion")
                    .cloned()
                    .unwrap_or_default();
                let serial = unit.fields.get("SerialNumber").cloned().unwrap_or_default();
                let created_by_new = previous
                    .and_then(|network| {
                        network
                            .units
                            .values()
                            .find(|candidate| candidate.oid == unit.oid)
                    })
                    .is_some_and(|candidate| candidate.created_by_new);
                (
                    unit.address,
                    Unit {
                        address: unit.address,
                        unit_type,
                        serial,
                        serial_alternates: Vec::new(),
                        firmware,
                        fields: unit.fields.clone(),
                        oid: unit.oid.clone(),
                        created_by_new,
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        let created_seq = previous.map_or_else(
            || self.projects.get(project).map_or(1, next_network_seq),
            |network| network.created_seq,
        );
        let network = Network {
            oid: object.oid.clone(),
            interface_oid: interface.oid.clone(),
            address: object.address,
            name: object.tag.clone(),
            iface_type: interface.interface_type.clone(),
            iface_addr: interface.interface_address.clone(),
            state,
            retries,
            units,
            unit_xml_order: object.units.iter().map(|unit| unit.address).collect(),
            application_creation_order: previous
                .map_or_else(ApplicationCreationOrder::known, |network| {
                    network.application_creation_order.clone()
                }),
            // Native replaces the Network at its existing list position.
            created_seq,
            physical,
            levels,
        };
        self.projects
            .get_mut(project)
            .ok_or_else(|| (status::NOT_FOUND, "Project not found".to_string()))?
            .networks
            .insert(object.address, network);
        self.known_oids.insert(object.oid.clone());
        self.known_oids.insert(interface.oid.clone());
        self.store_db_xml_extras(project, &object.oid, &object.extras);
        self.store_db_xml_extras(project, &interface.oid, &interface.extras);
        let path = format!("//{project}/{}", object.address);
        for unit in &object.units {
            self.known_oids.insert(unit.oid.clone());
            let unit_path = format!("{path}/p/{}", unit.address);
            self.objects.insert(unit_path.clone());
            for (name, value) in &unit.fields {
                self.db_fields
                    .insert(format!("{unit_path}/{name}"), value.clone());
            }
            let document_key = Self::addressed_unit_document_key(project, &unit.oid, unit.address);
            self.unit_documents
                .insert(document_key.clone(), unit.document.clone());
            self.unit_pp_fields
                .insert(document_key.clone(), unit.pp_fields.clone());
            self.unit_pp_values
                .insert(document_key, unit.pp_values.clone());
        }
        let repeated_app_oid = object.children.iter().any(|child| {
            child.kind == DbXmlKind::Application
                && object
                    .children
                    .iter()
                    .filter(|other| other.kind == DbXmlKind::Application && other.oid == child.oid)
                    .count()
                    > 1
        });
        for (position, child) in object.children.iter().enumerate() {
            let xml_order = if repeated_app_oid && child.kind == DbXmlKind::Application {
                Some(u16::try_from(position).map_err(|_| {
                    (
                        status::CONFLICT_EXISTS,
                        "Too many Application children".to_string(),
                    )
                })?)
            } else {
                None
            };
            self.insert_db_xml_object(project, &path, child, xml_order)?;
        }
        Ok(())
    }

    /// Native `DBADDSAFE parent element address name`.
    fn dbadd(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 5 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBADDSAFE requires a parent, element, address and name",
            );
        }
        if !valid_target(words[1]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid parent path");
        }
        let element = words[2].to_ascii_uppercase();
        if !matches!(
            element.as_str(),
            "NETWORK" | "APPLICATION" | "GROUP" | "UNIT" | "LEVEL" | "NETVAR"
        ) {
            return err(tag, status::BAD_REQUEST, "400 Unknown database element");
        }
        let addr: i64 = words[3].parse().unwrap_or(-1);
        if !(0..=255).contains(&addr) {
            return err(tag, status::BAD_REQUEST, "400 Invalid database address");
        }
        let name = words[4..].join(" ");
        if name.is_empty() || name.contains('#') {
            return err(tag, status::BAD_REQUEST, "400 Invalid tag name");
        }
        let Some((proj_name, net)) = self.network_of(words[1]) else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        if proj_name != self.current.clone().unwrap_or_default() {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let addr = addr as u8;
        if element == "UNIT" {
            let proj = self.projects.get_mut(&proj_name).expect("network resolved");
            let network = proj.networks.get_mut(&net).expect("network resolved");
            if network.units.contains_key(&addr) {
                return err(tag, status::CONFLICT_EXISTS, "409 Unit already exists");
            }
            let mut unit = Unit::blank(addr, &name);
            while self.known_oids.contains(&unit.oid) {
                unit.oid = fresh_oid();
            }
            let oid = unit.oid.clone();
            network.units.insert(addr, unit.clone());
            // A new unit is both databased and physically present.
            network.physical.insert(addr, unit);
            self.known_oids.insert(oid.clone());
            self.objects.insert(format!("{}-unit-{addr}", words[1]));
            self.push_event(format!("#e# db unit {addr} added"));
            return Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("301 OID={oid}"),
                status: 301,
            };
        }
        if element == "LEVEL" || element == "NETVAR" {
            // Native answers Level creation with a single 301 OID line which
            // the caller resolves via `!oid/OID` (expecting a single 342
            // reply). Any continuation line would break the caller's
            // exactly-one-match check, so the reply carries no extra lines.
            // The record keeps the evidenced fields only: native sets
            // Level/Address here and leaves Level/Value NULL for the caller
            // to initialize (NetVar values are never initialized).
            let oid = self.issue_oid();
            self.objects.insert(format!("!{oid}"));
            self.db_levels.insert(
                oid.clone(),
                DbLevel {
                    oid: oid.clone(),
                    parent: words[1].to_string(),
                    address: addr,
                    tag: name,
                    value: None,
                    raw_value: None,
                    netvar: element == "NETVAR",
                },
            );
            self.push_event("#e# db level added".to_string());
            return Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("301 OID={oid}"),
                status: 301,
            };
        }
        self.objects
            .insert(format!("{}-{element}-{addr}", words[1]));
        if matches!(element.as_str(), "APPLICATION" | "GROUP") {
            // These addressable objects must be owned by the same typed tree
            // that DBGETXML, persistence and later edits use. An opaque tag
            // field alone acknowledges data that disappears from export.
            let parent = words[1].trim_end_matches('/');
            let path = format!("{parent}/{addr}");
            let existing = self
                .db_pending
                .values()
                .find(|record| {
                    record.project == proj_name && record.path.as_deref() == Some(path.as_str())
                })
                .map(|record| record.oid.clone());
            // Same-path re-creation keeps the canonical scalar Description:
            // `description: None` below never overwrites the stored value.
            let oid = existing.unwrap_or_else(|| self.issue_oid());
            let object = ParsedDbXmlObject {
                kind: if element == "APPLICATION" {
                    DbXmlKind::Application
                } else {
                    DbXmlKind::Group
                },
                oid,
                tag: name,
                address: addr,
                value: None,
                interface: None,
                units: Vec::new(),
                children: Vec::new(),
                extras: DbXmlExtras::default(),
                description: None,
            };
            if let Err((code, message)) =
                self.insert_db_xml_object(&proj_name, parent, &object, None)
            {
                return err(tag, code, &format!("{code} {message}"));
            }
            return Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("301 OID={}", object.oid),
                status: 301,
            };
        }
        ok(tag, vec![], "200 OK")
    }

    /// Remint every `<OID>uuid</OID>` embedded in copied XML extras so a
    /// subtree copy shares no label identity with its source. Namespaces,
    /// attributes and markup shape travel verbatim; only the identities are
    /// fresh (via the staged OID allocator, hence disjoint from all issued
    /// outer OIDs). Equal source identities stay equal through `inner`.
    fn remap_copy_extras(
        staged: &mut Self,
        extras: &DbXmlExtras,
        inner: &mut HashMap<String, String>,
    ) -> DbXmlExtras {
        let mut remapped = extras.clone();
        for child in &mut remapped.children {
            let mut cursor = 0;
            while let Some(start) = child[cursor..].find("<OID>") {
                let open = cursor + start + "<OID>".len();
                let Some(close) = child[open..].find("</OID>") else {
                    break;
                };
                let close = open + close;
                let candidate = child[open..close].to_string();
                if valid_uuid(&candidate) {
                    let fresh = inner.get(&candidate).cloned().unwrap_or_else(|| {
                        let fresh = staged.issue_oid();
                        inner.insert(candidate.clone(), fresh.clone());
                        fresh
                    });
                    child.replace_range(open..close, &fresh);
                    cursor = open + fresh.len() + "</OID>".len();
                } else {
                    cursor = close + "</OID>".len();
                }
            }
        }
        remapped
    }

    /// Copy an ordinary typed subtree (`source` = `//PROJECT/NET/APP`[/`GROUP`[/`LEVEL`]]
    /// or a `//PROJECT/NET/APP` NetVar path) under `dest_parent` with a new
    /// address and tag.
    ///
    /// `root_element` names the admitted root (`Application`, `Group`,
    /// `NetVar` or `Level`); the caller owns parent-kind validation.
    /// Every descendant keeps its address, tag, value and sibling order
    /// under fresh identities; the source tree is unchanged. Scalar mirrors,
    /// XML extras (including embedded TagDLT/Languages label OIDs, which are
    /// reminted so the copy shares no identity with its source) and legacy
    /// typed levels without a pending mirror travel with their owners.
    /// Returns the new root OID.
    fn copy_application_subtree(
        &mut self,
        project: &str,
        source: &str,
        dest_parent: &str,
        dest_address: u8,
        dest_tag: &str,
        root_element: &str,
    ) -> Result<String, (u16, String)> {
        let mut staged = self.clone();
        let mut subtree: Vec<DbPendingObject> = staged
            .db_pending
            .values()
            .filter(|object| {
                object.project == project
                    && (object.path.as_deref() == Some(source)
                        || object
                            .path
                            .as_deref()
                            .is_some_and(|path| path.starts_with(&format!("{source}/"))))
            })
            .cloned()
            .collect();
        subtree.sort_by_key(|object| object.path.as_deref().map(str::len).unwrap_or(0));
        let subtree_oids: HashSet<String> =
            subtree.iter().map(|object| object.oid.clone()).collect();
        let root_oid = if let Some(root) = subtree
            .iter()
            .find(|object| object.path.as_deref() == Some(source))
        {
            if root.element != root_element {
                return Err((
                    status::BAD_REQUEST,
                    format!("Copy source is not an {root_element}"),
                ));
            }
            root.oid.clone()
        } else if matches!(root_element, "Level" | "NetVar") {
            let (parent_of_source, root_address) = source.rsplit_once('/').ok_or((
                status::BAD_REQUEST,
                format!("Copy source is not an {root_element}"),
            ))?;
            let root_address: u8 = root_address.parse().map_err(|_| {
                (
                    status::BAD_REQUEST,
                    format!("Copy source is not an {root_element}"),
                )
            })?;
            let want_netvar = root_element == "NetVar";
            staged
                .db_levels
                .values()
                .find(|level| {
                    level.parent == parent_of_source
                        && level.address == root_address
                        && level.netvar == want_netvar
                        && level.parent.starts_with(&format!("//{project}/"))
                        && !staged
                            .db_pending
                            .values()
                            .any(|object| object.project == project && object.oid == level.oid)
                })
                .map(|level| level.oid.clone())
                .ok_or((status::ABSENT, format!("{root_element} not found")))?
        } else {
            return Err((status::ABSENT, format!("{root_element} not found")));
        };
        let dest_path = format!("{dest_parent}/{dest_address}");
        let mut oid_map: HashMap<String, String> = HashMap::new();
        for object in &subtree {
            oid_map.insert(object.oid.clone(), staged.issue_oid());
        }
        let legacy: Vec<(String, String, u8, bool)> = staged
            .db_levels
            .values()
            .filter(|level| {
                (level.parent == source
                    || level.parent.starts_with(&format!("{source}/"))
                    || level.oid == root_oid)
                    && level.parent.starts_with(&format!("//{project}/"))
                    && !subtree_oids.contains(&level.oid)
                    && !staged
                        .db_pending
                        .values()
                        .any(|object| object.project == project && object.oid == level.oid)
            })
            .map(|level| {
                (
                    level.oid.clone(),
                    level.parent.clone(),
                    level.address,
                    level.netvar,
                )
            })
            .collect();
        for (old, _, _, _) in &legacy {
            oid_map.insert(old.clone(), staged.issue_oid());
        }
        let owned_oids: HashSet<&str> = subtree_oids
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(root_oid.as_str()))
            .collect();
        if staged.db_pending.values().any(|object| {
            object.project == project
                && object.path.is_none()
                && object
                    .parent
                    .strip_prefix('!')
                    .is_some_and(|parent| owned_oids.contains(parent))
        }) {
            return Err((
                408,
                "Operation failed: copy source has incomplete descendants".to_string(),
            ));
        }
        let remap_path = |path: &str| {
            if path == source {
                dest_path.clone()
            } else if let Some(rest) = path.strip_prefix(&format!("{source}/")) {
                format!("{dest_path}/{rest}")
            } else {
                path.to_string()
            }
        };
        // Legacy NetVar roots have no pending mirror but require one for
        // `!oid` DBGETXML resolution. Materialize it here so the copied
        // NetVar is addressable both numerically and by OID.
        if root_element == "NetVar" && !subtree.iter().any(|object| object.oid == root_oid) {
            let new_oid = oid_map[&root_oid].clone();
            let skeleton = ParsedDbXmlObject {
                kind: DbXmlKind::NetVar,
                oid: new_oid,
                tag: dest_tag.to_string(),
                address: dest_address,
                description: None,
                value: None,
                interface: None,
                units: Vec::new(),
                children: Vec::new(),
                extras: DbXmlExtras::default(),
            };
            staged.insert_db_xml_object(project, dest_parent, &skeleton, None)?;
        }
        for object in &subtree {
            let Some(old_path) = object.path.clone() else {
                continue;
            };
            let new_oid = oid_map[&object.oid].clone();
            let new_path = remap_path(&old_path);
            let new_parent = new_path
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string())
                .unwrap_or_else(|| dest_parent.to_string());
            let new_address = new_path
                .rsplit_once('/')
                .and_then(|(_, address)| address.parse::<u8>().ok())
                .unwrap_or(dest_address);
            let kind = match object.element.as_str() {
                "Application" => DbXmlKind::Application,
                "Group" => DbXmlKind::Group,
                "NetVar" => DbXmlKind::NetVar,
                "Level" => DbXmlKind::Level,
                _ => continue,
            };
            let tag = if object.oid == root_oid {
                dest_tag.to_string()
            } else {
                object.fields.get("TagName").cloned().unwrap_or_default()
            };
            let skeleton = ParsedDbXmlObject {
                kind,
                oid: new_oid.clone(),
                tag,
                address: new_address,
                // Subtree copies preserve an admitted source Description
                // under the fresh descendant identity.
                description: object.fields.get("Description").cloned(),
                value: None,
                interface: None,
                units: Vec::new(),
                children: Vec::new(),
                extras: DbXmlExtras::default(),
            };
            staged.insert_db_xml_object(project, &new_parent, &skeleton, None)?;
            if object.element == "Level" {
                let mut pending = object.clone();
                pending.oid = new_oid;
                pending.parent = new_parent;
                pending.path = Some(new_path);
                if object.oid == root_oid {
                    pending
                        .fields
                        .insert("TagName".to_string(), dest_tag.to_string());
                    pending
                        .fields
                        .insert("Address".to_string(), dest_address.to_string());
                }
                staged.insert_db_pending_object(pending);
            }
        }
        let mut inner_map: HashMap<String, String> = HashMap::new();
        for object in &subtree {
            let new_oid = oid_map[&object.oid].clone();
            if object.element != "Level" {
                if let Some(key) = staged.pending_object_key(project, &new_oid) {
                    if let Some(pending) = staged.db_pending.get_mut(&key) {
                        for (name, value) in &object.fields {
                            if name != "Address" && name != "TagName" {
                                pending.fields.insert(name.clone(), value.clone());
                            }
                        }
                    }
                }
            }
            let old_extras_key = Self::unit_document_key(project, &object.oid);
            if let Some(extras) = staged.db_xml_extras.get(&old_extras_key).cloned() {
                let remapped = Self::remap_copy_extras(&mut staged, &extras, &mut inner_map);
                let new_extras_key = Self::unit_document_key(project, &new_oid);
                staged.db_xml_extras.insert(new_extras_key, remapped);
            }
        }
        for (old_oid, _, _, _) in &legacy {
            let new_oid = oid_map[old_oid].clone();
            let old_extras_key = Self::unit_document_key(project, old_oid);
            if let Some(extras) = staged.db_xml_extras.get(&old_extras_key).cloned() {
                let remapped = Self::remap_copy_extras(&mut staged, &extras, &mut inner_map);
                let new_extras_key = Self::unit_document_key(project, &new_oid);
                staged.db_xml_extras.insert(new_extras_key, remapped);
            }
        }
        let mut typed: Vec<(String, DbLevel)> = Vec::new();
        for object in &subtree {
            if !matches!(object.element.as_str(), "Level" | "NetVar") {
                continue;
            }
            let Some(old_key) = staged
                .db_levels
                .iter()
                .find_map(|(key, level)| (level.oid == object.oid).then(|| key.clone()))
            else {
                continue;
            };
            let mut record = staged.db_levels[&old_key].clone();
            let new_oid = oid_map[&object.oid].clone();
            record.oid = new_oid.clone();
            if object.oid == root_oid {
                record.parent = dest_parent.to_string();
                record.address = dest_address;
                record.tag = dest_tag.to_string();
            } else {
                record.parent = remap_path(&record.parent);
            }
            staged.objects.insert(format!("!{new_oid}"));
            typed.push((format!("{project}\u{1f}{new_oid}"), record));
        }
        for (old_oid, old_parent, old_address, netvar) in &legacy {
            let Some(old_key) = staged
                .db_levels
                .iter()
                .find_map(|(key, level)| (level.oid == *old_oid).then(|| key.clone()))
            else {
                continue;
            };
            let mut record = staged.db_levels[&old_key].clone();
            let new_oid = oid_map[old_oid].clone();
            record.oid = new_oid.clone();
            if *old_oid == root_oid {
                record.parent = dest_parent.to_string();
                record.address = dest_address;
                record.tag = dest_tag.to_string();
            } else {
                record.parent = remap_path(old_parent);
                record.address = *old_address;
            }
            record.netvar = *netvar;
            staged.objects.insert(format!("!{new_oid}"));
            typed.push((format!("{project}\u{1f}{new_oid}"), record));
        }
        for (key, record) in typed {
            staged.db_levels.insert(key, record);
        }
        let mirrors: Vec<(String, String)> = staged
            .db_fields
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, value) in &mirrors {
            let mut mapped: Option<String> = None;
            if key == source || key.starts_with(&format!("{source}/")) {
                mapped = Some(remap_path(key));
            } else if let Some(rest) = key.strip_prefix('!') {
                if let Some((oid, _)) = rest.split_once('/') {
                    if let Some(new_oid) = oid_map.get(oid) {
                        mapped = Some(key.replacen(oid, new_oid, 1));
                    }
                }
            }
            if let Some(mapped) = mapped {
                if mapped == format!("{dest_path}/TagName")
                    || mapped == format!("{dest_path}/Address")
                {
                    continue;
                }
                staged.db_fields.insert(mapped, value.clone());
            }
        }
        *self = staged;
        Ok(oid_map[&root_oid].clone())
    }

    /// Resolve a `DBCOPYSAFE` source word to its canonical numeric path and
    /// admitted root element.
    fn typed_copy_source(
        &self,
        project: &str,
        raw: &str,
    ) -> Result<Option<(String, String)>, (u16, String)> {
        if let Some(rest) = raw.strip_prefix('!') {
            if rest.contains('/') {
                return Ok(None);
            }
            if let Some(object) = self.pending_object(project, rest) {
                match object.element.as_str() {
                    "Application" | "Group" => {
                        let Some(path) = object.path.clone() else {
                            return Err((
                                408,
                                "Operation failed: copy source has no Address".to_string(),
                            ));
                        };
                        if !path.starts_with(&format!("//{project}/")) {
                            return Err((status::ABSENT, "Object not found".to_string()));
                        }
                        return Ok(Some((path, object.element.clone())));
                    }
                    _ => return Ok(None),
                }
            }
            let foreign_typed = self
                .db_pending
                .values()
                .any(|object| object.project != project && object.oid == rest)
                || self.db_levels.values().any(|level| {
                    level.oid == rest
                        && self
                            .network_of(&level.parent)
                            .is_some_and(|(owner, _)| owner != project)
                });
            if foreign_typed {
                return Err((status::ABSENT, "Object not found".to_string()));
            }
            return Ok(None);
        }
        if Self::split_unit(raw).is_some() {
            return Ok(None);
        }
        let trimmed = raw.trim_end_matches('/');
        let canonical = if trimmed.starts_with("//") {
            trimmed.to_string()
        } else {
            format!("//{trimmed}")
        };
        let parts: Vec<&str> = canonical.trim_start_matches('/').split('/').collect();
        if parts.len() < 3 || parts[0] != project {
            if parts.len() >= 3
                && parts.first().copied() != Some(project)
                && self.projects.contains_key(parts[0])
                && parts[1].parse::<u8>().is_ok()
                && parts[2].parse::<u8>().is_ok()
            {
                return Err((
                    status::ABSENT,
                    format!("Bad object or device ID: Element {raw} not found."),
                ));
            }
            return Ok(None);
        }
        let Ok(net) = parts[1].parse::<u8>() else {
            return Ok(None);
        };
        if !self
            .projects
            .get(project)
            .is_some_and(|record| record.networks.contains_key(&net))
        {
            return Ok(None);
        }
        if parts[2].parse::<u8>().is_err() {
            return Ok(None);
        }
        let missing = || {
            (
                status::ABSENT,
                format!("Bad object or device ID: Element {raw} not found."),
            )
        };
        match parts.len() {
            3 => {
                if self.db_pending.values().any(|object| {
                    object.project == project
                        && object.element == "Application"
                        && object.path.as_deref() == Some(canonical.as_str())
                }) {
                    Ok(Some((canonical, "Application".to_string())))
                } else {
                    Err(missing())
                }
            }
            4 => {
                if parts[3].parse::<u8>().is_err() {
                    return Ok(None);
                }
                if let Some(element) = self.db_pending.values().find_map(|object| {
                    (object.project == project
                        && matches!(object.element.as_str(), "Group" | "NetVar")
                        && object.path.as_deref() == Some(canonical.as_str()))
                    .then(|| object.element.clone())
                }) {
                    Ok(Some((canonical, element)))
                } else if self.db_levels.values().any(|level| {
                    level.netvar
                        && level.parent == format!("//{project}/{net}/{}", parts[2])
                        && level.address.to_string() == parts[3]
                }) {
                    Ok(Some((canonical, "NetVar".to_string())))
                } else {
                    Err(missing())
                }
            }
            5 => {
                if parts[3].parse::<u8>().is_err() || parts[4].parse::<u8>().is_err() {
                    return Ok(None);
                }
                let group_path = format!("//{project}/{net}/{}/{}", parts[2], parts[3]);
                let address: u8 = parts[4].parse().map_err(|_| missing())?;
                if self.db_pending.values().any(|object| {
                    object.project == project
                        && object.element == "Level"
                        && object.path.as_deref() == Some(canonical.as_str())
                }) || self
                    .db_levels
                    .values()
                    .any(|level| level.parent == group_path && level.address == address)
                {
                    Ok(Some((canonical, "Level".to_string())))
                } else {
                    Err(missing())
                }
            }
            _ => Ok(None),
        }
    }

    /// Resolve a `DBCOPYSAFE` parent word to its canonical numeric path,
    /// checking it exists and accepts `element` children.
    fn typed_copy_parent(
        &self,
        project: &str,
        raw: &str,
        element: &str,
    ) -> Result<String, (u16, String)> {
        if raw.starts_with('!') {
            return Err((
                status::ABSENT,
                "Bad object or device ID: OID copy parents are unsupported".to_string(),
            ));
        }
        let parent = raw.trim_end_matches('/').to_string();
        let parts: Vec<&str> = parent.trim_start_matches('/').split('/').collect();
        if parts.first().copied() != Some(project) {
            return Err((status::ABSENT, "Object not found".to_string()));
        }
        let bad_parent = || {
            (
                status::ABSENT,
                format!("Bad object or device ID: {element} parent not found."),
            )
        };
        match element {
            "Application" => {
                if parts.len() != 2 || parts[1].parse::<u8>().is_err() {
                    return Err(bad_parent());
                }
                Ok(parent)
            }
            "Group" | "NetVar" => {
                if parts.len() != 3 || parts[2].parse::<u8>().is_err() {
                    return Err(bad_parent());
                }
                let is_application = self.db_pending.values().any(|object| {
                    object.project == project
                        && object.element == "Application"
                        && object.path.as_deref() == Some(parent.as_str())
                });
                if is_application {
                    Ok(parent)
                } else {
                    Err(bad_parent())
                }
            }
            "Level" => {
                if parts.len() != 4 || parts[3].parse::<u8>().is_err() {
                    return Err(bad_parent());
                }
                let is_group = self.db_pending.values().any(|object| {
                    object.project == project
                        && object.element == "Group"
                        && object.path.as_deref() == Some(parent.as_str())
                });
                let app_path = format!("//{}/{}/{}", parts[0], parts[1], parts[2]);
                let is_netvar = self.db_pending.values().any(|object| {
                    object.project == project
                        && object.element == "NetVar"
                        && object.path.as_deref() == Some(parent.as_str())
                }) || self.db_levels.values().any(|level| {
                    level.netvar
                        && level.parent == app_path
                        && level.address.to_string() == parts[3]
                });
                if is_group || is_netvar {
                    Ok(parent)
                } else {
                    Err(bad_parent())
                }
            }
            _ => Err(bad_parent()),
        }
    }

    /// Native `DBCOPYSAFE source parent address name`.
    ///
    /// Known unit records duplicate with their fields; known levels
    /// duplicate as fresh records (new OID, caller-supplied parent,
    /// address and tag, value NULL) with the native 301 OID flow so the
    /// caller's level initializer runs. Ordinary typed Application, Group,
    /// NetVar and Level sources addressed numerically (or Applications and
    /// Groups by admitted `!oid`) duplicate as complete subtrees with
    /// fresh identities throughout, the caller-supplied address and tag at
    /// the root, retained descendant values and a 301 OID receipt; other
    /// objects are accepted opaquely.
    fn dbcopy(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 5 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBCOPYSAFE requires a source, parent, address and name",
            );
        }
        if !valid_target(words[1]) || !valid_target(words[2]) {
            return err(tag, status::BAD_REQUEST, "400 Invalid copy path");
        }
        if self.associated_raw_level_copy_source(words[1]) {
            return err(
                tag,
                408,
                "408 Operation failed: Associated raw Level subtree copy is unsupported",
            );
        }
        if words[1].strip_prefix('!').is_some_and(|oid| {
            self.duplicated_unit_oid_in_current_project(oid.split('/').next().unwrap_or(""))
                && self.selected_duplicate_unit_path(oid).is_none()
                && self.selected_cross_network_oid_path(oid).is_none()
        }) {
            return err(
                tag,
                status::CONFLICT_EXISTS,
                "409 Ambiguous duplicate Unit OID; use its path",
            );
        }
        let addr: i64 = words[3].parse().unwrap_or(-1);
        if !(0..=255).contains(&addr) {
            return err(tag, status::BAD_REQUEST, "400 Invalid database address");
        }
        // Tag names routinely contain spaces; trailing words form the name,
        // matching DBADDSAFE and the named copy path.
        let name = words[4..].join(" ");
        if name.is_empty() || name.contains('#') {
            return err(tag, status::BAD_REQUEST, "400 Invalid tag name");
        }
        let Some((proj_name, net)) = self.network_of(words[2]) else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        if proj_name != self.current.clone().unwrap_or_default() {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        if let Some(oid) = words[1].strip_prefix('!').filter(|oid| !oid.contains('/')) {
            if let Some(source_path) = self.selected_duplicate_unit_path(oid) {
                let (_, source_network, source_address) =
                    Self::split_unit(&source_path).expect("selected Unit path");
                let mut unit = self.projects[&proj_name].networks[&source_network].units
                    [&source_address]
                    .clone();
                let source_key =
                    self.stored_unit_document_key(&proj_name, &unit.oid, source_address);
                let source_document = self.unit_documents.get(&source_key).cloned();
                let source_pp_fields = self.unit_pp_fields.get(&source_key).cloned();
                let source_pp_values = self.unit_pp_values.get(&source_key).cloned();
                let address = addr as u8;
                if self.projects[&proj_name].networks[&net]
                    .units
                    .contains_key(&address)
                {
                    return err(tag, status::CONFLICT_EXISTS, "409 Unit already exists");
                }
                unit.address = address;
                unit.fields.insert("TagName".to_string(), name.clone());
                unit.oid = self.issue_oid();
                let copied_oid = unit.oid.clone();
                self.projects
                    .get_mut(&proj_name)
                    .expect("selected project")
                    .networks
                    .get_mut(&net)
                    .expect("destination network")
                    .units
                    .insert(address, unit);
                self.projects
                    .get_mut(&proj_name)
                    .expect("selected project")
                    .networks
                    .get_mut(&net)
                    .expect("destination network")
                    .unit_xml_order
                    .push(address);
                let destination_key =
                    Self::addressed_unit_document_key(&proj_name, &copied_oid, address);
                if let Some(document) = source_document {
                    self.unit_documents
                        .insert(destination_key.clone(), document);
                }
                if let Some(pp_fields) = source_pp_fields {
                    self.unit_pp_fields
                        .insert(destination_key.clone(), pp_fields);
                }
                if let Some(pp_values) = source_pp_values {
                    self.unit_pp_values.insert(destination_key, pp_values);
                }
                self.objects.insert(format!("{}-unit-{address}", words[2]));
                return Response {
                    tag: tag.to_string(),
                    lines: Vec::new(),
                    final_text: format!("301 OID={copied_oid}"),
                    status: 301,
                };
            }
            if self
                .selected_cross_network_oid_path(oid)
                .is_some_and(|path| Self::split_unit(&path).is_none())
            {
                let parent = words[2].trim_end_matches('/');
                let path = format!("{parent}/{addr}");
                if self.database_address_exists(&path) {
                    return err(
                        tag,
                        status::CONFLICT_EXISTS,
                        "409 Application already exists",
                    );
                }
                let oid = self.issue_oid();
                let copy = ParsedDbXmlObject {
                    kind: DbXmlKind::Application,
                    oid: oid.clone(),
                    tag: name.clone(),
                    address: addr as u8,
                    value: None,
                    interface: None,
                    units: Vec::new(),
                    children: Vec::new(),
                    extras: DbXmlExtras::default(),
                    description: None,
                };
                if let Err((code, message)) =
                    self.insert_db_xml_object(&proj_name, parent, &copy, None)
                {
                    return err(tag, code, &format!("{code} {message}"));
                }
                return Response {
                    tag: tag.to_string(),
                    lines: Vec::new(),
                    final_text: format!("301 OID={oid}"),
                    status: 301,
                };
            }
        }
        // Ordinary typed subtree copy (`DBCOPYSAFE //P/N/A/G... parent
        // address name` with numeric or admitted `!oid` selectors): duplicate
        // the complete Group/NetVar/Level subtree with fresh identities
        // instead of an opaque success. Application roots belong to the
        // Application-copy owner (application_copy.rs) dispatched earlier; a
        // root it declines keeps the legacy behavior below.
        if Self::split_unit(words[1]).is_none() {
            let source = self.typed_copy_source(&proj_name, words[1]);
            match source {
                Ok(None) => {}
                Ok(Some((_, element))) if element == "Application" => {}
                Ok(Some((source_path, element))) => {
                    let parent = self.typed_copy_parent(&proj_name, words[2], element.as_str());
                    match parent {
                        Err((code, message)) => {
                            return err(tag, code, &format!("{code} {message}"));
                        }
                        Ok(parent_path) => {
                            let dest_path = format!("{parent_path}/{addr}");
                            if self.database_address_exists(&dest_path) {
                                return err(
                                    tag,
                                    status::CONFLICT_EXISTS,
                                    &format!("409 {element} already exists"),
                                );
                            }
                            match self.copy_application_subtree(
                                &proj_name,
                                &source_path,
                                &parent_path,
                                addr as u8,
                                &name,
                                element.as_str(),
                            ) {
                                Ok(copied_oid) => {
                                    if matches!(element.as_str(), "Level" | "NetVar") {
                                        self.push_event("#e# db level added".to_string());
                                    }
                                    return Response {
                                        tag: tag.to_string(),
                                        lines: Vec::new(),
                                        final_text: format!("301 OID={copied_oid}"),
                                        status: 301,
                                    };
                                }
                                Err((code, message)) => {
                                    return err(tag, code, &format!("{code} {message}"));
                                }
                            }
                        }
                    }
                }
                Err((code, message)) => {
                    return err(tag, code, &format!("{code} {message}"));
                }
            }
        }
        // Duplicate a known unit record when the source names one (a
        // known level source is handled below with the 301 OID flow).
        if let Some((_, _, src_addr)) = Self::split_unit(words[1]) {
            let snapshot = self
                .projects
                .get(&proj_name)
                .and_then(|p| p.networks.get(&net))
                .and_then(|n| n.units.get(&src_addr))
                .cloned();
            if let Some(mut unit) = snapshot {
                let source_key = self.stored_unit_document_key(&proj_name, &unit.oid, src_addr);
                let source_document = self.unit_documents.get(&source_key).cloned();
                let source_pp_fields = self.unit_pp_fields.get(&source_key).cloned();
                let source_pp_values = self.unit_pp_values.get(&source_key).cloned();
                let addr = addr as u8;
                let proj = self.projects.get_mut(&proj_name).expect("network resolved");
                let network = proj.networks.get_mut(&net).expect("network resolved");
                if network.units.contains_key(&addr) {
                    return err(tag, status::CONFLICT_EXISTS, "409 Unit already exists");
                }
                unit.address = addr;
                unit.fields.insert("UnitName".to_string(), name.clone());
                unit.fields.insert("TagName".to_string(), name.clone());
                // A copy is a new database object with its own identity
                // (no internal OID references exist to remap).
                unit.oid = fresh_oid();
                network.units.insert(addr, unit);
                network.unit_xml_order.push(addr);
                let oid = network.units[&addr].oid.clone();
                self.known_oids.insert(oid.clone());
                let destination_key = Self::unit_document_key(&proj_name, &oid);
                if let Some(document) = source_document {
                    self.unit_documents
                        .insert(destination_key.clone(), document);
                }
                if let Some(pp_fields) = source_pp_fields {
                    self.unit_pp_fields
                        .insert(destination_key.clone(), pp_fields);
                }
                if let Some(pp_values) = source_pp_values {
                    self.unit_pp_values.insert(destination_key, pp_values);
                }
                self.objects.insert(format!("{}-unit-{addr}", words[2]));
                return ok(tag, vec![], "200 OK");
            }
        }
        // A level source (`!oid`, whose kind the caller probes via the
        // level document) copies as a fresh level record with the native
        // 301 OID flow; anything else stays opaque.
        if let Some(src_oid) = words[1].strip_prefix('!') {
            if !src_oid.contains('/') {
                if self.known_oids.contains(src_oid) && !self.oid_in_current_project(src_oid) {
                    return err(tag, status::ABSENT, "401 Object not found");
                }
                if let Some(source) = self.level(src_oid).cloned() {
                    let oid = self.issue_oid();
                    self.objects.insert(format!("!{oid}"));
                    self.db_levels.insert(
                        oid.clone(),
                        DbLevel {
                            oid: oid.clone(),
                            parent: words[2].to_string(),
                            address: addr as u8,
                            tag: name.clone(),
                            value: None,
                            raw_value: None,
                            netvar: source.netvar,
                        },
                    );
                    self.push_event("#e# db level added".to_string());
                    return Response {
                        tag: tag.to_string(),
                        lines: Vec::new(),
                        final_text: format!("301 OID={oid}"),
                        status: 301,
                    };
                }
            }
        }
        self.objects.insert(format!("{}-copy-{addr}", words[2]));
        ok(tag, vec![], "200 OK")
    }

    /// Native `DBRENAMENET[SAFE] net destination` (database layer only).
    ///
    /// The unsafe command accepts a selected-project-qualified source, while
    /// the SAFE spelling accepts only the retained decimal source grammar.
    /// Native DBRENAMENET also permits duplicate and non-numeric addresses,
    /// leaving an ambiguous tag database. This model deliberately rejects
    /// those two corrupting cases because its address map must stay unique.
    fn dbrename_net(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: No network given",
            );
        }
        let safe = words[0].eq_ignore_ascii_case("DBRENAMENETSAFE");
        let current = self.current.clone().unwrap_or_default();
        if current.is_empty() || !self.projects.contains_key(&current) {
            return err(
                tag,
                440,
                "440 There is no tag database to perform this operation on",
            );
        }
        let (source_project, source_text) = if words[1].starts_with("//") {
            if safe {
                return err(
                    tag,
                    status::ABSENT,
                    "401 Bad object or device ID: Invalid network address",
                );
            }
            let parts = words[1]
                .trim_start_matches('/')
                .split('/')
                .collect::<Vec<_>>();
            let [project, network] = parts.as_slice() else {
                return err(
                    tag,
                    status::ABSENT,
                    "401 Bad object or device ID: Invalid network address",
                );
            };
            ((*project).to_string(), *network)
        } else {
            (current.clone(), words[1])
        };
        if source_project != current {
            return err(
                tag,
                status::ABSENT,
                "401 Bad object or device ID: Invalid network address",
            );
        }
        let Ok(src) = source_text.parse::<u8>() else {
            return err(
                tag,
                status::ABSENT,
                "401 Bad object or device ID: Invalid network address",
            );
        };
        let dst = match words[2].parse::<u8>() {
            Ok(dst) => dst,
            Err(_) if safe => {
                return err(
                    tag,
                    status::ABSENT,
                    "401 Bad object or device ID: Invalid network address",
                )
            }
            Err(_) => {
                return err(
                    tag,
                    408,
                    "408 Operation failed: cmqttd refuses a non-numeric or out-of-range network address",
                )
            }
        };
        if src == dst {
            return if safe {
                err(
                    tag,
                    status::ABSENT,
                    "401 Bad object or device ID: Can't rename network to the same address",
                )
            } else {
                ok(tag, vec![], "200 OK.")
            };
        }
        let Some(proj) = self.projects.get_mut(&current) else {
            return err(
                tag,
                440,
                "440 There is no tag database to perform this operation on",
            );
        };
        if !proj.networks.contains_key(&src) {
            return err(
                tag,
                status::ABSENT,
                &format!("401 Bad object or device ID: Element {source_text} not found."),
            );
        }
        if proj.networks.contains_key(&dst) {
            return err(
                tag,
                if safe { status::ABSENT } else { 408 },
                if safe {
                    "401 Bad object or device ID: New network address in use"
                } else {
                    "408 Operation failed: cmqttd refuses duplicate network addresses"
                },
            );
        };
        let mut network = proj.networks.remove(&src).expect("source presence checked");
        network.address = dst;
        proj.networks.insert(dst, network);
        // Native fixes bridge references as part of both spellings. Preserve
        // a relative `N/p/U` or selected-project-qualified `//P/N/p/U` form.
        for candidate in proj.networks.values_mut() {
            if !candidate.iface_type.eq_ignore_ascii_case("Bridge") {
                continue;
            }
            let relative = format!("{src}/");
            let absolute = format!("//{current}/{src}/");
            if let Some(rest) = candidate.iface_addr.strip_prefix(&relative) {
                candidate.iface_addr = format!("{dst}/{rest}");
            } else if let Some(rest) = candidate.iface_addr.strip_prefix(&absolute) {
                candidate.iface_addr = format!("//{current}/{dst}/{rest}");
            }
        }
        self.remap_network_paths(&current, src, dst);
        self.push_event(format!("#e# net renamed {src} {dst}"));
        // Toolkit's DBRenameNet class accepts the lowercase recovered
        // fragment `200 ok` for both spellings (issue #160); the same-address
        // early exit above keeps its retained OK text.
        ok(tag, vec![], "200 ok")
    }

    /// Remap database paths across a network rename, using an exact-segment
    /// boundary so `//P/25/...` never matches `//P/254/...`.
    fn remap_network_paths(&mut self, project: &str, src: u8, dst: u8) {
        let from = format!("//{project}/{src}/");
        let to = format!("//{project}/{dst}/");
        let exact = format!("//{project}/{src}");
        let remap = |value: String| {
            if value == exact {
                format!("//{project}/{dst}")
            } else if let Some(rest) = value.strip_prefix(&from) {
                format!("{to}{rest}")
            } else {
                value
            }
        };
        self.db_fields = std::mem::take(&mut self.db_fields)
            .into_iter()
            .map(|(key, value)| (remap(key), value))
            .collect();
        self.objects = std::mem::take(&mut self.objects)
            .into_iter()
            .map(&remap)
            .collect();
        // Level parents and complete pending records live under the renamed
        // network too. The pending-map suffix contains the path for same-OID
        // siblings and must move with the record.
        for level in self.db_levels.values_mut() {
            level.parent = remap(std::mem::take(&mut level.parent));
        }
        self.db_pending = std::mem::take(&mut self.db_pending)
            .into_iter()
            .map(|(key, mut object)| {
                if object.project != project {
                    return (key, object);
                }
                object.parent = remap(object.parent);
                object.path = object.path.map(remap);
                let key = match key.split_once('\u{1e}') {
                    Some((base, path)) => format!("{base}\u{1e}{}", remap(path.to_string())),
                    None => key,
                };
                (key, object)
            })
            .collect();
    }

    /// Native `DBDELETE path`.
    ///
    /// Database record only: bus presence remains, so scans keep
    /// reporting the unit while database reads go 401.
    fn dbdelete(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 || !valid_target(words[1]) {
            return err(tag, status::BAD_REQUEST, "400 DBDELETE requires a path");
        }
        let target = if words[1].starts_with('!') || words[1].starts_with('/') {
            words[1].to_string()
        } else if let Some(project) = self.current.as_deref() {
            format!("//{project}/{}", words[1].trim_start_matches('/'))
        } else {
            words[1].to_string()
        };
        // Path deletion must remain in the selected project. The generic
        // Network branch below resolves the project embedded in the path,
        // so enforce ownership before it can remove another project's net.
        if target
            .strip_prefix("//")
            .is_some_and(|path| self.current.as_deref() != path.split('/').next())
        {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        if target.strip_prefix('!').is_some_and(|oid| {
            self.duplicated_unit_oid_in_current_project(oid.split('/').next().unwrap_or(""))
                && self.selected_duplicate_unit_path(oid).is_none()
                && self.selected_cross_network_oid_path(oid).is_none()
        }) {
            return err(
                tag,
                status::CONFLICT_EXISTS,
                "409 Ambiguous duplicate Unit OID; use its path",
            );
        }
        // DBDELETE's older OID-based subtree walk cannot distinguish these
        // siblings. An OID target can carry a field suffix, which the walk
        // strips before deleting, and a Network OID can contain both paths.
        // Keep both forms closed until native selection semantics and
        // path-aware removal are captured.
        if self.current.as_deref().is_some_and(|project| {
            self.db_pending.values().any(|object| {
                object.project == project
                    && object.element == "Application"
                    && self.duplicated_application_oid(project, &object.oid)
                    && (target.strip_prefix('!').is_some_and(|rest| {
                        let oid = rest.split('/').next().unwrap_or("");
                        oid == object.oid
                            || self.projects.get(project).is_some_and(|record| {
                                record.networks.values().any(|network| {
                                    network.oid == oid
                                        && object.path.as_deref().is_some_and(|path| {
                                            path.starts_with(&format!(
                                                "//{project}/{}/",
                                                network.address
                                            ))
                                        })
                                })
                            })
                    }) || object.path.as_deref().is_some_and(|path| {
                        path == target
                            || path.starts_with(&format!("{target}/"))
                            || target.starts_with(&format!("{path}/"))
                    }) || target
                        .strip_prefix(&format!("//{project}/"))
                        .filter(|remainder| !remainder.contains('/'))
                        .and_then(|remainder| remainder.parse::<u8>().ok())
                        .is_some_and(|address| {
                            object.path.as_deref().is_some_and(|path| {
                                path.starts_with(&format!("//{project}/{address}/"))
                            })
                        }))
            })
        }) {
            return err(
                tag,
                status::CONFLICT_EXISTS,
                "409 Duplicate Application deletion requires separate native evidence",
            );
        }
        if let Some(oid) = target.strip_prefix('!').filter(|oid| !oid.contains('/')) {
            if let Some(path) = self
                .selected_duplicate_unit_path(oid)
                .or_else(|| self.unique_unit_path_by_oid(oid))
            {
                let mut response = self.dbdelete(tag, &["DBDELETE", &path]);
                if response.status == status::OK {
                    if let Some(project) = self.current.as_deref() {
                        self.invalidated_unit_oid_lookups
                            .insert((project.to_string(), oid.to_string()));
                    }
                    response.final_text = "200 OK.".to_string();
                }
                return response;
            }
            // Native answers an OID absent from the index (never issued,
            // already deleted, or invalidated since) with 401.
            if !self.oid_in_current_project(oid)
                && self.selected_cross_network_oid_path(oid).is_none()
            {
                return err(tag, status::ABSENT, "401 Object not found");
            }
            if let Some(path) = self
                .selected_cross_network_oid_path(oid)
                .filter(|path| Self::split_unit(path).is_none())
            {
                if let Ok(selected) = self.resolve_db_xml_target(&path) {
                    let old_oids = self.db_xml_subtree_oids(&selected);
                    self.remove_db_xml_subtree(&selected, &old_oids);
                    self.retire_inactive_db_oids(&old_oids.into_iter().collect::<Vec<_>>());
                    if let Some(project) = self.current.as_deref() {
                        self.invalidated_unit_oid_lookups
                            .insert((project.to_string(), oid.to_string()));
                    }
                    return ok(tag, vec![], "200 OK.");
                }
            }
        }
        let pending_oid = self.current.as_deref().and_then(|project| {
            self.db_pending
                .values()
                .find(|object| {
                    target.starts_with("//")
                        && object.project == project
                        && object.path.as_deref() == Some(target.as_str())
                })
                .map(|object| object.oid.clone())
        });
        if let Some(oid) = pending_oid {
            let oid_target = format!("!{oid}");
            return self.dbdelete(tag, &["DBDELETE", oid_target.as_str()]);
        }
        if let Some((proj_name, net, addr)) = self.unit_of(&target) {
            if proj_name != self.current.clone().unwrap_or_default() {
                return err(tag, status::NOT_FOUND, "404 Project not selected");
            }
            let removed = self
                .projects
                .get_mut(&proj_name)
                .and_then(|p| p.networks.get_mut(&net))
                .and_then(|n| n.units.remove(&addr));
            if removed.is_some() {
                if let Some(network) = self
                    .projects
                    .get_mut(&proj_name)
                    .and_then(|project| project.networks.get_mut(&net))
                {
                    network.unit_xml_order.retain(|address| *address != addr);
                }
            }
            // Boundary-checked prefix: `//P/252/p/20` must not wipe
            // `//P/252/p/200` or unrelated siblings.
            let prefix = format!("{target}/");
            self.db_fields
                .retain(|k, _| k != &target && !k.starts_with(&prefix));
            self.objects.remove(&target);
            if let Some(unit) = removed {
                self.remove_unit_document_metadata(&proj_name, &unit.oid, addr);
                // A duplicate OID can still belong to an Application (or
                // another Unit) after this addressed Unit is deleted.
                if !self.oid_used_anywhere(&unit.oid) {
                    self.known_oids.remove(&unit.oid);
                }
                self.push_event(format!("#e# db unit {addr} deleted"));
                return ok(tag, vec![], "200 OK");
            }
            return err(tag, status::NOT_FOUND, "404 Object not found");
        }
        // An OID may occur in multiple loaded native-style project copies.
        // Remove the selected project's record and keep the identity alive
        // until its last occurrence is gone.
        if let Some(rest) = target.strip_prefix('!') {
            let oid = rest.split('/').next().unwrap_or("").to_string();
            if self.known_oids.contains(&oid) && !self.oid_in_current_project(&oid) {
                return err(tag, status::ABSENT, "401 Object not found");
            }
            if let Some(project) = self.current.clone() {
                if let Some(root) = self.pending_object(&project, &oid).cloned() {
                    let mut remove = vec![oid.clone()];
                    if let Some(path) = root.path.as_deref() {
                        let prefix = format!("{path}/");
                        remove.extend(
                            self.db_pending
                                .values()
                                .filter(|object| {
                                    object.project == project
                                        && object
                                            .path
                                            .as_deref()
                                            .is_some_and(|candidate| candidate.starts_with(&prefix))
                                })
                                .map(|object| object.oid.clone()),
                        );
                    }
                    let mut index = 0;
                    while index < remove.len() {
                        let parent = format!("!{}", remove[index]);
                        let children = self
                            .db_pending
                            .values()
                            .filter(|object| object.project == project && object.parent == parent)
                            .map(|object| object.oid.clone())
                            .collect::<Vec<_>>();
                        remove.extend(children);
                        index += 1;
                    }
                    for remove_oid in remove.iter().rev() {
                        if let Some(key) = self
                            .db_pending
                            .iter()
                            .find(|(_, object)| {
                                object.project == project && object.oid == *remove_oid
                            })
                            .map(|(key, _)| key.clone())
                        {
                            self.db_pending.remove(&key);
                            self.db_levels.remove(&key);
                        }
                    }
                    if let Some(path) = root.path {
                        if root.element == "Application" {
                            self.forget_application_path(&path);
                        }
                        let path_prefix = format!("{path}/");
                        let level_oids = self
                            .db_levels
                            .values()
                            .filter(|level| {
                                level.parent == path || level.parent.starts_with(&path_prefix)
                            })
                            .map(|level| level.oid.clone())
                            .collect::<Vec<_>>();
                        remove.extend(level_oids);
                        self.db_levels.retain(|_, level| {
                            level.parent != path && !level.parent.starts_with(&path_prefix)
                        });
                        if root.element == "Unit" {
                            let nested = ["DBDELETE", path.as_str()];
                            let _ = self.dbdelete(tag, &nested);
                        } else if root.element == "Network" {
                            if let Some((path_project, network)) = path
                                .strip_prefix("//")
                                .and_then(|path| path.split_once('/'))
                                .and_then(|(project, network)| {
                                    Some((project, network.parse::<u8>().ok()?))
                                })
                            {
                                if let Some(network) = self
                                    .projects
                                    .get_mut(path_project)
                                    .and_then(|project| project.networks.remove(&network))
                                {
                                    remove.push(network.oid);
                                    remove.extend(network.units.into_values().map(|unit| unit.oid));
                                }
                            }
                        }
                        let markers = self
                            .db_fields
                            .keys()
                            .filter_map(|field| {
                                let object = field.strip_suffix("/TagName")?;
                                if object != path && !object.starts_with(&path_prefix) {
                                    return None;
                                }
                                let parts = object
                                    .trim_start_matches('/')
                                    .split('/')
                                    .collect::<Vec<_>>();
                                match parts.as_slice() {
                                    [project, network, application] => Some(format!(
                                        "//{project}/{network}-APPLICATION-{application}"
                                    )),
                                    [project, network, application, group] => Some(format!(
                                        "//{project}/{network}/{application}-GROUP-{group}"
                                    )),
                                    _ => None,
                                }
                            })
                            .collect::<Vec<_>>();
                        self.db_fields.retain(|candidate, _| {
                            candidate != &path && !candidate.starts_with(&path_prefix)
                        });
                        self.objects.retain(|candidate| {
                            candidate != &path && !candidate.starts_with(&path_prefix)
                        });
                        for marker in markers {
                            self.objects.remove(&marker);
                        }
                        let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
                        match (root.element.as_str(), parts.as_slice()) {
                            ("Application", [project, network, application]) => {
                                self.objects.remove(&format!(
                                    "//{project}/{network}-APPLICATION-{application}"
                                ));
                            }
                            ("Group", [project, network, application, group]) => {
                                self.objects.remove(&format!(
                                    "//{project}/{network}/{application}-GROUP-{group}"
                                ));
                            }
                            _ => {}
                        }
                    }
                    remove.sort();
                    remove.dedup();
                    for remove_oid in remove {
                        self.db_xml_extras
                            .remove(&Self::unit_document_key(&project, &remove_oid));
                        if !self.oid_used_anywhere(&remove_oid) {
                            self.known_oids.remove(&remove_oid);
                            self.objects.remove(&format!("!{remove_oid}"));
                            let field_prefix = format!("!{remove_oid}/");
                            self.db_fields
                                .retain(|path, _| !path.starts_with(&field_prefix));
                        }
                    }
                    return ok(tag, vec![], "200 OK");
                }
            }
            if let Some(key) = self.level_key(&oid) {
                self.db_levels.remove(&key);
                if self.db_levels.values().any(|level| level.oid == oid) {
                    self.objects.insert(format!("!{oid}"));
                } else {
                    self.known_oids.remove(&oid);
                    self.objects.remove(&format!("!{oid}"));
                    let prefix = format!("!{oid}/");
                    self.db_fields
                        .retain(|key, _| key != &format!("!{oid}") && !key.starts_with(&prefix));
                }
                return ok(tag, vec![], "200 OK");
            }
        }
        if target.starts_with("//") {
            let prefix = format!("{target}/");
            let mut existed = self.objects.contains(&target)
                || self.objects.iter().any(|path| path.starts_with(&prefix))
                || self
                    .db_fields
                    .keys()
                    .any(|path| path == &target || path.starts_with(&prefix));
            let mut removed_oids = std::collections::HashSet::new();
            let selected = self.current.clone().unwrap_or_default();

            let mut pending_remove = self
                .db_pending
                .values()
                .filter(|object| {
                    object.project == selected
                        && (object
                            .path
                            .as_deref()
                            .is_some_and(|path| path == target || path.starts_with(&prefix))
                            || object.parent == target
                            || object.parent.starts_with(&prefix))
                })
                .map(|object| object.oid.clone())
                .collect::<Vec<_>>();
            let mut index = 0;
            while index < pending_remove.len() {
                let parent = format!("!{}", pending_remove[index]);
                let children = self
                    .db_pending
                    .values()
                    .filter(|object| object.project == selected && object.parent == parent)
                    .map(|object| object.oid.clone())
                    .collect::<Vec<_>>();
                pending_remove.extend(children);
                index += 1;
            }
            pending_remove.sort();
            pending_remove.dedup();
            existed |= !pending_remove.is_empty();
            for oid in pending_remove {
                if let Some(key) = self
                    .db_pending
                    .iter()
                    .find(|(_, object)| object.project == selected && object.oid == oid)
                    .map(|(key, _)| key.clone())
                {
                    self.db_pending.remove(&key);
                    self.db_levels.remove(&key);
                    removed_oids.insert(oid);
                }
            }

            let removed_levels = self
                .db_levels
                .iter()
                .filter(|(_, level)| {
                    let path = format!("{}/{}", level.parent, level.address);
                    path == target || path.starts_with(&prefix)
                })
                .map(|(key, level)| (key.clone(), level.oid.clone()))
                .collect::<Vec<_>>();
            existed |= !removed_levels.is_empty();
            for (key, oid) in removed_levels {
                self.db_levels.remove(&key);
                removed_oids.insert(oid);
            }

            let parts = target
                .trim_start_matches('/')
                .split('/')
                .collect::<Vec<_>>();
            if let [project, network] = parts.as_slice() {
                if let Ok(address) = network.parse::<u8>() {
                    if let Some(network) = self
                        .projects
                        .get_mut(*project)
                        .and_then(|project| project.networks.remove(&address))
                    {
                        existed = true;
                        removed_oids.insert(network.oid);
                        removed_oids.extend(network.units.into_values().map(|unit| unit.oid));
                    }
                }
            }

            let markers = self
                .db_fields
                .keys()
                .filter_map(|field| {
                    let object = field.strip_suffix("/TagName")?;
                    if object != target && !object.starts_with(&prefix) {
                        return None;
                    }
                    let parts = object
                        .trim_start_matches('/')
                        .split('/')
                        .collect::<Vec<_>>();
                    match parts.as_slice() {
                        [project, network, application] => {
                            Some(format!("//{project}/{network}-APPLICATION-{application}"))
                        }
                        [project, network, application, group] => {
                            Some(format!("//{project}/{network}/{application}-GROUP-{group}"))
                        }
                        _ => None,
                    }
                })
                .collect::<Vec<_>>();
            self.db_fields
                .retain(|path, _| path != &target && !path.starts_with(&prefix));
            self.objects
                .retain(|path| path != &target && !path.starts_with(&prefix));
            for marker in markers {
                self.objects.remove(&marker);
            }
            for oid in removed_oids {
                if !self.oid_used_anywhere(&oid) {
                    self.known_oids.remove(&oid);
                    self.objects.remove(&format!("!{oid}"));
                    let oid_prefix = format!("!{oid}/");
                    self.db_fields
                        .retain(|path, _| !path.starts_with(&oid_prefix));
                }
            }
            if existed {
                self.forget_application_path(&target);
                return ok(tag, vec![], "200 OK");
            }
        }
        if self.objects.remove(&target) || self.db_fields.remove(&target).is_some() {
            return ok(tag, vec![], "200 OK");
        }
        err(tag, status::NOT_FOUND, "404 Object not found")
    }

    /// Native `DBVALIDATE path`.
    ///
    /// The reply itself carries status 233 with every line (including the
    /// final) in the exact native shape `233[- ]<path>: Valid`, which
    /// database guards require on all rows.
    fn dbvalidate(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 || !valid_target(words[1]) {
            return err(tag, status::BAD_REQUEST, "400 DBVALIDATE requires a path");
        }
        Response {
            tag: tag.to_string(),
            lines: vec![format!("233-{}: Valid", words[1])],
            final_text: format!("233 {}: Valid", words[1]),
            status: 233,
        }
    }

    /// Native `DBSETSAFE path value` (field store).
    ///
    /// Non-unit paths store opaquely. A unit path addressing no record on
    /// either layer is 401 (deleted/absent object); otherwise the write
    /// stores and mirrors into whichever layers hold the unit, skipping
    /// the rest silently (half-mirror layers stay consistent because each
    /// read resolves against its own layer).
    fn dbset(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() == 2
            && valid_target(words[1])
            && words[1].ends_with("/TagName")
            && self.unit_anywhere(words[1])
        {
            return err(
                tag,
                status::ABSENT,
                "401 Bad object or device ID: TagName can't be null or blank",
            );
        }
        if words.len() < 3 || !valid_target(words[1]) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 DBSETSAFE requires a path and value",
            );
        }
        let value = words[2..].join(" ");
        if value.is_empty() || value.contains('#') {
            return err(tag, status::BAD_REQUEST, "400 Invalid field value");
        }
        // Level Value initialization (`DBSETSAFE !oid/Value byte`): the
        // legacy typed initializer admits bytes here. Captured raw scalar
        // lexemes are routed separately for an exact associated owner; this
        // is not a native byte-column restriction. Unknown OIDs keep the
        // opaque store below.
        if let Some(rest) = words[1].strip_prefix('!') {
            let mut segments = rest.splitn(2, '/');
            let oid = segments.next().unwrap_or("");
            let field = segments.next();
            if self.duplicated_unit_oid_in_current_project(oid) {
                if let (Some(path), Some(field)) = (self.selected_duplicate_unit_path(oid), field) {
                    let resolved = format!("{path}/{field}");
                    let mut resolved_words = words.to_vec();
                    resolved_words[1] = &resolved;
                    let mut response = self.dbset(tag, &resolved_words);
                    if response.status == status::OK {
                        response.final_text = "200 OK.".to_string();
                    }
                    return response;
                }
                if let (Some(path), Some(field)) =
                    (self.selected_cross_network_oid_path(oid), field)
                {
                    let resolved = format!("{path}/{field}");
                    let mut resolved_words = words.to_vec();
                    resolved_words[1] = &resolved;
                    let mut response = self.dbset(tag, &resolved_words);
                    if response.status == status::OK {
                        response.final_text = "200 OK.".to_string();
                    }
                    return response;
                }
                return err(
                    tag,
                    status::CONFLICT_EXISTS,
                    "409 Ambiguous duplicate Unit OID; use its path",
                );
            }
            if self.duplicated_application_oid_in_current_project(oid) && field != Some("TagName") {
                return err(
                    tag,
                    status::CONFLICT_EXISTS,
                    "409 Unsupported duplicate Application OID field mutation",
                );
            }
            if self.known_oids.contains(oid) && !self.oid_in_current_project(oid) {
                return err(tag, status::ABSENT, "401 Object not found");
            }
            if field == Some("TagName") {
                if let Some(level) = self.level_mut(oid) {
                    let element = if level.netvar { "NetVar" } else { "Level" };
                    level.tag = value.clone();
                    let level_path = format!("{}/{}", level.parent, level.address);
                    if let Some(project) = self.current.as_deref() {
                        // XML and save use the typed Level. Imported/completed
                        // Levels may also retain a scalar-read pending mirror;
                        // update only the same project, OID and canonical path.
                        for pending in self.db_pending.values_mut().filter(|pending| {
                            pending.project == project
                                && pending.oid == oid
                                && pending.element == element
                                && pending.path.as_deref() == Some(level_path.as_str())
                        }) {
                            pending.fields.insert("TagName".to_string(), value.clone());
                        }
                    }
                    self.db_fields
                        .insert(format!("{level_path}/TagName"), value.clone());
                    self.db_fields.insert(words[1].to_string(), value);
                    return ok(tag, vec![], "200 OK");
                }
            }
            if field == Some("Value") {
                if let Some(level) = self.level_mut(oid) {
                    let byte: i64 = value.parse().unwrap_or(-1);
                    if !(0..=255).contains(&byte) {
                        return err(tag, status::BAD_REQUEST, "400 Invalid level value");
                    }
                    level.value = Some(byte as u8);
                    level.raw_value = None;
                    // Local typed-byte policy: canonical decimal readback,
                    // XML and copy, not raw associated lexeme parity. Raw
                    // incomplete and independent owners are not coerced.
                    let value = if level.netvar {
                        value
                    } else {
                        (byte as u8).to_string()
                    };
                    let level_path = format!("{}/{}", level.parent, level.address);
                    if let Some(project) = self.current.as_deref() {
                        // Completed/imported Levels retain a pending mirror.
                        // Update only this exact addressed typed owner, never
                        // an incomplete raw Value or another OID claimant.
                        for pending in self.db_pending.values_mut().filter(|pending| {
                            pending.project == project
                                && pending.oid == oid
                                && pending.element == "Level"
                                && pending.path.as_deref() == Some(level_path.as_str())
                        }) {
                            pending.fields.insert("Value".to_string(), value.clone());
                        }
                    }
                    // If a numeric SAFE write already published this exact
                    // readback mirror, later issued-OID writes keep it live.
                    let numeric_value = format!("{level_path}/Value");
                    if self.db_fields.contains_key(&numeric_value) {
                        self.db_fields.insert(numeric_value, value.clone());
                    }
                    self.db_fields.insert(words[1].to_string(), value);
                    return ok(tag, vec![], "200 OK");
                }
            }
        }
        if self.unit_of(words[1]).is_some() && !self.unit_anywhere(words[1]) {
            return err(tag, status::ABSENT, "401 Unit not found");
        }
        if let Some((object_path, field)) = words[1].rsplit_once('/') {
            if field != "TagName"
                && self.current.as_deref().is_some_and(|project| {
                    self.db_pending.values().any(|object| {
                        object.project == project
                            && object.element == "Application"
                            && object.path.as_deref() == Some(object_path)
                            && self.duplicated_application_oid(project, &object.oid)
                    })
                })
            {
                return err(
                    tag,
                    status::CONFLICT_EXISTS,
                    "409 Unsupported duplicate Application field mutation",
                );
            }
        }
        // Exact ordinary numeric Levels must not fall through to an opaque
        // Value alias. Existing OID/Unit and associated tag owners stay first.
        if let Some(response) = self.try_ordinary_level_value_command(tag, words) {
            return response;
        }
        // Existing Unit/shared-OID routing above retains its selection and
        // envelope; only its resolved Application reaches this SAFE owner.
        if let Some(response) = self.try_set_application_safe(tag, words) {
            return response;
        }
        // Application/Group objects have both a canonical path and a stable
        // OID. Keep TagName and Description in the same project-scoped record
        // whichever address form the caller used, so issued-OID readback and
        // saved project images see the acknowledged value. This scalar field
        // store does not widen the separately bounded XML representation.
        if let Some((object_address, field @ ("TagName" | "Description"))) =
            words[1].rsplit_once('/')
        {
            if let Some(project) = self.current.as_deref() {
                let key = if let Some(oid) = object_address.strip_prefix('!') {
                    self.pending_object_key(project, oid)
                } else {
                    self.db_pending.iter().find_map(|(key, object)| {
                        (object.project == project
                            && matches!(object.element.as_str(), "Application" | "Group")
                            && object.path.as_deref() == Some(object_address))
                        .then(|| key.clone())
                    })
                };
                if let Some(key) = key {
                    if let Some(object) = self.db_pending.get_mut(&key) {
                        if field == "TagName"
                            || matches!(object.element.as_str(), "Application" | "Group")
                        {
                            if let Some(path) = object.path.as_deref() {
                                self.db_fields
                                    .insert(format!("{path}/{field}"), value.clone());
                                object.fields.insert(field.to_string(), value);
                                return ok(tag, vec![], "200 OK");
                            }
                        }
                    }
                }
            }
        }
        // Typed Application TagName/Description selectors must not fall
        // through to the opaque store below: a missing or unselected object
        // is 401/440, matching raw DBSET, so a later Address remap cannot
        // resurrect a phantom from an earlier opaque acknowledgement.
        // Group shapes stay on the legacy opaque path both layers share;
        // only the unambiguous Application shape is tightened here.
        if let Some((object_address, field)) = words[1].rsplit_once('/') {
            if matches!(field, "TagName" | "Description") {
                if let Some(rest) = object_address.strip_prefix('!') {
                    // Any OID-addressed TagName/Description that missed the
                    // typed stores above (including nested `!oid/...` shapes
                    // raw DBSET refuses) must not be opaquely acknowledged.
                    // Known Level/Network/Unit identities keep their existing
                    // layer behavior below; unknown or unselected identities
                    // are refused here.
                    if !rest.is_empty() {
                        if self.current.is_none() {
                            return err(
                                tag,
                                440,
                                "440 There is no tag database to perform this operation on",
                            );
                        }
                        let leaf_oid = rest.rsplit('/').next().unwrap_or("");
                        let oid_known = !leaf_oid.is_empty()
                            && (self.oid_in_current_project(leaf_oid)
                                || self.oid_in_current_project(rest));
                        if !oid_known {
                            return err(
                                tag,
                                status::ABSENT,
                                &format!(
                                    "401 Bad object or device ID: Element {} not found.",
                                    words[1]
                                ),
                            );
                        }
                    }
                } else if let Some(object_path) = object_address.strip_prefix("//") {
                    let segments: Vec<&str> = object_path.split('/').collect();
                    if segments.len() == 3
                        && segments[1].parse::<u8>().is_ok()
                        && segments[2].parse::<u8>().is_ok()
                    {
                        // Typed lookup above missed: the Application is absent,
                        // foreign, or no project is selected. Never acknowledge
                        // opaquely; mirror the unsafe selection errors.
                        if self.current.is_none() {
                            return err(
                                tag,
                                440,
                                "440 There is no tag database to perform this operation on",
                            );
                        }
                        return err(
                            tag,
                            status::ABSENT,
                            &format!(
                                "401 Bad object or device ID: Element {} not found.",
                                words[1]
                            ),
                        );
                    }
                }
            }
        }
        // Typed readdress (`DBSETSAFE .../Address byte` and
        // `DBSETSAFE !oid/Address byte`): perform the canonical remap through
        // the shared unsafe path instead of an opaque field store that would
        // acknowledge without moving the object. This covers Application,
        // Group and Level/NetVar addresses with the same byte grammar,
        // conflict refusal and no-replay behavior as raw DBSET.
        if words[1]
            .rsplit_once('/')
            .is_some_and(|(_, field)| field.eq_ignore_ascii_case("Address"))
        {
            let mut response = self.dbset_unsafe(tag, words);
            if response.status == status::OK {
                response.final_text = "200 OK".to_string();
            }
            return response;
        }
        self.mirror_unit_field(words[1], &value);
        self.record_new_application_label(words[1]);
        self.db_fields.insert(words[1].to_string(), value);
        ok(tag, vec![], "200 OK")
    }

    fn group_path_parts(path: &str) -> Option<(&str, u8, u8, u8)> {
        let parts = path.strip_prefix("//")?.split('/').collect::<Vec<_>>();
        let [project, network, application, group] = parts.as_slice() else {
            return None;
        };
        Some((
            project,
            network.parse().ok()?,
            application.parse().ok()?,
            group.parse().ok()?,
        ))
    }

    /// True when an incomplete (path-less) pending sibling reserves
    /// `destination` under `parent_path` for the moving element shape.
    ///
    /// Complete occupants are refused via `database_address_exists`; this
    /// covers the legacy `DBADD`-then-`DBSET !oid/Address` reservation that
    /// has an Address but no TagName yet. Parents created via `!oid` are
    /// resolved to their numeric path so OID-parented Groups/Levels count.
    fn incomplete_sibling_reserves(
        &self,
        project: &str,
        parent_path: &str,
        parts_len: usize,
        destination: u8,
    ) -> bool {
        self.db_pending.values().any(|object| {
            if object.project != project || object.path.is_some() {
                return false;
            }
            let wanted = matches!(
                (parts_len, object.element.as_str()),
                (4, "Application") | (5, "Group" | "NetVar") | (6, "Level")
            );
            if !wanted {
                return false;
            }
            let effective_parent = if let Some(parent_oid) = object.parent.strip_prefix('!') {
                let leaf = parent_oid.split('/').next().unwrap_or("");
                self.pending_object(project, leaf)
                    .and_then(|parent| parent.path.clone())
                    .unwrap_or_default()
            } else {
                object.parent.clone()
            };
            if effective_parent != parent_path {
                return false;
            }
            object.fields.iter().any(|(name, value)| {
                (name.eq_ignore_ascii_case("Address") || name.eq_ignore_ascii_case("NetworkNumber"))
                    && value.parse::<u8>().ok() == Some(destination)
            })
        })
    }

    /// Native unsafe `DBSET path [value]` over objects represented by the
    /// durable cmqttd database.
    ///
    /// Native accepts blank values and resolves OIDs. It also permits two
    /// units to acquire the same Address, which makes later path resolution
    /// ambiguous. cmqttd deliberately rejects that corruption with 408 and
    /// leaves the database unchanged. Network Address changes use the
    /// dedicated DBRENAMENET family so bridge references remain coherent.
    fn dbset_unsafe(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 2 || !valid_target(words[1]) {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let value = words.get(2..).unwrap_or_default().join(" ");
        let Some(current) = self.current.clone() else {
            return err(
                tag,
                440,
                "440 There is no tag database to perform this operation on",
            );
        };
        if !self.projects.contains_key(&current) {
            return err(
                tag,
                440,
                "440 There is no tag database to perform this operation on",
            );
        }

        let mut path = words[1].to_string();
        let mut materialized_pending_oid = None;
        if let Some(rest) = path.strip_prefix('!') {
            let Some((oid, field)) = rest.split_once('/') else {
                return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
            };
            if self.duplicated_unit_oid_in_current_project(oid) {
                if let Some(selected) = self.selected_duplicate_unit_path(oid) {
                    let resolved = format!("{selected}/{field}");
                    let mut resolved_words = words.to_vec();
                    resolved_words[1] = &resolved;
                    return self.dbset_unsafe(tag, &resolved_words);
                }
                if let Some(selected) = self.selected_cross_network_oid_path(oid) {
                    let resolved = format!("{selected}/{field}");
                    let mut resolved_words = words.to_vec();
                    resolved_words[1] = &resolved;
                    return self.dbset_unsafe(tag, &resolved_words);
                }
                return err(
                    tag,
                    status::CONFLICT_EXISTS,
                    "409 Ambiguous duplicate Unit OID; use its path",
                );
            }
            if self.duplicated_application_oid_in_current_project(oid) && field != "TagName" {
                return err(
                    tag,
                    status::CONFLICT_EXISTS,
                    "409 Unsupported duplicate Application OID field mutation",
                );
            }
            if field.eq_ignore_ascii_case("OID") {
                return err(
                    tag,
                    408,
                    "408 Operation failed: OID field can not be changed",
                );
            }
            if self.known_oids.contains(oid) && !self.oid_in_current_project(oid) {
                return err(
                    tag,
                    status::ABSENT,
                    &format!("401 Bad object or device ID: Element !{oid} not found."),
                );
            }
            if self.pending_object(&current, oid).is_none() {
                if let Some(level) = self.level_mut(oid) {
                    match field {
                        "Address" => {
                            let Ok(address) = value.parse::<u8>() else {
                                return err(
                                    tag,
                                    408,
                                    "408 Operation failed: Level Address must be a byte",
                                );
                            };
                            level.address = address;
                        }
                        "TagName" => level.tag = value.clone(),
                        "Value" => {
                            if value.is_empty() {
                                level.value = None;
                                level.raw_value = None;
                            } else {
                                let Ok(byte) = value.parse::<u8>() else {
                                    return err(
                                        tag,
                                        408,
                                        "408 Operation failed: Level Value must be a byte",
                                    );
                                };
                                level.value = Some(byte);
                                level.raw_value = None;
                            }
                        }
                        _ => {
                            self.db_fields.insert(path, value);
                            return ok(tag, vec![], "200 OK.");
                        }
                    }
                    self.sync_pending_database_field(&current, oid, field, &value);
                    self.db_fields.insert(path, value);
                    return ok(tag, vec![], "200 OK.");
                }
            }

            // DBADD and same-project DBCOPY produce an OID-addressable object
            // whose compulsory fields are initially NULL.  Do not invent a
            // temporary numeric path: retain the incomplete object until its
            // Address and TagName are both supplied, then materialize it into
            // the ordinary typed maps atomically.
            if let Some(object) = self.pending_object(&current, oid).cloned() {
                if object.path.is_none() {
                    return match self.set_pending_database_field(
                        &current,
                        oid,
                        field,
                        value.clone(),
                    ) {
                        Ok(true) => ok(tag, vec![], "200 OK."),
                        Ok(false) => err(
                            tag,
                            status::ABSENT,
                            &format!("401 Bad object or device ID: Element !{oid} not found."),
                        ),
                        Err(reason) => err(tag, 408, &format!("408 Operation failed: {reason}")),
                    };
                }
                materialized_pending_oid = Some(oid.to_string());
                path = format!("{}/{field}", object.path.expect("materialized path"));
            } else {
                let mut resolved = None;
                if let Some(project) = self.projects.get(&current) {
                    for (network_address, network) in &project.networks {
                        if network.oid == oid {
                            resolved = Some(format!("//{current}/{network_address}/{field}"));
                            break;
                        }
                        if let Some((unit_address, _)) =
                            network.units.iter().find(|(_, unit)| unit.oid == oid)
                        {
                            resolved = Some(format!(
                                "//{current}/{network_address}/p/{unit_address}/{field}"
                            ));
                            break;
                        }
                    }
                }
                let Some(resolved) = resolved else {
                    return err(
                        tag,
                        status::ABSENT,
                        &format!("401 Bad object or device ID: Element !{oid} not found."),
                    );
                };
                path = resolved;
            }
        } else if path.starts_with("//") {
            let selected = path.trim_start_matches('/').split('/').next().unwrap_or("");
            if selected != current {
                return err(
                    tag,
                    status::ABSENT,
                    &format!(
                        "401 Bad object or device ID: Element {} not found.",
                        words[1]
                    ),
                );
            }
        } else if path == "Installation" || path.starts_with("Installation/") {
            path = format!("//{current}/@root/{path}");
        } else {
            path = format!("//{current}/{}", path.trim_start_matches('/'));
        }

        let parts = path.trim_start_matches('/').split('/').collect::<Vec<_>>();
        let Some(field) = parts.last().copied() else {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        };
        if field != "TagName" && parts.len() == 4 {
            let object_path = format!("//{}", parts[..3].join("/"));
            if self.db_pending.values().any(|object| {
                object.project == current
                    && object.element == "Application"
                    && object.path.as_deref() == Some(object_path.as_str())
                    && self.duplicated_application_oid(&current, &object.oid)
            }) {
                return err(
                    tag,
                    status::CONFLICT_EXISTS,
                    "409 Unsupported duplicate Application field mutation",
                );
            }
        }
        if field.eq_ignore_ascii_case("OID") {
            return err(
                tag,
                408,
                "408 Operation failed: OID field can not be changed",
            );
        }
        if materialized_pending_oid.is_none() {
            let object_path = path
                .rsplit_once('/')
                .map(|(object, _)| object)
                .unwrap_or("");
            materialized_pending_oid = self
                .db_pending
                .values()
                .find(|object| {
                    object.project == current && object.path.as_deref() == Some(object_path)
                })
                .map(|object| object.oid.clone());
            if materialized_pending_oid.is_none() && field == "Value" {
                // A SAFE-created typed Level without a pending mirror still
                // owns its exact numeric path: raw Value writes use the same
                // byte grammar instead of an opaque scalar alias (#131).
                let prefix = format!("//{current}/");
                let typed = self
                    .db_levels
                    .values()
                    .filter(|level| {
                        level.parent.starts_with(&prefix)
                            && format!("{}/{}", level.parent, level.address) == object_path
                    })
                    .map(|level| level.oid.clone())
                    .collect::<Vec<_>>();
                if let [oid] = typed.as_slice() {
                    materialized_pending_oid = Some(oid.clone());
                }
            }
        }
        // Project/installation-root scalar metadata is local durable
        // compatibility data. Project lifecycle remains owned by PROJECT.
        if matches!(
            parts.get(1).copied(),
            Some("@root" | "Project" | "Installation")
        ) {
            if let Some(oid) = &materialized_pending_oid {
                self.sync_pending_database_field(&current, oid, field, &value);
            }
            self.db_fields.insert(path, value);
            return ok(tag, vec![], "200 OK.");
        }
        let Some(network_address) = parts.get(1).and_then(|part| part.parse::<u8>().ok()) else {
            return err(
                tag,
                status::ABSENT,
                &format!(
                    "401 Bad object or device ID: Element {} not found.",
                    words[1]
                ),
            );
        };
        if !self.projects[&current]
            .networks
            .contains_key(&network_address)
        {
            return err(
                tag,
                status::ABSENT,
                &format!(
                    "401 Bad object or device ID: Element {} not found.",
                    words[1]
                ),
            );
        }

        if parts.len() == 3 {
            if field.eq_ignore_ascii_case("Address") || field.eq_ignore_ascii_case("NetworkNumber")
            {
                return err(
                    tag,
                    408,
                    "408 Operation failed: use DBRENAMENET for a network address",
                );
            }
            let network = self
                .projects
                .get_mut(&current)
                .and_then(|project| project.networks.get_mut(&network_address))
                .expect("network presence checked");
            match field {
                "TagName" => network.name = value.clone(),
                "InterfaceType" => network.iface_type = value.clone(),
                "InterfaceAddress" => network.iface_addr = value.clone(),
                _ => {}
            }
            if let Some(oid) = &materialized_pending_oid {
                self.sync_pending_database_field(&current, oid, field, &value);
            }
            self.db_fields.insert(path, value);
            return ok(tag, vec![], "200 OK.");
        }

        if parts.len() >= 5
            && parts
                .get(2)
                .is_some_and(|kind| kind.eq_ignore_ascii_case("p"))
        {
            let Some(unit_address) = parts.get(3).and_then(|part| part.parse::<u8>().ok()) else {
                return err(
                    tag,
                    status::ABSENT,
                    &format!(
                        "401 Bad object or device ID: Element {} not found.",
                        words[1]
                    ),
                );
            };
            let object_path = format!("//{current}/{network_address}/p/{unit_address}");
            let network = self
                .projects
                .get_mut(&current)
                .and_then(|project| project.networks.get_mut(&network_address))
                .expect("network presence checked");
            if !network.units.contains_key(&unit_address) {
                return err(
                    tag,
                    status::ABSENT,
                    &format!("401 Bad object or device ID: Element {unit_address} not found."),
                );
            }
            if field.eq_ignore_ascii_case("Address") {
                let Ok(destination) = value.parse::<u8>() else {
                    return err(
                        tag,
                        408,
                        "408 Operation failed: Unit Address must be a byte",
                    );
                };
                if destination != unit_address {
                    if network.units.contains_key(&destination) {
                        return err(
                            tag,
                            408,
                            "408 Operation failed: cmqttd refuses duplicate unit addresses",
                        );
                    }
                    let mut unit = network
                        .units
                        .remove(&unit_address)
                        .expect("unit presence checked");
                    unit.address = destination;
                    unit.fields
                        .insert("Address".to_string(), destination.to_string());
                    let moved_oid = unit.oid.clone();
                    network.units.insert(destination, unit);
                    let old_key =
                        Self::addressed_unit_document_key(&current, &moved_oid, unit_address);
                    let new_key =
                        Self::addressed_unit_document_key(&current, &moved_oid, destination);
                    if let Some(value) = self.unit_documents.remove(&old_key) {
                        self.unit_documents.insert(new_key.clone(), value);
                    }
                    if let Some(value) = self.unit_pp_fields.remove(&old_key) {
                        self.unit_pp_fields.insert(new_key.clone(), value);
                    }
                    if let Some(value) = self.unit_pp_values.remove(&old_key) {
                        self.unit_pp_values.insert(new_key, value);
                    }
                    let destination_path = format!("//{current}/{network_address}/p/{destination}");
                    self.remap_prefix(&object_path, &destination_path);
                }
                if let Some(oid) = &materialized_pending_oid {
                    self.sync_pending_database_field(&current, oid, field, &value);
                }
                return ok(tag, vec![], "200 OK.");
            }
            self.mirror_unit_field(&path, &value);
            if let Some(oid) = &materialized_pending_oid {
                self.sync_pending_database_field(&current, oid, field, &value);
            }
            self.db_fields.insert(path, value);
            return ok(tag, vec![], "200 OK.");
        }

        // Application/group/level paths are admitted only after another
        // database command established the object. DBSET must not invent a
        // missing tree simply because its parent network exists.
        let object = parts[..parts.len() - 1].join("/");
        let canonical_object = format!("//{object}");
        let exists = self.objects.contains(&canonical_object)
            || self.db_fields.keys().any(|key| {
                key == &canonical_object || key.starts_with(&format!("{canonical_object}/"))
            })
            || self
                .db_levels
                .values()
                .any(|level| format!("{}/{}", level.parent, level.address) == canonical_object)
            || match parts.as_slice() {
                [project, network, application, _field] => self
                    .objects
                    .contains(&format!("//{project}/{network}-APPLICATION-{application}")),
                [project, network, application, group, _field] => self.objects.contains(&format!(
                    "//{project}/{network}/{application}-GROUP-{group}"
                )),
                _ => false,
            };
        if !exists {
            return err(
                tag,
                status::ABSENT,
                &format!(
                    "401 Bad object or device ID: Element {} not found.",
                    words[1]
                ),
            );
        }
        let materialized_level_key = materialized_pending_oid
            .as_deref()
            .and_then(|oid| self.level_key(oid));
        if !field.eq_ignore_ascii_case("Address") {
            if let Some(key) = materialized_level_key {
                let level = self
                    .db_levels
                    .get_mut(&key)
                    .expect("level key resolved an existing level");
                match field {
                    "TagName" => level.tag = value.clone(),
                    "Value" => {
                        if value.is_empty() {
                            level.value = None;
                            level.raw_value = None;
                        } else {
                            let Ok(byte) = value.parse::<u8>() else {
                                return err(
                                    tag,
                                    408,
                                    "408 Operation failed: Level Value must be a byte",
                                );
                            };
                            level.value = Some(byte);
                            level.raw_value = None;
                        }
                    }
                    _ => {}
                }
            }
        }
        if field.eq_ignore_ascii_case("Address") {
            if materialized_pending_oid
                .as_deref()
                .is_some_and(|oid| self.duplicated_application_oid(&current, oid))
            {
                return err(
                    tag,
                    status::CONFLICT_EXISTS,
                    "409 Unsupported duplicate Application Address mutation",
                );
            }
            let Ok(destination) = value.parse::<u8>() else {
                return err(
                    tag,
                    408,
                    "408 Operation failed: database Address must be a byte",
                );
            };
            let Some(source) = parts
                .get(parts.len().saturating_sub(2))
                .and_then(|part| part.parse::<u8>().ok())
            else {
                return err(
                    tag,
                    408,
                    "408 Operation failed: object has no numeric Address",
                );
            };
            if destination != source {
                let parent = parts[..parts.len() - 2].join("/");
                let destination_object = format!("//{parent}/{destination}");
                if self.database_address_exists(&destination_object) {
                    return err(
                        tag,
                        408,
                        "408 Operation failed: database Address is already in use",
                    );
                }
                // An incomplete legacy sibling (`DBADD` + `DBSET !oid/Address`)
                // reserves its byte without a canonical path yet. Refuse
                // atomically before any mutation, like an occupied address.
                let parent_path = format!("//{parent}");
                if self.incomplete_sibling_reserves(
                    &current,
                    &parent_path,
                    parts.len(),
                    destination,
                ) {
                    return err(
                        tag,
                        408,
                        "408 Operation failed: database Address is already in use",
                    );
                }
                match parts.len() {
                    4 => {
                        self.objects
                            .remove(&format!("//{}/{}-APPLICATION-{source}", parts[0], parts[1]));
                        self.objects.insert(format!(
                            "//{}/{}-APPLICATION-{destination}",
                            parts[0], parts[1]
                        ));
                    }
                    5 => {
                        let level_parent = format!("//{}/{}/{}", parts[0], parts[1], parts[2]);
                        if let Some(netvar) = self.db_levels.values_mut().find(|level| {
                            level.netvar && level.parent == level_parent && level.address == source
                        }) {
                            netvar.address = destination;
                        } else {
                            self.objects.remove(&format!(
                                "//{}/{}/{}-GROUP-{source}",
                                parts[0], parts[1], parts[2]
                            ));
                            self.objects.insert(format!(
                                "//{}/{}/{}-GROUP-{destination}",
                                parts[0], parts[1], parts[2]
                            ));
                        }
                    }
                    6 => {
                        let level_parent = format!("//{parent}");
                        if let Some(level) = self
                            .db_levels
                            .values_mut()
                            .find(|level| level.parent == level_parent && level.address == source)
                        {
                            level.address = destination;
                        }
                    }
                    _ => {}
                }
                self.remap_prefix(&canonical_object, &destination_object);
            }
            if let Some(oid) = &materialized_pending_oid {
                // The Address selector is case-insensitive but the pending
                // record key is canonical `Address`. A lowercase `address`
                // write must not leave a stale `Address` alongside a new
                // `address` entry that XML readback ignores.
                if let Some(key) = self.pending_object_key(&current, oid) {
                    if let Some(object) = self.db_pending.get_mut(&key) {
                        object.fields.retain(|name, _| {
                            name == "Address" || !name.eq_ignore_ascii_case("Address")
                        });
                        object.fields.insert("Address".to_string(), value.clone());
                    }
                }
            }
            return ok(tag, vec![], "200 OK.");
        }
        if let Some(object) = self.db_pending.values_mut().find(|object| {
            object.project == current && object.path.as_deref() == Some(canonical_object.as_str())
        }) {
            object.fields.insert(field.to_string(), value.clone());
        } else if let Some(oid) = &materialized_pending_oid {
            self.sync_pending_database_field(&current, oid, field, &value);
        }
        self.record_new_application_label(&path);
        self.db_fields.insert(path, value);
        ok(tag, vec![], "200 OK.")
    }

    /// True when a unit path resolves to a record on either layer.
    fn unit_anywhere(&self, path: &str) -> bool {
        let Some((proj_name, net, addr)) = self.unit_of(path) else {
            return false;
        };
        self.projects
            .get(&proj_name)
            .and_then(|p| p.networks.get(&net))
            .is_some_and(|n| n.units.contains_key(&addr) || n.physical.contains_key(&addr))
    }

    /// Mirror a field write into the addressed unit record so a later
    /// `GET` observes `DBSETSAFE`/`DBSETXML` writes (write-then-read flows
    /// in `serial_population` and `classic_replacement` depend on this).
    ///
    /// Only single-line values addressing a field segment mirror: a
    /// whole-unit path has no field to update, and a multi-line document
    /// cannot travel inside the single-line 300 envelope (it stays in the
    /// opaque document store instead of desynchronizing the stream).
    ///
    /// Both layers mirror identity writes: database and physical records
    /// describe the same device until a physical move separates their
    /// addresses (`SAVE` stays database-only — physical transfer is a
    /// separate unverified step).
    fn mirror_unit_field(&mut self, path: &str, value: &str) {
        if value.contains(['\r', '\n']) {
            return;
        }
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() < 5 {
            return;
        }
        if let Some((proj_name, net, addr)) = self.unit_of(path) {
            if let Some(field) = path.rsplit('/').next().map(str::to_string) {
                if !DB_XML_UNIT_SCALARS.contains(&field.as_str())
                    && !matches!(field.as_str(), "Type" | "Version")
                {
                    if let Some(unit) = self
                        .projects
                        .get(&proj_name)
                        .and_then(|p| p.networks.get(&net))
                        .and_then(|n| n.units.get(&addr))
                    {
                        let key = self.stored_unit_document_key(&proj_name, &unit.oid, addr);
                        if let Some(values) = self.unit_pp_values.get_mut(&key) {
                            if values.contains_key(&field) {
                                values.insert(field.clone(), value.to_string());
                            }
                        }
                    }
                }
                for store in [false, true] {
                    let record = self
                        .projects
                        .get_mut(&proj_name)
                        .and_then(|p| p.networks.get_mut(&net))
                        .and_then(|n| {
                            if store {
                                n.physical.get_mut(&addr)
                            } else {
                                n.units.get_mut(&addr)
                            }
                        });
                    if let Some(unit) = record {
                        unit.fields.insert(field.clone(), value.to_string());
                        // Keep the struct twins in step, exactly like SAVE
                        // (serials aliases included: Type/Version are the
                        // database names for unit_type/firmware).
                        match field.as_str() {
                            "UnitType" | "Type" => unit.unit_type = value.to_string(),
                            "FirmwareVersion" | "Version" => unit.firmware = value.to_string(),
                            // Explicit scalar writes own the record: a manual
                            // SerialNumber supersedes any SYNC-observed
                            // multiplicity at this address, so the stale SET
                            // is dropped (next SYNC repopulates if still live).
                            "SerialNumber" => {
                                unit.serial = value.to_string();
                                unit.serial_alternates.clear();
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// Native `CGL IMPORT project` requires here-document framing.
    fn cgl_import(&mut self, tag: &str, words: &[&str]) -> Response {
        service::cgl::import_without_document(self, tag, words)
    }

    /// Native `CGL EXPORT project networks applications`.
    ///
    /// The reply carries a bounded CGL 1.1 JSON document in the native
    /// 343/347/344 envelope.
    fn cgl_export(&mut self, tag: &str, words: &[&str]) -> Response {
        let current = self.current.clone();
        service::cgl::export(self, tag, words, current.as_deref())
    }

    /// Native `GET address attribute` reads.
    ///
    /// Every property reply is a single `300 <address>: <name>=<value>`
    /// line: the serial, network and application parsers all require 300
    /// status, exactly one line, and the `addr: name=value` shape.
    fn get(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() < 3 || !valid_target(words[1]) || words[2].is_empty() {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let address = words[1];
        let attribute = words[2];
        // `!oid/...` identity reads resolve issued OIDs only.
        if let Some(rest) = address.strip_prefix('!') {
            let oid = rest.split('/').next().unwrap_or("");
            if !self.known_oids.contains(oid) || !self.oid_in_current_project(oid) {
                return err(tag, status::ABSENT, "401 Object not found");
            }
            if attribute.eq_ignore_ascii_case("OID") {
                return Response {
                    tag: tag.to_string(),
                    lines: Vec::new(),
                    final_text: format!("342 !{oid}/OID={oid}"),
                    status: 342,
                };
            }
            let value = self.db_fields.get(address).cloned().unwrap_or_default();
            return Self::property(tag, address, attribute, &value);
        }
        if let Some(response) = self.show_object(tag, address, attribute) {
            return response;
        }
        let Some((proj_name, net)) = self.network_of(address) else {
            return err(tag, status::ABSENT, "401 Network not found");
        };
        if proj_name != self.current.clone().unwrap_or_default() {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let network = self
            .projects
            .get(&proj_name)
            .and_then(|p| p.networks.get(&net))
            .expect("network resolved");
        // Bare two-segment paths address the network itself; longer
        // paths (units, lighting groups) must not match network state.
        let is_network_path = {
            let parts: Vec<&str> = address.split('/').filter(|s| !s.is_empty()).collect();
            parts.len() == 2
        };
        if attribute == "?" && is_network_path {
            return Self::property(
                tag,
                address,
                "Parameters",
                "DBUnitAddressesNew,DBUnitAddressesMissing,Retries,DBUnitAddressesDuplicate,Groups,TxQ,Name,Applications,InterfaceState,FreeApplication,DBUnitAddressesOnline,EventLevel,RxQ,Options,NextSyncTime,FreeUnit,TargetInterfaceState,TxEnable,NetworkType,InterfaceAddress,AutoSync,LastSyncTime,SyncSubState,AutoUnravel,FastResponse,ResponseDelay,QuickDetect,ShortSync,LSP,SyncTime,SyncState,DBUnitAddressesError,Interface,Stats,Units,XState,DefaultApplication,AutoUpdate,State,Type",
            );
        }
        if attribute.eq_ignore_ascii_case("state") && is_network_path {
            let text = match network.state {
                NetworkState::Closed => "closed",
                NetworkState::Open => "open",
                NetworkState::Syncing => "syncing",
                NetworkState::Ok => "ok",
            };
            return Self::property(tag, address, "state", text);
        }
        if attribute.eq_ignore_ascii_case("TargetInterfaceState") && is_network_path {
            // `wait_ready` requires exactly one `300[- ]...` line carrying
            // `TargetInterfaceState=running|closed`.
            let target = match network.state {
                NetworkState::Closed => "closed",
                _ => "running",
            };
            return Self::property(tag, address, "TargetInterfaceState", target);
        }
        // Network runtime snapshot (`GET //P/N *`): the pinned inventory
        // physical guards require. Only bare two-segment network paths
        // land here (computed above); lighting and unit addresses fall
        // through below.
        // Interface values come from the stored `DBCREATENET` arguments
        // and live state; the remaining fields are documented
        // mock-inventory defaults (this model never auto-syncs, unravels,
        // updates, retries or fast-polls).
        if is_network_path {
            // The serials inventory reads `Units` (comma list) and the
            // refresh guards read single fields; `*` returns the table.
            if attribute.eq_ignore_ascii_case("Units") {
                let network = self
                    .projects
                    .get(&proj_name)
                    .and_then(|p| p.networks.get(&net))
                    .expect("network resolved");
                // Physical presence: the serials inventory works from what
                // the bus reports, not the database.
                let mut addrs: Vec<u8> = network.physical.keys().copied().collect();
                addrs.sort();
                let list = addrs
                    .into_iter()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Self::property(tag, address, attribute, &list);
            }
            if attribute != "*" {
                if let Some(value) = self.runtime_field(&proj_name, net, attribute) {
                    return Self::property(tag, address, attribute, &value);
                }
                return err(tag, status::ABSENT, "401 Object not found");
            }
            let Some(fields) = self.runtime_table(&proj_name, net) else {
                return err(tag, status::ABSENT, "401 Object not found");
            };
            let mut rows: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("300-{address}: {k}={v}"))
                .collect();
            let last = rows.pop().expect("runtime fields nonempty");
            return Response {
                tag: tag.to_string(),
                lines: rows,
                final_text: last.replacen("300-", "300 ", 1),
                status: 300,
            };
        }
        let durable_group = Self::split_lighting(address).is_some()
            && (self.objects.contains(address)
                || self
                    .db_fields
                    .keys()
                    .any(|field| field.starts_with(&format!("{address}/"))));
        if durable_group {
            let (_, _, application, group) =
                Self::split_lighting(address).expect("checked group address");
            let state = match network.state {
                NetworkState::Closed => "error",
                NetworkState::Open => "open",
                NetworkState::Syncing => "syncing",
                NetworkState::Ok => "ok",
            };
            let level = network
                .levels
                .get(&(application, group))
                .copied()
                .or_else(|| {
                    self.db_fields
                        .get(&format!("{address}/Level"))
                        .and_then(|value| value.parse::<u8>().ok())
                })
                .unwrap_or(0);
            let units = network
                .physical
                .iter()
                .chain(network.units.iter())
                .filter_map(|(unit_address, unit)| {
                    let unit_application = unit
                        .fields
                        .get("Application")
                        .and_then(|value| value.parse::<u8>().ok());
                    let contains_group = unit
                        .fields
                        .get("WidgetGroups")
                        .or_else(|| unit.fields.get("Groups"))
                        .is_some_and(|values| {
                            values
                                .split(|character: char| !character.is_ascii_digit())
                                .filter_map(|part| part.parse::<u8>().ok())
                                .any(|value| value == group)
                        });
                    (unit_application == Some(application) && contains_group)
                        .then_some(*unit_address)
                })
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|address| address.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            let name = self
                .db_fields
                .get(&format!("{address}/Name"))
                .or_else(|| self.db_fields.get(&format!("{address}/TagName")))
                .cloned()
                .unwrap_or_default();
            let fields = [
                ("EventLevel", "9".to_string()),
                ("Level", level.to_string()),
                ("Name", name),
                ("Protected", "no".to_string()),
                ("RampTime", "0".to_string()),
                ("State", state.to_string()),
                ("Type", "group".to_string()),
                ("Units", units),
            ];
            if attribute == "*" {
                let mut rows = fields
                    .into_iter()
                    .map(|(name, value)| format!("300-{address}: {name}={value}"))
                    .collect::<Vec<_>>();
                let final_text = rows
                    .pop()
                    .expect("group property table is nonempty")
                    .replacen("300-", "300 ", 1);
                return Response {
                    tag: tag.to_string(),
                    lines: rows,
                    final_text,
                    status: 300,
                };
            }
            if let Some((name, value)) = fields
                .into_iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(attribute))
            {
                return Self::property(tag, address, name, &value);
            }
            return err(tag, status::NOT_FOUND, "404 Parameter not found");
        }
        if attribute.eq_ignore_ascii_case("level") {
            // Cached group level for scene record flows: exactly one
            // `300 <addr>: level=<byte>` line. Lighting addresses carry
            // their network; untouched groups read 0 (mock default).
            let Some((proj_name, net, app, group)) = Self::split_lighting(address) else {
                return err(tag, status::BAD_REQUEST, "400 Invalid lighting address");
            };
            if proj_name != self.current.clone().unwrap_or_default() {
                return err(tag, status::NOT_FOUND, "404 Project not selected");
            }
            let level = self
                .projects
                .get(&proj_name)
                .and_then(|p| p.networks.get(&net))
                .map(|n| n.levels.get(&(app, group)).copied().unwrap_or(0));
            let Some(level) = level else {
                return err(tag, status::NOT_FOUND, "404 Network not found");
            };
            return Self::property(tag, address, "level", &level.to_string());
        }
        // Unit field reads prefer the independently observed physical layer,
        // but native NEW UNIT immediately creates a readable database object.
        // Physical inventory commands and the network Units property remain
        // strictly physical; this fallback only exposes the addressed object.
        if let Some((_, _, addr)) = Self::split_unit(address) {
            if let Some(unit) = network
                .physical
                .get(&addr)
                .or_else(|| network.units.get(&addr))
            {
                if attribute == "*" {
                    // Every row must match the 300 envelope, including the
                    // final line, so all but the last row travel as
                    // 300-prefixed continuations via the passthrough
                    // formatter.
                    let new_database_object =
                        unit.created_by_new && !network.physical.contains_key(&addr);
                    let identity_names: &[&str] = if new_database_object {
                        &[]
                    } else if crate::dlt_profiles::is_edlt_class(&unit.unit_type) {
                        // KEYGL5 FirmwareVersion is the optional native 0xFB
                        // property. Version remains IDENTIFY2 even when that
                        // optional recall failed, so do not manufacture a
                        // FirmwareVersion row from the IDENTIFY value.
                        &["UnitType", "Version", "SerialNumber", "UnitAddress"]
                    } else {
                        &["UnitType", "FirmwareVersion", "SerialNumber", "UnitAddress"]
                    };
                    let mut names: Vec<String> = unit
                        .fields
                        .keys()
                        .cloned()
                        .chain(identity_names.iter().map(|s| s.to_string()))
                        .collect::<std::collections::HashSet<_>>()
                        .into_iter()
                        .collect();
                    names.sort();
                    if names.is_empty() {
                        return err(tag, status::NOT_FOUND, "404 Object not found");
                    }
                    let mut rows =
                        Vec::with_capacity(names.len() + usize::from(new_database_object));
                    for name in &names {
                        if new_database_object && name == "Name" {
                            rows.push(format!(
                                "408-Operation failed: {address} (Can not get parameter from unit)"
                            ));
                        }
                        rows.push(format!("300-{address}: {name}={}", unit.field(name)));
                    }
                    let last = rows.pop().expect("names nonempty");
                    let final_text = last.replacen("300-", "300 ", 1);
                    return Response {
                        tag: tag.to_string(),
                        lines: rows,
                        final_text,
                        status: 300,
                    };
                }
                if attribute == "FirmwareVersion"
                    && crate::dlt_profiles::is_edlt_class(&unit.unit_type)
                    && !unit.fields.contains_key(attribute)
                {
                    return err(tag, status::NOT_FOUND, "404 Parameter not found");
                }
                if unit.fields.contains_key(attribute)
                    || [
                        "UnitType",
                        "Type",
                        "FirmwareVersion",
                        "Version",
                        "SerialNumber",
                        "UnitName",
                        "UnitAddress",
                        "Address",
                        "State",
                        "CatalogNumber",
                    ]
                    .contains(&attribute)
                {
                    return Self::property(tag, address, attribute, &unit.field(attribute));
                }
                return err(tag, status::NOT_FOUND, "404 Parameter not found");
            }
            return err(tag, status::ABSENT, "401 Unit not found");
        }
        // Anything else resolves no readable object in this model.
        err(tag, status::ABSENT, "401 Object not found")
    }

    /// Full network runtime table backing `GET //P/N *` and single
    /// network-attribute reads. Interface values come from the stored
    /// `DBCREATENET` arguments and live state; the remaining fields are
    /// documented mock-inventory defaults (this model never auto-syncs,
    /// unravels, updates, retries or fast-polls).
    fn runtime_table(&self, proj_name: &str, net: u8) -> Option<Vec<(String, String)>> {
        let network = self.projects.get(proj_name)?.networks.get(&net)?;
        let running = network.state != NetworkState::Closed;
        let state = match network.state {
            NetworkState::Closed => "closed",
            NetworkState::Open => "open",
            NetworkState::Syncing => "syncing",
            NetworkState::Ok => "ok",
        };
        let wired = ["cni", "serial"].contains(&network.iface_type.to_ascii_lowercase().as_str());
        Some(vec![
            ("Name".to_string(), net.to_string()),
            ("Type".to_string(), network.iface_type.clone()),
            ("InterfaceAddress".to_string(), network.iface_addr.clone()),
            (
                "NetworkType".to_string(),
                if wired {
                    "Wired".to_string()
                } else {
                    "Bridge".to_string()
                },
            ),
            (
                "InterfaceState".to_string(),
                if running {
                    "running".to_string()
                } else {
                    "closed".to_string()
                },
            ),
            (
                "TargetInterfaceState".to_string(),
                if running {
                    "running".to_string()
                } else {
                    "closed".to_string()
                },
            ),
            ("SyncState".to_string(), "idle".to_string()),
            ("State".to_string(), state.to_string()),
            ("Options".to_string(), String::new()),
            ("AutoSync".to_string(), "no".to_string()),
            ("AutoUnravel".to_string(), "no".to_string()),
            ("AutoUpdate".to_string(), "no".to_string()),
            ("DefaultApplication".to_string(), "56".to_string()),
            ("EventLevel".to_string(), "7".to_string()),
            ("FastResponse".to_string(), "no".to_string()),
            ("QuickDetect".to_string(), "no".to_string()),
            ("ResponseDelay".to_string(), "0".to_string()),
            ("Retries".to_string(), network.retries.to_string()),
            ("ShortSync".to_string(), "no".to_string()),
            ("SyncTime".to_string(), "0".to_string()),
            ("TxEnable".to_string(), "yes".to_string()),
        ])
    }

    /// One runtime field by case-insensitive name.
    fn runtime_field(&self, proj_name: &str, net: u8, name: &str) -> Option<String> {
        self.runtime_table(proj_name, net)?
            .into_iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    }

    /// One cached-property reply line in native 300 shape.
    fn property(tag: &str, address: &str, name: &str, value: &str) -> Response {
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("300 {address}: {name}={value}"),
            status: 300,
        }
    }

    /// Native object state (`Bo.aH()`): one of unknown, new, sync, ok,
    /// error or deleted. A closed network stays `new` until its project is
    /// selected again after creation, which native C-Gate reports as `error`.
    fn native_network_state(&self, project: &str, net: u8, network: &Network) -> &'static str {
        match network.state {
            NetworkState::Closed
                if self
                    .activated_networks
                    .contains(&(project.to_string(), net)) =>
            {
                "error"
            }
            NetworkState::Closed => "new",
            NetworkState::Syncing => "sync",
            NetworkState::Open | NetworkState::Ok => "ok",
        }
    }

    fn native_interface_state(network: &Network) -> &'static str {
        if network.state == NetworkState::Closed {
            "closed"
        } else {
            "running"
        }
    }

    /// Native `NET LIST_ALL` (NetCommand `kJ`): one `135` row per network in
    /// every project, from `CBusBaseNetwork.f(true)`; `132 no networks found`
    /// when there are none.
    fn net_list_all(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() > 2 {
            return err(tag, status::BAD_REQUEST, "400 Syntax Error.");
        }
        let mut rows = Vec::new();
        let mut projects: Vec<&String> = self.projects.keys().collect();
        projects.sort();
        for project in projects {
            let networks = &self.projects[project].networks;
            let mut nets: Vec<&u8> = networks.keys().collect();
            nets.sort();
            for net in nets {
                let network = &networks[net];
                rows.push(format!(
                    "project={project} address=//{project}/{net} OID={} interfaceType={} \
                     interfaceAddress={} state={} interfaceState={}",
                    network.oid,
                    network.iface_type,
                    network.iface_addr,
                    self.native_network_state(project, *net, network),
                    Self::native_interface_state(network),
                ));
            }
        }
        coded_rows(tag, 135, rows, 132, "no networks found")
    }

    /// Native `NET LIST [project]` (NetCommand `kK`): one `131` row per
    /// network as `network=<n> State=<s> InterfaceState=<is>`, or
    /// `132 no networks found`. Without an argument it lists the session's
    /// `PROJECT USE` project.
    fn net_list(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() > 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: Too many parameters",
            );
        }
        let project = match words.get(2) {
            Some(name) => {
                let name = name.trim_start_matches("//");
                if !self.projects.contains_key(name) {
                    return err(
                        tag,
                        status::BAD_REQUEST,
                        "400 Syntax Error: No project specified",
                    );
                }
                name.to_string()
            }
            None => match &self.current {
                None => {
                    return err(
                        tag,
                        status::BAD_REQUEST,
                        "400 Syntax Error: No project in use",
                    )
                }
                Some(name) if self.unloaded_projects.contains(name) => {
                    return err(
                        tag,
                        status::BAD_REQUEST,
                        "400 Syntax Error: Project in use is not loaded",
                    )
                }
                Some(name) => name.clone(),
            },
        };
        let networks = &self.projects[&project].networks;
        let mut nets: Vec<&u8> = networks.keys().collect();
        nets.sort();
        let rows = nets
            .into_iter()
            .map(|net| {
                let network = &networks[net];
                format!(
                    "network={net} State={} InterfaceState={}",
                    self.native_network_state(&project, *net, network),
                    Self::native_interface_state(network),
                )
            })
            .collect();
        coded_rows(tag, 131, rows, 132, "no networks found")
    }

    /// Native `NET SYNCNEW address [unit]`.
    ///
    /// The service crate (pci-backed flows) stages SYNCNEW through this model
    /// before its own physical discovery, so this surface accepts the staged
    /// scan (200) whenever the physical peer can still discover. The one
    /// recorded finish this surface answers itself is the modeled-address
    /// abort: `408 Operation failed: Unit already in model` — the same row
    /// the service returns from its own pre-check, so a staged scan and the
    /// mock surface classify the identical recorded row (issue #166). The
    /// remaining recorded finishes (`Unit at given address not found`,
    /// `No new units found`, the `New Unit Found`/`303 Duplicate Units
    /// Found` rows) need the installation-MMI channel and stay in
    /// `service.rs`.
    fn net_syncnew(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(3..=4).contains(&words.len()) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 NET SYNCNEW requires an address",
            );
        }
        let (_, net) = match self.require_network(tag, words[2]) {
            Ok(v) => v,
            Err(r) => return r,
        };
        if words.len() == 4 {
            if !valid_byte(words[3]) {
                return err(tag, status::BAD_REQUEST, "400 Invalid unit address");
            }
            let address = words[3]
                .parse::<u8>()
                .expect("NET SYNCNEW unit byte validated");
            let current = self.current.clone().unwrap_or_default();
            let modeled = self.projects[&current].networks[&net]
                .units
                .contains_key(&address)
                || self.projects[&current].networks[&net]
                    .physical
                    .contains_key(&address);
            if modeled {
                // Service parity: the modeled-address abort runs before any
                // discovery and answers the recorded 408. No discovery ran,
                // so no event is pushed here.
                return err(
                    tag,
                    status::CONFLICT_STATE,
                    "408 Operation failed: Unit already in model",
                );
            }
            self.push_event(format!("#e# net {net} syncnew"));
            return ok(tag, vec![], "200 OK");
        }
        self.push_event(format!("#e# net {net} syncnew"));
        ok(tag, vec![], "200 OK")
    }

    /// Native `NET PINGU address`: report responding units.
    ///
    /// Exactly two lines: a single `302-Units=a, b, c` row (sorted unique
    /// decimals of physically present units) and the literal final
    /// `200 OK.`, which coverage guards require verbatim.
    fn net_pingu(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 NET PINGU requires an address",
            );
        }
        let (_, net) = match self.require_network(tag, words[2]) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let current = self.current.clone().unwrap_or_default();
        let mut addrs: Vec<u8> = self.projects[&current].networks[&net]
            .physical
            .keys()
            .copied()
            .collect();
        addrs.sort();
        let list = addrs
            .into_iter()
            .map(|a| a.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        ok(tag, vec![format!("302-Units={list}")], "200 OK.")
    }

    /// Native `NET CHECKUNIT address units`.
    ///
    /// One `120-<status> at address: <n>` row per requested unit plus the
    /// literal final `200 OK.`, which the serials multiplicity check
    /// requires verbatim. Presence comes from the physical inventory:
    /// present units report `Single unit detected`, the rest `No units
    /// detected`.
    fn net_checkunit(&mut self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 4 || words[3].is_empty() {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 NET CHECKUNIT requires an address and units",
            );
        }
        let (_, net) = match self.require_network(tag, words[2]) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let mut selected = Vec::new();
        if words[3] == "*" {
            // Whole-network scan: every physically present unit, ordered.
            let current = self.current.clone().unwrap_or_default();
            selected.extend(
                self.projects[&current].networks[&net]
                    .physical
                    .keys()
                    .copied(),
            );
            selected.sort();
        } else {
            for part in words[3].split(',') {
                if !valid_byte(part) {
                    return err(tag, status::BAD_REQUEST, "400 Invalid unit selection");
                }
                selected.push(part.parse::<u8>().expect("byte validated"));
            }
        }
        let current = self.current.clone().unwrap_or_default();
        let known = &self.projects[&current].networks[&net].physical;
        let lines = selected
            .into_iter()
            .map(|a| {
                if known.contains_key(&a) {
                    format!("120-Single unit detected at address: {a}")
                } else {
                    format!("120-No units detected at address: {a}")
                }
            })
            .collect();
        self.push_event(format!("#e# net {net} checkunit {}", words[3]));
        // Toolkit's NetTextFamily class matches its success text against the
        // lowercase recovered fragment `200 ok` (issue #160), unlike the
        // `200 OK` shape of the OKSuccessClasses, so the finish row keeps
        // Toolkit's own casing here.
        ok(tag, lines, "200 ok")
    }

    /// Native `NET UNRAVEL[UNIT] address [units] [matchdb]`.
    fn net_unravel(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(3..=5).contains(&words.len()) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 NET UNRAVEL requires an address",
            );
        }
        let (_, net) = match self.require_network(tag, words[2]) {
            Ok(v) => v,
            Err(r) => return r,
        };
        // Optional tail is `[units] [matchdb]`, mirroring the native client.
        let mut tail = &words[3..];
        if let Some((&units, rest)) = tail.split_first() {
            if !units.eq_ignore_ascii_case("matchdb") {
                for part in units.split(',') {
                    if !valid_byte(part) {
                        return err(tag, status::BAD_REQUEST, "400 Invalid unit selection");
                    }
                }
                tail = rest;
            }
        }
        if let Some((&flag, rest)) = tail.split_first() {
            if !flag.eq_ignore_ascii_case("matchdb") || !rest.is_empty() {
                return err(tag, status::BAD_REQUEST, "400 Invalid unravel argument");
            }
        }
        self.push_event(format!("#e# net {net} unravel"));
        ok(tag, vec![], "200 OK")
    }

    /// Native `NET CLOCKS address [R|1..10]`.
    fn net_clocks(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(3..=4).contains(&words.len()) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 NET CLOCKS requires an address",
            );
        }
        let (_, net) = match self.require_network(tag, words[2]) {
            Ok(v) => v,
            Err(r) => return r,
        };
        // Native `NET CLOCKS address [R|1..10]` validates the optional tail
        // before the model records the scan; the mock marks no hardware.
        if words.len() == 4 && !words[3].eq_ignore_ascii_case("R") {
            let n: i64 = words[3].parse().unwrap_or(-1);
            if !(1..=10).contains(&n) {
                return err(
                    tag,
                    status::BAD_REQUEST,
                    "400 Clock target must be in 1..10",
                );
            }
        }
        self.push_event(format!("#e# net {net} clocks"));
        // Toolkit's NetClock class tolerates `120-` progress rows and
        // requires an `address=` fragment; 120- rows also reset Toolkit's
        // reply timeout on long scans (issue #160). The mock has no clock
        // hardware, so one neutral row per modeled output unit is streamed
        // with the zeroed captured row fields of the native shape.
        let current = self.current.clone().unwrap_or_default();
        let mut addresses: Vec<u8> = self.projects[&current].networks[&net]
            .units
            .keys()
            .copied()
            .collect();
        addresses.sort();
        let lines = addresses
            .into_iter()
            .map(|address| {
                format!("120-address={address} output_units=1 clocks_enabled=0 clocks_active=0 burdens_enabled=0")
            })
            .collect();
        ok(tag, lines, "200 OK")
    }

    /// Native `NET RENAME address new-address [nofixrefs]`.
    fn net_rename(&mut self, tag: &str, words: &[&str]) -> Response {
        if !(4..=5).contains(&words.len()) {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 NET RENAME requires an address and destination",
            );
        }
        if words.len() == 5 && !words[4].eq_ignore_ascii_case("nofixrefs") {
            return err(tag, status::BAD_REQUEST, "400 Unknown rename argument");
        }
        let (project, net) = match self.resolve_network_mut(words) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return e;
            }
        };
        let current = self.current.clone().unwrap_or_default();
        if !project.is_empty() && project != current {
            return err(tag, status::NOT_FOUND, "404 Project not selected");
        }
        let dst: i64 = words[3].parse().unwrap_or(-1);
        if !(0..=255).contains(&dst) {
            return err(tag, status::BAD_REQUEST, "400 Invalid network address");
        }
        let Some(proj) = self.current_project_mut() else {
            return err(tag, status::NOT_FOUND, "404 No project selected");
        };
        if u16::from(net) as i64 == dst {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 New network address must differ",
            );
        }
        let Some(network) = proj.networks.remove(&net) else {
            return err(tag, status::NOT_FOUND, "404 Network not found");
        };
        if proj.networks.contains_key(&(dst as u8)) {
            proj.networks.insert(net, network);
            return err(tag, status::CONFLICT_EXISTS, "409 Network already exists");
        }
        let mut network = network;
        network.address = dst as u8;
        proj.networks.insert(dst as u8, network);
        self.remap_network_paths(&current, net, dst as u8);
        self.push_event(format!("#e# net renamed {net} {dst}"));
        ok(tag, vec![], "200 OK")
    }

    /// Native `NET SET_PROJECT_IDENTIFY address project`.
    fn net_set_identity(&mut self, tag: &str, words: &[&str], body: &str) -> Response {
        if words.len() < 3 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 NET SET_PROJECT_IDENTIFY requires an address and project",
            );
        }
        match self.require_network(tag, words[2]) {
            Ok(_) => {}
            Err(_) => return err(tag, status::ABSENT, "401 Network not found"),
        }
        let identity = match project_identity_argument(body) {
            Ok(identity) => identity,
            Err(ProjectIdentityArgumentError::Missing) => {
                return err(
                    tag,
                    status::BAD_REQUEST,
                    "400 Syntax Error: Missing parameter : <project-name>",
                );
            }
            Err(ProjectIdentityArgumentError::TooMany) => {
                return err(
                    tag,
                    status::BAD_REQUEST,
                    "400 Syntax Error: Too many parameters",
                );
            }
            Err(ProjectIdentityArgumentError::Malformed) => {
                return err(
                    tag,
                    status::BAD_REQUEST,
                    "400 Syntax Error: Invalid string parameter : <project-name>",
                );
            }
        };
        if identity.encode_utf16().count() > 8 {
            return err(
                tag,
                status::BAD_REQUEST,
                "400 Syntax Error: String parameter is too long : <project-name>",
            );
        }
        if let Err(error) = cbus_protocol::project_identity::encode_project_identity(&identity) {
            return err(
                tag,
                status::CONFLICT_STATE,
                &format!("408 Operation failed: {error}"),
            );
        }
        ok(tag, vec![], "200 OK.")
    }

    /// Native `CALCULATOR TEST //PROJECT/NET`.
    fn calculator(&mut self, tag: &str, words: &[&str]) -> Response {
        service::calculator::command(self, tag, words)
    }

    /// Shared `//PROJECT/NET` resolution for commands taking one address.
    fn require_network(&mut self, tag: &str, target: &str) -> Result<(String, u8), Response> {
        let words = ["NET", "OP", target];
        let (project, net) = match self.resolve_network_mut(&words) {
            Ok(v) => v,
            Err(mut e) => {
                e.tag = tag.to_string();
                return Err(e);
            }
        };
        let current = self.current.clone().unwrap_or_default();
        if !project.is_empty() && project != current {
            return Err(err(tag, status::NOT_FOUND, "404 Project not selected"));
        }
        if self
            .projects
            .get(&current)
            .and_then(|p| p.networks.get(&net))
            .is_none()
        {
            return Err(err(tag, status::NOT_FOUND, "404 Network not found"));
        }
        Ok((current, net))
    }

    /// Split `//PROJECT/NET` head from any address path.
    fn network_of(&self, path: &str) -> Option<(String, u8)> {
        let t = path.trim_start_matches('/');
        let mut parts = t.split('/');
        let project = parts.next()?.to_string();
        let net: u8 = parts.next()?.parse().ok()?;
        if !self
            .projects
            .get(&project)
            .is_some_and(|p| p.networks.contains_key(&net))
        {
            return None;
        }
        Some((project, net))
    }

    /// Split a unit path `//PROJECT/NET/p/ADDR[/...]` into parts.
    pub(crate) fn split_unit(path: &str) -> Option<(String, u8, u8)> {
        let t = path.trim_start_matches('/');
        let parts: Vec<&str> = t.split('/').collect();
        if parts.len() < 4 || !parts[2].eq_ignore_ascii_case("p") {
            return None;
        }
        let net: u8 = parts[1].parse().ok()?;
        let addr: u8 = parts[3].parse().ok()?;
        Some((parts[0].to_string(), net, addr))
    }

    /// Resolve a unit path against existing projects/networks.
    fn unit_of(&self, path: &str) -> Option<(String, u8, u8)> {
        let (project, net, addr) = Self::split_unit(path)?;
        self.projects
            .get(&project)
            .filter(|p| p.networks.contains_key(&net))
            .map(|_| (project, net, addr))
    }

    /// Resolve a native OID in the selected project. Repository project
    /// copies retain OIDs, so more than one loaded project can contain the
    /// same identity. The selected project disambiguates those records.
    fn level_key(&self, oid: &str) -> Option<String> {
        let current = self.current.as_deref()?;
        self.db_levels.iter().find_map(|(key, level)| {
            if level.oid != oid {
                return None;
            }
            let project = level
                .parent
                .trim_start_matches('/')
                .split('/')
                .next()
                .unwrap_or("");
            (current == project).then(|| key.clone())
        })
    }

    fn level(&self, oid: &str) -> Option<&DbLevel> {
        let key = self.level_key(oid)?;
        self.db_levels.get(&key)
    }

    fn level_mut(&mut self, oid: &str) -> Option<&mut DbLevel> {
        let key = self.level_key(oid)?;
        self.db_levels.get_mut(&key)
    }

    /// True when an issued OID belongs to the currently selected project's
    /// durable database. OIDs are not global capabilities: repository copies
    /// may share one identity, and an unrelated selection must not expose it.
    fn oid_in_current_project(&self, oid: &str) -> bool {
        let Some(current) = self.current.as_deref() else {
            return false;
        };
        if self
            .invalidated_unit_oid_lookups
            .contains(&(current.to_string(), oid.to_string()))
        {
            return false;
        }
        self.projects.get(current).is_some_and(|project| {
            self.named_project_oid(current) == Some(oid)
                || Self::tag_network_oids(project)
                    .iter()
                    .any(|value| value == oid)
        }) || self.pending_object(current, oid).is_some()
            || self.projects.get(current).is_some_and(|project| {
                project.networks.values().any(|network| {
                    network.oid == oid || network.units.values().any(|unit| unit.oid == oid)
                })
            })
            || self.level_key(oid).is_some()
    }

    /// Database OID of an addressed Group, as native load-change rows print
    /// it. A group created only by bus traffic has no database identity.
    pub(crate) fn lighting_group_oid(&self, project: &str, path: &str) -> Option<&str> {
        self.db_pending
            .values()
            .filter(|object| {
                object.project == project
                    && object.element == "Group"
                    && object.path.as_deref() == Some(path)
            })
            .max_by(|a, b| (a.xml_order, &a.oid).cmp(&(b.xml_order, &b.oid)))
            .map(|object| object.oid.as_str())
    }

    fn last_unit_by_oid(&self, project: &str, oid: &str) -> Option<&Unit> {
        // A deleted key stays absent until the next index rebuild, even
        // when a single same-OID survivor remains.
        if self
            .invalidated_unit_oid_lookups
            .contains(&(project.to_string(), oid.to_string()))
        {
            return None;
        }
        if self.current.as_deref() == Some(project) {
            if self
                .selected_cross_network_oid_path(oid)
                .is_some_and(|path| Self::split_unit(&path).is_none())
            {
                // In the captured two-Network shape the winning Network's
                // Application wins over the other Network's Unit.
                return None;
            }
            if let Some(path) = self.selected_duplicate_unit_path(oid) {
                let (_, network, address) = Self::split_unit(&path)?;
                return self
                    .projects
                    .get(project)?
                    .networks
                    .get(&network)?
                    .units
                    .get(&address);
            }
        }
        self.projects
            .get(project)?
            .networks
            .iter()
            .flat_map(|(network_address, network)| {
                network
                    .units
                    .values()
                    .map(move |unit| (*network_address, unit))
            })
            .filter(|(_, unit)| unit.oid == oid)
            .max_by_key(|(network_address, unit)| (*network_address, unit.address))
            .map(|(_, unit)| unit)
    }

    /// Path of the only Unit with `oid` in the selected project, when no
    /// other database object shares that OID.
    fn unique_unit_path_by_oid(&self, oid: &str) -> Option<String> {
        let project = self.current.as_deref()?;
        if self.pending_object(project, oid).is_some()
            || self
                .invalidated_unit_oid_lookups
                .contains(&(project.to_string(), oid.to_string()))
        {
            return None;
        }
        let mut matches = self
            .projects
            .get(project)?
            .networks
            .iter()
            .flat_map(|(net, network)| {
                network
                    .units
                    .values()
                    .filter(move |unit| unit.oid == oid)
                    .map(move |unit| format!("//{project}/{net}/p/{}", unit.address))
            });
        let path = matches.next()?;
        matches.next().is_none().then_some(path)
    }

    fn duplicated_unit_oid_in_current_project(&self, oid: &str) -> bool {
        let Some(project) = self.current.as_deref() else {
            return false;
        };
        let units = self.projects.get(project).map_or(0, |record| {
            record
                .networks
                .values()
                .flat_map(|network| network.units.values())
                .filter(|unit| unit.oid == oid)
                .count()
        });
        units > 0 && units + usize::from(self.pending_object(project, oid).is_some()) > 1
    }

    /// Native OID lookup returns the object registered last while walking
    /// each Network's Applications (with descendants) and then its Units in
    /// submission order. One Unit therefore beats one Application in either
    /// XML order, and the final submitted Unit wins among any number of
    /// same-OID Units in one Network. Other collision shapes remain guarded.
    fn selected_duplicate_unit_path(&self, oid: &str) -> Option<String> {
        if let Some(path) = self.selected_cross_network_oid_path(oid) {
            return Self::split_unit(&path).map(|_| path);
        }
        let project = self.current.as_deref()?;
        let cross_kind = self
            .db_pending
            .values()
            .filter(|object| object.project == project && object.oid == oid)
            .collect::<Vec<_>>();
        if !cross_kind.is_empty()
            && (cross_kind.len() != 1 || cross_kind[0].element != "Application")
        {
            return None;
        }
        let matches = self
            .projects
            .get(project)?
            .networks
            .iter()
            .flat_map(|(net, network)| {
                network
                    .units
                    .values()
                    .filter(move |unit| unit.oid == oid)
                    .map(move |unit| (*net, unit.address))
            })
            .collect::<Vec<_>>();
        if !(if cross_kind.is_empty() {
            matches.len() >= 2
        } else {
            !matches.is_empty()
        }) || matches.iter().any(|(network, _)| *network != matches[0].0)
        {
            return None;
        }
        let net = matches[0].0;
        if !cross_kind.is_empty()
            && !cross_kind[0].path.as_deref().is_some_and(|path| {
                path.strip_prefix(&format!("//{project}/{net}/"))
                    .is_some_and(|address| address.parse::<u8>().is_ok())
            })
        {
            return None;
        }
        let network = self.projects.get(project)?.networks.get(&net)?;
        let mut order = network
            .unit_xml_order
            .iter()
            .copied()
            .filter(|address| matches.iter().any(|(_, matched)| matched == address));
        let address = order.next_back()?;
        if !matches
            .iter()
            .all(|(_, matched)| network.unit_xml_order.contains(matched))
        {
            return None;
        }
        Some(format!("//{project}/{net}/p/{address}"))
    }

    /// Owned build-2001 probes cover exactly one shared-OID object in each
    /// of two Networks. Native walks Networks in list (creation) order and
    /// the object registered last wins, independently of document insertion
    /// order, Unit address and whether it is a Unit or a leaf Application.
    /// The first captures created 254 before 253, so repositories without a
    /// recorded creation order keep that observed lower-address winner.
    /// Distinct Unit addresses keep our addressed metadata keys lossless;
    /// wider network and mixed-object shapes remain guarded.
    fn selected_cross_network_oid_path(&self, oid: &str) -> Option<String> {
        let project = self.current.as_deref()?;
        let record = self.projects.get(project)?;
        if record.networks.len() != 2 {
            return None;
        }
        let mut order = record
            .networks
            .values()
            .map(|network| (network.created_seq, network.address))
            .collect::<Vec<_>>();
        order.sort_unstable();
        let order = if order.iter().all(|(seq, _)| *seq > 0) {
            // Later list position first: it is the winner.
            [order[1].1, order[0].1]
        } else {
            let mut addresses = [order[0].1, order[1].1];
            addresses.sort_unstable();
            addresses
        };
        let mut paths = Vec::new();
        let mut unit_addresses = Vec::new();
        let mut unit_count = 0;
        for network in order {
            let units = record.networks[&network]
                .units
                .values()
                .filter(|unit| unit.oid == oid)
                .collect::<Vec<_>>();
            let applications = self
                .db_pending
                .values()
                .filter(|object| {
                    object.project == project
                        && object.element == "Application"
                        && object.oid == oid
                        && object.path.as_deref().is_some_and(|path| {
                            path.rsplit_once('/').is_some_and(|(parent, _)| {
                                parent == format!("//{project}/{network}")
                            })
                        })
                })
                .collect::<Vec<_>>();
            if units.len() + applications.len() != 1 {
                return None;
            }
            if let Some(unit) = units.first() {
                unit_count += 1;
                unit_addresses.push(unit.address);
                paths.push(format!("//{project}/{network}/p/{}", unit.address));
            } else {
                let application = applications[0];
                // The original capture used only leaf Applications. Their
                // path remains independent of the other Network's Unit.
                if self.db_pending.values().any(|child| {
                    child.project == project
                        && child.path.as_deref().is_some_and(|path| {
                            path.starts_with(&format!(
                                "{}/",
                                application.path.as_deref().unwrap_or("")
                            ))
                        })
                }) {
                    return None;
                }
                paths.push(application.path.clone()?);
            }
        }
        if unit_count == 0 || (unit_count == 2 && unit_addresses[0] == unit_addresses[1]) {
            return None;
        }
        // The first entry is the winning Network's object.
        Some(paths.remove(0))
    }

    fn duplicated_application_oid(&self, project: &str, oid: &str) -> bool {
        self.db_pending
            .values()
            .filter(|object| {
                object.project == project && object.element == "Application" && object.oid == oid
            })
            .count()
            > 1
    }

    fn duplicated_application_oid_in_current_project(&self, oid: &str) -> bool {
        self.current
            .as_deref()
            .is_some_and(|project| self.duplicated_application_oid(project, oid))
    }

    /// Issue a deterministic OID for `Level`/`NetVar` creation and units.
    ///
    /// The counter is process-global so parallel connections (each with
    /// their own `Server`) never issue colliding OIDs.
    fn issue_oid(&mut self) -> String {
        loop {
            let oid = fresh_oid();
            if self.known_oids.insert(oid.clone()) {
                return oid;
            }
        }
    }
}

static NEXT_OID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Advance the deterministic allocator beyond an identity restored from
/// durable state. Vendor UUIDs use another shape and do not affect it.
pub(crate) fn reserve_restored_oid(oid: &str) {
    let Some(suffix) = oid.strip_prefix("00000000-0000-0000-0000-") else {
        return;
    };
    if let Ok(value) = u64::from_str_radix(suffix, 16) {
        NEXT_OID.fetch_max(
            value.saturating_add(1),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}

/// Process-global OID source shared by units and levels.
pub(crate) fn fresh_oid() -> String {
    let n = NEXT_OID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("00000000-0000-0000-0000-{n:012x}")
}

fn eq_verb(upper: &str, verb: &str) -> bool {
    upper == verb || upper.starts_with(&format!("{verb} "))
}

fn starts_with(upper: &str, prefix: &str) -> bool {
    upper == prefix
        || upper.starts_with(&format!("{prefix} "))
        || upper.starts_with(&format!("{prefix}/"))
}

fn is_lighting(upper: &str) -> bool {
    upper == "LIGHTING" || upper.starts_with("LIGHTING ") || upper.starts_with("LIGHTING/")
}

/// `TRIGGER|ENABLE LABEL|UNICODELABEL ...` families (see `NativeLabels`).
fn is_label_command(upper: &str) -> bool {
    upper.starts_with("TRIGGER LABEL")
        || upper.starts_with("TRIGGER UNICODELABEL")
        || upper.starts_with("ENABLE LABEL")
        || upper.starts_with("ENABLE UNICODELABEL")
}

/// Opaque native address token: nonempty with no comment marker.
/// Native addresses arrive as project paths, OID paths or saved tags.
fn valid_target(token: &str) -> bool {
    !token.is_empty() && !token.contains('#')
}

/// Canonical UUID text used by native database object identities.
fn valid_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// Decimal byte value.
fn valid_byte(word: &str) -> bool {
    word.parse::<i64>().is_ok_and(|v| (0..=255).contains(&v))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Native C-Gate 3.4 rejects a PROJECT COPY destination longer than eight
/// ASCII project-name characters with `408 ... Invalid new project name`.
/// Keep this narrower than cmqttd's existing internal project namespace.
fn valid_project_copy_name(name: &str) -> bool {
    name.len() <= 8 && valid_name(name)
}

fn split_network(target: &str) -> (String, String) {
    let t = target.trim_start_matches('/');
    let parts: Vec<&str> = t.split('/').collect();
    if parts.len() >= 2 {
        (parts[0].to_string(), parts[1].to_string())
    } else {
        (
            String::new(),
            parts.first().copied().unwrap_or("").to_string(),
        )
    }
}

/// Validate a lighting level byte through the shared wire codec range.
pub fn valid_lighting_level(level: i64) -> bool {
    (0..=255).contains(&level)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topology_network(
        address: u8,
        iface_type: &str,
        iface_addr: &str,
        bridge_units: &[u8],
    ) -> Network {
        Network {
            oid: format!("oid-{address}"),
            interface_oid: format!("interface-oid-{address}"),
            address,
            name: format!("Network {address}"),
            iface_type: iface_type.to_string(),
            iface_addr: iface_addr.to_string(),
            state: NetworkState::Open,
            retries: default_network_retries(),
            units: bridge_units
                .iter()
                .map(|unit| (*unit, Unit::blank(*unit, "BRIDGE2N")))
                .collect(),
            unit_xml_order: bridge_units.to_vec(),
            application_creation_order: ApplicationCreationOrder::known(),
            created_seq: 0,
            physical: HashMap::new(),
            levels: HashMap::new(),
        }
    }

    #[test]
    fn literal_send_and_background_job_rows_match_the_toolkit_checks() {
        // A `START_BACKGROUND_JOB` and `SEND` contract (issue #160).
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        let job = s.handle("[3] START_BACKGROUND_JOB XmlToSqlTransformJob");
        assert_eq!(job.status, 200);
        assert_eq!(job.final_text, "200 OK.");
        let unknown_job = s.handle("[4] START_BACKGROUND_JOB Nope");
        assert_eq!(unknown_job.status, 400);
        assert!(
            unknown_job
                .final_text
                .contains("The background job is not defined."),
            "{unknown_job:?}"
        );
        assert_eq!(s.handle("[5] START_BACKGROUND_JOB").status, 400);
        // A closed network adds the native send-error row before the empty
        // 300 Response= completion row Toolkit's SendCALIdentify finishes on.
        let sent = s.handle("[6] send 254 0021");
        assert_eq!(sent.status, 300);
        assert_eq!(sent.final_text, "300 Response=");
        assert_eq!(
            sent.lines,
            ["524-//TEST/254: Command send error".to_string()]
        );
        let unknown_net = s.handle("[7] send 299 0021");
        assert_eq!(unknown_net.status, 401);
        assert_eq!(
            s.handle("[8] send").status,
            400,
            "SEND without an object is the native syntax error"
        );
    }

    #[test]
    fn event_mode_words_toolkit_sends_replay_across_the_baseline() {
        // The bare downstream components Toolkit's listener sends complete
        // like the e-words (issue #160); garbage stays the recorded failure.
        let mut mode = EventMode::OFF;
        assert_eq!(mode.apply_native("c0"), Ok(()));
        assert_eq!(mode.status, 0);
        assert_eq!(mode.config, 0);
        assert_eq!(mode.apply_native("c1"), Ok(()));
        assert_eq!(mode.config, 1);
        let mut mode = EventMode::OFF;
        assert_eq!(mode.apply_native("s1"), Ok(()));
        assert_eq!(mode.status, 1);
        assert_eq!(mode.to_string(), "e0s1c0");
        // The e-words keep the retained grammar, including after s/c changes.
        let mut mode = EventMode::OFF;
        assert_eq!(mode.apply_native("s1"), Ok(()));
        assert_eq!(mode.apply_native("e9"), Ok(()));
        assert_eq!(mode.to_string(), "e9s1c0");
        assert_eq!(mut_mode_with("e20s0c0"), Err("Bad mode string"));
        assert_eq!(mut_mode_with("x9"), Err("Bad mode string"));
        assert_eq!(mut_mode_with("s"), Err("Bad mode string"));
        assert_eq!(mut_mode_with("c00"), Err("Bad mode string"));
        let mut mode = EventMode::OFF;
        assert_eq!(mode.apply_native("c1"), Ok(()));
        assert!(!mode.is_off());
        assert!(mode.delivers(EventCategory::Config));
    }

    fn mut_mode_with(word: &str) -> Result<(), &'static str> {
        EventMode::OFF.clone().apply_native(word)
    }

    fn application_order_server() -> Server {
        let mut server = Server::new(AccessLevel::Program).with_programming(true);
        assert_eq!(server.handle("[new] PROJECT NEW ORDER").status, 200);
        assert_eq!(
            server
                .handle("[net] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        server
    }

    fn order_application(server: &mut Server, address: u8) {
        let response = server.handle(&format!(
            "[app] DBADDSAFE //ORDER/254 Application {address} App{address}"
        ));
        assert_eq!(response.status, 301, "{}", response.final_text);
    }

    fn order_object(server: &Server, address: u8) -> ParsedDbXmlObject {
        let target = server
            .resolve_db_xml_target(&format!("//ORDER/254/{address}"))
            .unwrap();
        ParsedDbXmlObject {
            kind: DbXmlKind::Application,
            oid: target.oid,
            tag: format!("App{address}"),
            address,
            value: None,
            interface: None,
            units: Vec::new(),
            children: Vec::new(),
            extras: DbXmlExtras::default(),
            description: None,
        }
    }

    #[test]
    fn application_creation_order_filters_stale_duplicate_and_unexported_addresses() {
        let mut order = ApplicationCreationOrder::known();
        for address in [72, 0, 71, 255, 66, 72] {
            order.record(address);
        }
        assert_eq!(order.addresses, [72, 0, 71, 255, 66]);
        assert_eq!(order.ordered([0, 66, 71, 72]), [72, 0, 71, 66]);
        order.addresses.extend([0, 99]); // Defensive loading of stale metadata.
        assert_eq!(order.ordered([0, 66, 71, 72]), [72, 0, 71, 66]);
        assert_eq!(order.ordered([0, 65, 66, 71, 72]), [72, 0, 71, 66, 65]);
    }

    #[test]
    fn application_creation_order_legacy_json_prefix_stays_unknown_after_append_and_copy() {
        let mut value = serde_json::to_value(topology_network(254, "Cni", "local", &[])).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("application_creation_order");
        let mut restored: Network = serde_json::from_value(value).unwrap();
        assert!(
            restored
                .application_creation_order
                .historical_prefix_unknown
        );
        assert_eq!(
            restored.application_addresses_in_creation_order([72, 0]),
            [0, 72]
        );
        restored.application_creation_order.record(66);
        assert_eq!(
            restored.application_addresses_in_creation_order([72, 0, 66]),
            [0, 72, 66]
        );
        let encoded = serde_json::to_string(&restored).unwrap();
        let reopened: Network = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            reopened.application_creation_order,
            restored.application_creation_order
        );
        assert!(
            reopened
                .application_creation_order
                .historical_prefix_unknown
        );

        let mut server = application_order_server();
        for address in [72, 0] {
            order_application(&mut server, address);
        }
        server
            .projects
            .get_mut("ORDER")
            .unwrap()
            .networks
            .get_mut(&254)
            .unwrap()
            .application_creation_order = ApplicationCreationOrder::default();
        order_application(&mut server, 66);
        assert_eq!(server.handle("[copy] PROJECT COPY ORDER COPY").status, 200);
        assert_eq!(
            server.projects["COPY"].networks[&254].application_creation_order,
            server.projects["ORDER"].networks[&254].application_creation_order
        );
        assert_eq!(
            server.projects["COPY"].networks[&254]
                .application_addresses_in_creation_order([72, 0, 66]),
            [0, 72, 66]
        );
    }

    #[test]
    fn application_creation_order_shared_create_rename_readdress_delete_recreate() {
        let mut server = application_order_server();
        for address in [72, 0, 71, 66] {
            order_application(&mut server, address);
        }
        assert_eq!(
            server
                .handle("[name] DBSETSAFE //ORDER/254/72/TagName Renamed")
                .status,
            200
        );
        // Numeric SAFE non-unit fields are an opaque scalar store. The
        // admitted identity move is the OID-targeted unsafe DBSET contract.
        let moving_oid = server.resolve_db_xml_target("//ORDER/254/71").unwrap().oid;
        assert_eq!(
            server
                .handle(&format!("[move] DBSET !{moving_oid}/Address 70"))
                .status,
            200
        );
        assert_eq!(
            server.projects["ORDER"].networks[&254]
                .application_creation_order
                .addresses,
            [72, 0, 70, 66]
        );
        assert!(!server.db_fields.contains_key("//ORDER/254/71/TagName"));
        assert_eq!(server.handle("[delete] DBDELETE //ORDER/254/0").status, 200);
        order_application(&mut server, 0);
        assert_eq!(
            server.projects["ORDER"].networks[&254]
                .application_creation_order
                .addresses,
            [72, 70, 66, 0]
        );
        let oid = server.resolve_db_xml_target("//ORDER/254/70").unwrap().oid;
        assert_eq!(
            server
                .handle(&format!("[oid-delete] DBDELETE !{oid}"))
                .status,
            200
        );
        assert_eq!(
            server.projects["ORDER"].networks[&254]
                .application_creation_order
                .addresses,
            [72, 66, 0]
        );
        assert_eq!(server.handle("[copy] PROJECT COPY ORDER COPY").status, 200);
        assert_eq!(
            server.projects["COPY"].networks[&254]
                .application_creation_order
                .addresses,
            [72, 66, 0]
        );
    }

    #[test]
    fn application_creation_order_records_pending_completion_not_oid_allocation() {
        let mut server = application_order_server();
        let pending = server.handle("[pending] DBADD //ORDER/254 Application");
        assert_eq!(pending.status, 301);
        let oid = pending.final_text.strip_prefix("301 OID=").unwrap();
        assert_eq!(
            server
                .handle(&format!("[address] DBSET !{oid}/Address 74"))
                .status,
            200
        );
        assert!(server.projects["ORDER"].networks[&254]
            .application_creation_order
            .addresses
            .is_empty());
        order_application(&mut server, 72);
        assert_eq!(
            server
                .handle(&format!("[complete] DBSET !{oid}/TagName Pending"))
                .status,
            200
        );
        assert_eq!(
            server.projects["ORDER"].networks[&254]
                .application_creation_order
                .addresses,
            [72, 74]
        );
        assert_eq!(
            server
                .handle(&format!("[rename] DBSET !{oid}/TagName Again"))
                .status,
            200
        );
        assert_eq!(
            server.projects["ORDER"].networks[&254]
                .application_creation_order
                .addresses,
            [72, 74]
        );
    }

    #[test]
    fn application_creation_order_application_replacement_preserves_position_and_conflict() {
        let mut server = application_order_server();
        for address in [72, 0, 71] {
            order_application(&mut server, address);
        }
        let target = server.resolve_db_xml_target("//ORDER/254/0").unwrap();
        let mut replacement = order_object(&server, 0);
        replacement.tag = "Replaced".into();
        replacement.address = 66;
        server
            .apply_db_xml_replacement(&target, &replacement)
            .unwrap();
        assert_eq!(
            server.projects["ORDER"].networks[&254]
                .application_creation_order
                .addresses,
            [72, 66, 71]
        );
        let target = server.resolve_db_xml_target("//ORDER/254/66").unwrap();
        replacement.address = 72;
        let fields = server.db_fields.clone();
        let order = server.projects["ORDER"].networks[&254]
            .application_creation_order
            .clone();
        assert_eq!(
            server
                .apply_db_xml_replacement(&target, &replacement)
                .unwrap_err()
                .0,
            409
        );
        assert_eq!(server.db_fields, fields);
        assert_eq!(
            server.projects["ORDER"].networks[&254].application_creation_order,
            order
        );
    }

    #[test]
    fn application_creation_order_whole_network_replace_keeps_identity_and_live_state() {
        let mut server = application_order_server();
        for address in [72, 0, 71] {
            order_application(&mut server, address);
        }
        let target = server.resolve_db_xml_target("//ORDER/254").unwrap();
        let previous = server.projects["ORDER"].networks[&254].clone();
        // Incomplete-object completion retains its OID-based parent even
        // after acquiring a canonical path. Replacement uses the live path.
        for pending in server.db_pending.values_mut() {
            if pending.path.as_deref() == Some("//ORDER/254/72") {
                pending.parent = format!("!{}", previous.oid);
            }
        }
        let mut moved = order_object(&server, 72);
        moved.address = 73;
        let child0 = order_object(&server, 0);
        let child71 = order_object(&server, 71);
        let mut fresh = child0.clone();
        fresh.address = 66;
        fresh.oid = server.issue_oid();
        fresh.tag = "Fresh".into();
        let replacement = ParsedDbXmlObject {
            kind: DbXmlKind::Network,
            oid: target.oid.clone(),
            tag: "Replacement".into(),
            address: 254,
            value: None,
            interface: Some(ParsedDbXmlInterface {
                oid: previous.interface_oid.clone(),
                interface_type: previous.iface_type.clone(),
                interface_address: previous.iface_addr.clone(),
                extras: DbXmlExtras::default(),
            }),
            units: Vec::new(),
            children: vec![fresh, child71, child0, moved],
            extras: DbXmlExtras::default(),
            description: None,
        };
        let owner = server
            .projects
            .get_mut("ORDER")
            .unwrap()
            .networks
            .get_mut(&254)
            .unwrap();
        owner.levels.insert((56, 1), 127);
        owner.physical.insert(20, Unit::blank(20, "Physical"));
        owner.retries = 7;
        server
            .apply_db_xml_replacement(&target, &replacement)
            .unwrap();
        let owner = &server.projects["ORDER"].networks[&254];
        assert_eq!(owner.application_creation_order.addresses, [73, 0, 71, 66]);
        assert!(!owner.application_creation_order.historical_prefix_unknown);
        assert_eq!(owner.levels[&(56, 1)], 127);
        assert_eq!(owner.physical[&20].fields["UnitName"], "Physical");
        assert_eq!(owner.retries, 7);
        // Unique OIDs have no XML collision-selection positions. Recording
        // chronology must not invent or alter that independent metadata.
        for address in [66, 71, 0, 73] {
            assert_eq!(
                server
                    .db_pending
                    .values()
                    .find(|object| object.path.as_deref()
                        == Some(format!("//ORDER/254/{address}").as_str()))
                    .unwrap()
                    .xml_order,
                None
            );
        }
    }

    #[test]
    fn application_creation_order_unknown_network_replacement_does_not_recredit_old_labels() {
        let mut server = application_order_server();
        for address in [72, 0] {
            order_application(&mut server, address);
        }
        server
            .projects
            .get_mut("ORDER")
            .unwrap()
            .networks
            .get_mut(&254)
            .unwrap()
            .application_creation_order = ApplicationCreationOrder::default();
        let target = server.resolve_db_xml_target("//ORDER/254").unwrap();
        let previous = &server.projects["ORDER"].networks[&254];
        let mut new_child = order_object(&server, 0);
        new_child.address = 66;
        new_child.oid = fresh_oid();
        let replacement = ParsedDbXmlObject {
            kind: DbXmlKind::Network,
            oid: target.oid.clone(),
            tag: "Replacement".into(),
            address: 254,
            value: None,
            interface: Some(ParsedDbXmlInterface {
                oid: previous.interface_oid.clone(),
                interface_type: previous.iface_type.clone(),
                interface_address: previous.iface_addr.clone(),
                extras: DbXmlExtras::default(),
            }),
            units: Vec::new(),
            children: vec![
                order_object(&server, 72),
                new_child,
                order_object(&server, 0),
            ],
            extras: DbXmlExtras::default(),
            description: None,
        };
        server
            .apply_db_xml_replacement(&target, &replacement)
            .unwrap();
        let owner = &server.projects["ORDER"].networks[&254];
        assert_eq!(owner.application_creation_order.addresses, [66]);
        assert!(owner.application_creation_order.historical_prefix_unknown);
        assert_eq!(
            owner.application_addresses_in_creation_order([72, 0, 66]),
            [0, 72, 66]
        );
    }

    #[test]
    fn bridge_topology_resolves_native_forward_reverse_and_database_forms() {
        let project = Project {
            tag_networks: Default::default(),
            name: "TOPO".into(),
            networks: HashMap::from([
                (254, topology_network(254, "CNI", "127.0.0.1:10001", &[253])),
                (
                    253,
                    topology_network(253, "Bridge", "254/p/253", &[252, 254]),
                ),
                (252, topology_network(252, "Bridge", "253/p/252", &[253])),
            ]),
        };
        assert_eq!(network_path(&project, 254, 253).unwrap(), [253]);
        assert_eq!(network_path(&project, 254, 252).unwrap(), [253, 252]);
        assert_eq!(network_path(&project, 252, 254).unwrap(), [253, 254]);

        let mut server = Server::new(AccessLevel::Admin).with_programming(true);
        server.current = Some("TOPO".into());
        server.projects.insert("TOPO".into(), project);
        server.known_oids.extend([
            "oid-254".to_string(),
            "oid-253".to_string(),
            "oid-252".to_string(),
        ]);
        let compact = server.handle("[1] DBNETWORKPATH 254 252 COMPACT");
        assert_eq!(compact.status, 136);
        assert_eq!(compact.final_text, "136 FDFC");
        let oid = server.handle("[2] DBNETWORKPATH 254 252 OID");
        assert_eq!(oid.status, 137);
        assert_eq!(oid.lines, ["oid-253"]);
        assert_eq!(oid.final_text, "137 oid-252");
        let resolved = server.handle("[3] DBGET !oid-252/OID");
        assert_eq!(resolved.status, 342);
        assert_eq!(resolved.final_text, "342 !oid-252/OID=oid-252");

        // Selected C-Gate 3.4.0_2001 treats START == END as a failed path,
        // regardless of the requested/default output mode. Its parser chooses
        // COMPACT only for that literal fourth token; unknown modes fall back
        // to OID and trailing tokens are ignored.
        for command in [
            "[4] DBNETWORKPATH 254 254 COMPACT",
            "[5] DBNETWORKPATH 254 254 OID",
            "[6] DBNETWORKPATH 254 254",
            "[7] DBNETWORKPATH 254 254 BANANA",
        ] {
            let response = server.handle(command);
            assert_eq!(response.status, 408);
            assert_eq!(
                response.final_text,
                "408 Operation failed: Network path discovery failed: No path found"
            );
        }
        let unknown_mode = server.handle("[8] DBNETWORKPATH 254 253 BANANA");
        assert_eq!(unknown_mode.status, 137);
        assert_eq!(unknown_mode.final_text, "137 oid-253");
        let trailing = server.handle("[9] DBNETWORKPATH 254 253 COMPACT EXTRA");
        assert_eq!(trailing.status, 136);
        assert_eq!(trailing.final_text, "136 FD");
        assert_eq!(
            server.handle("[10] DBNETWORKPATH").final_text,
            "400 Syntax Error: No starting network given"
        );
        assert_eq!(
            server.handle("[11] DBNETWORKPATH 254").final_text,
            "400 Syntax Error: No ending address given"
        );
    }

    #[test]
    fn bridge_topology_fails_closed_for_missing_units_cycles_and_long_paths() {
        let mut project = Project {
            tag_networks: Default::default(),
            name: "BAD".into(),
            networks: HashMap::from([
                (254, topology_network(254, "CNI", "", &[])),
                (253, topology_network(253, "Bridge", "254/p/253", &[254])),
            ]),
        };
        assert!(network_path(&project, 254, 253)
            .unwrap_err()
            .contains("no bridge unit"));
        project.networks.get_mut(&254).unwrap().iface_type = "Bridge".into();
        project.networks.get_mut(&254).unwrap().iface_addr = "253/p/254".into();
        assert!(network_path(&project, 254, 253)
            .unwrap_err()
            .contains("cycle"));

        let mut networks = HashMap::new();
        networks.insert(254, topology_network(254, "CNI", "", &[253]));
        for child in (247_u8..=253).rev() {
            let parent = child + 1;
            let next = child.checked_sub(1).into_iter().collect::<Vec<_>>();
            networks.insert(
                child,
                topology_network(child, "Bridge", &format!("{parent}/p/{child}"), &next),
            );
        }
        let long = Project {
            tag_networks: Default::default(),
            name: "LONG".into(),
            networks,
        };
        assert!(network_path(&long, 254, 247)
            .unwrap_err()
            .contains("six bridges"));
    }

    #[test]
    fn bridge_interface_unit_does_not_replace_the_conventional_route_address() {
        let mut project = Project {
            tag_networks: Default::default(),
            name: "MISMATCH".into(),
            networks: HashMap::from([
                (254, topology_network(254, "CNI", "", &[42])),
                (200, topology_network(200, "Bridge", "254/p/42", &[254])),
            ]),
        };

        // Native 3.4 resolves the reverse direction through the parent
        // network address, but refuses the forward direction until the
        // conventional unit at the far-side network address exists. The
        // interface's final /p/42 component is not emitted as the route.
        assert_eq!(network_path(&project, 200, 254).unwrap(), [254]);
        assert!(network_path(&project, 254, 200)
            .unwrap_err()
            .contains("unit at address 200"));

        let mut server = Server::new(AccessLevel::Admin).with_programming(true);
        server.current = Some("MISMATCH".into());
        server.projects.insert("MISMATCH".into(), project.clone());
        let missing = server.handle("[1] DBNETWORKPATH 254 200 COMPACT");
        assert_eq!(missing.status, 408);
        assert_eq!(
            missing.final_text,
            "408 Operation failed: Network path discovery failed: No path found"
        );

        project
            .networks
            .get_mut(&254)
            .unwrap()
            .units
            .insert(200, Unit::blank(200, "BRIDGE2N"));
        assert_eq!(network_path(&project, 254, 200).unwrap(), [200]);
        // Native 3.4 continues to resolve this path after DBDELETE removes
        // interface unit 42. DBNETWORKPATH parses the suffix but does not
        // require that interface unit; only conventional route unit 200 is
        // required in this direction.
        project.networks.get_mut(&254).unwrap().units.remove(&42);
        assert_eq!(network_path(&project, 254, 200).unwrap(), [200]);
        server.projects.insert("MISMATCH".into(), project);
        let routed = server.handle("[2] DBNETWORKPATH 254 200 COMPACT");
        assert_eq!(routed.status, 136);
        assert_eq!(routed.final_text, "136 C8");
    }

    #[test]
    fn live_serial_alternates_do_not_change_database_json() {
        let mut unit = Unit::blank(5, "Unit");
        unit.serial_alternates = vec!["101136.1558".to_string(), "101136.1559".to_string()];
        let json = serde_json::to_value(&unit).unwrap();
        assert!(json.get("serial_alternates").is_none());
        let restored: Unit = serde_json::from_value(json).unwrap();
        assert!(restored.serial_alternates.is_empty());
    }

    #[test]
    fn greeting_prefix() {
        assert!(Server::greeting().starts_with(GREETING_PREFIX));
    }

    #[test]
    fn event_modes_parse_report_and_filter() {
        // Manual 4.5.83 equivalences and round-trip display.
        assert_eq!(EventMode::parse("ON"), Some(EventMode::DEFAULT));
        assert_eq!(EventMode::parse("off"), Some(EventMode::OFF));
        assert_eq!(EventMode::DEFAULT.to_string(), "e+s0c0");
        assert_eq!(EventMode::OFF.to_string(), "e0s0c0");
        let mode = EventMode::parse("e5s1c1").expect("valid mode");
        assert_eq!(mode.to_string(), "e5s1c1");
        assert!(EventMode::parse("e5s1c1").is_some());
        for accepted in ["e", "e5s1c", "e5s1c12", "E5S1C1", "e+s2c1"] {
            assert!(EventMode::parse(accepted).is_some(), "{accepted}");
        }
        for bad in ["", "e10s1c1", "e+sAc1", "bogus"] {
            assert!(EventMode::parse(bad).is_none(), "{bad}");
        }
        let mut partial = EventMode::OFF;
        assert_eq!(partial.apply_native("e9s9c9"), Ok(()));
        assert_eq!(partial.apply_native("e10s1c1"), Err("Bad mode string"));
        assert_eq!(partial.to_string(), "e1s9c9");
        assert_eq!(partial.apply_native("e5sAc1"), Err("Bad event level digit"));
        assert_eq!(partial.to_string(), "e5s9c9");
        assert!(EventMode::OFF.is_off());
        assert!(!EventMode::DEFAULT.is_off());
        // Delivery: unlevelled `#e#` lines pass any `e` but `e0`.
        assert!(EventMode::DEFAULT.delivers(EventCategory::Event));
        assert!(!EventMode::OFF.delivers(EventCategory::Event));
        assert!(!EventMode::DEFAULT.delivers(EventCategory::Status));
        assert!(!EventMode::DEFAULT.delivers(EventCategory::Config));
        assert!(mode.delivers(EventCategory::Status));
        assert!(mode.delivers(EventCategory::Config));
        // The vector distinguishes native loopback status observation from
        // the corresponding BA/BG bytecode inference for config fanout.
        for line in include_str!("../../testdata/vectors/cgate_event_fanout.jsonl").lines() {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let selector = EventMode::parse(row["mode"].as_str().unwrap()).unwrap();
            assert_eq!(
                selector.delivers_line(row["line"].as_str().unwrap()),
                row["deliver"].as_bool().unwrap(),
                "{line}"
            );
        }
        // Categories use the default C-Gate event mapping.
        assert_eq!(event_category("#e# x"), EventCategory::Event);
        assert_eq!(event_category("#s# x"), EventCategory::Status);
        assert_eq!(event_category("#c# x"), EventCategory::Config);
        assert_eq!(
            event_category("20260914-100043 702 //X"),
            EventCategory::Event
        );
    }

    #[test]
    fn native_diagnostic_rows_follow_captured_global_levels() {
        let native: serde_json::Value = serde_json::from_str(include_str!(
            "../../testdata/fixtures/native_cgate_event_catalogue.json"
        ))
        .unwrap();
        let warning = native["cases"]["8"]["early_event_rows"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|row| row.as_str().filter(|line| line.contains(" 938 ")))
            .unwrap();
        assert!(!EventMode::DEFAULT.delivers_line_with_default(warning, 7));
        assert!(EventMode::DEFAULT.delivers_line_with_default(warning, 8));
        let debug = native["cases"]["9"]["early_event_rows"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|row| row.as_str().filter(|line| line.contains(" 899 ")))
            .unwrap();
        assert!(!EventMode::DEFAULT.delivers_line_with_default(debug, 8));
        assert!(EventMode::DEFAULT.delivers_line_with_default(debug, 9));
    }

    #[test]
    fn tagged_roundtrip() {
        let cmd = parse_command("[42] PROJECT LIST").unwrap();
        assert_eq!(cmd.tag, "42");
        let resp = ok(&cmd.tag, vec!["TEST".to_string()], "200 OK");
        let wire = format_response(&resp);
        assert!(wire.contains("[42] 200 TEST-") || wire.contains("[42] 200-TEST"));
        assert!(wire.contains("[42] 200 OK"));
    }

    #[test]
    fn rejects_missing_tag() {
        assert!(parse_command("PROJECT LIST").is_err());
    }

    #[test]
    fn project_lifecycle() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(s.handle("[2] PROJECT LIST").status, 123);
        assert_eq!(s.handle("[3] PROJECT USE TEST").status, 200);
        assert_eq!(s.handle("[4] PROJECT SAVE").status, 200);
        // Networks come from the database layer; OPEN of a missing one is 404.
        assert_eq!(s.handle("[5] NET OPEN //TEST/254").status, 404);
        assert_eq!(
            s.handle("[6] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(s.handle("[7] NET OPEN //TEST/254").status, 200);
        assert_eq!(s.handle("[8] NET STATE //TEST/254").status, 200);
        assert_eq!(s.handle("[9] NET SYNC //TEST/254").status, 200);
        assert_eq!(s.handle("[10] NET CLOSE //TEST/254").status, 200);
        assert_eq!(s.handle("[11] PROJECT DELETE TEST").status, 200);
    }

    #[test]
    fn programming_denied_by_default() {
        let mut s = Server::new(AccessLevel::Program);
        let r = s.handle("[1] PP LOCK //TEST/254");
        assert_eq!(r.status, status::ACCESS_DENIED);
    }

    #[test]
    fn programming_allowed_with_rights() {
        let mut s = Server::new(AccessLevel::Program).with_programming(true);
        let r = s.handle("[1] PP LOCK mylock //TEST/254");
        assert_eq!(r.status, status::OK);
    }

    #[test]
    fn named_scene_fails_401() {
        let mut s = Server::new(AccessLevel::Program);
        let r = s.handle("[1] SCENE TRIGGER 1");
        assert_eq!(r.status, status::UNAUTHORIZED);
    }

    #[test]
    fn events_do_not_complete_commands() {
        assert!(is_event_line("#e# net 254 open"));
        assert!(is_event_line("#e#"));
        assert!(is_event_line("#s# sync done"));
        assert!(is_event_line("#c# clock tick"));
        assert!(!is_event_line("#e#x"));
        assert!(!is_event_line("[1] 200 OK"));
        assert!(is_event_line("20240101-120000 800 net sync ok"));
        assert!(is_event_line("20240101-120000.123 712 hello"));
        assert!(!is_event_line("20240101-120000.12 800 short millis"));
        assert!(!is_event_line("20240101-120000 600 out of range"));
        assert!(!is_event_line("20240101-120000 800missing space"));
    }

    #[test]
    fn tagless_line_gets_untagged_reply() {
        let mut s = Server::new(AccessLevel::Program);
        let r = s.handle("PROJECT LIST");
        assert_eq!(r.status, status::BAD_REQUEST);
        let wire = format_response(&r);
        assert!(!wire.contains('['));
        assert!(wire.starts_with("400 "));
    }

    #[test]
    fn database_safe_names_keep_the_complete_tail_and_issued_identity() {
        let mut server = Server::new(AccessLevel::Program);
        assert_eq!(server.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            server
                .handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        for (command, expected_name) in [
            (
                "DBADDSAFE //TEST/254 Application 202 Trigger Control",
                "Trigger Control",
            ),
            (
                "DBADDSAFE //TEST/254/202 Group 42 Trigger Group 42",
                "Trigger Group 42",
            ),
            (
                "DBADDSAFE //TEST/254/202/42 Level 8 Action Selector Ω",
                "Action Selector Ω",
            ),
        ] {
            let added = server.handle(&format!("[3] {command}"));
            assert_eq!(added.status, 301, "{command}: {}", added.final_text);
            let oid = added.final_text.strip_prefix("301 OID=").unwrap();
            let name = server.handle(&format!("[4] DBGET !{oid}/TagName"));
            assert_eq!(name.status, 342, "{}", name.final_text);
            assert_eq!(
                name.final_text.split_once('=').map(|(_, value)| value),
                Some(expected_name)
            );
        }
        assert_eq!(
            server
                .handle("[5] DBADDSAFE //TEST/254/202/42 Level 9 bad#name")
                .status,
            400
        );
        assert_eq!(
            server
                .handle("[6] DBADDSAFE //TEST/254/202/42 Level 9")
                .status,
            400
        );
    }

    #[test]
    fn database_and_observation_commands() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        // Unit lifecycle through the native SAFE verbs.
        assert_eq!(
            s.handle("[3] DBADDSAFE //TEST/254 Unit 20 Lounge").status,
            301
        );
        assert_eq!(
            s.handle("[4] DBADDSAFE //TEST/254 Unit 20 Lounge").status,
            409
        );
        assert_eq!(
            s.handle("[5] DBSETSAFE //TEST/254/p/20/UnitName LOUNGE")
                .status,
            200
        );
        // UnitName is a database/programming field, not a native SHOW/GET
        // property.  Read it through DBGET; native GET rejects the alias.
        let unsupported = s.handle("[6] GET //TEST/254/p/20 UnitName");
        assert_eq!(unsupported.status, 402);
        let g = s.handle("[6b] DBGET //TEST/254/p/20/UnitName");
        assert_eq!(g.status, 200);
        assert!(g.lines.iter().any(|line| line.ends_with("UnitName=LOUNGE")));
        // Level creation answers 301 + OID; the OID resolves with 342.
        let add = s.handle("[7] DBADDSAFE //TEST/254/56 Level 1 Evening");
        assert_eq!(add.status, 301);
        let oid = add.final_text.rsplit('=').next().unwrap().to_string();
        let resolve = s.handle(&format!("[8] DBGET !{oid}/OID"));
        assert_eq!(resolve.status, 342);
        assert!(resolve.final_text.ends_with(&oid));
        // Observation commands over the known network.
        assert_eq!(s.handle("[9] NET LIST_ALL").status, 135);
        assert_eq!(s.handle("[10] NET LIST TEST").status, 131);
        assert_eq!(s.handle("[11] NET OPEN //TEST/254").status, 200);
        let st = s.handle("[12] GET //TEST/254 state");
        assert_eq!(st.status, 300);
        assert!(st.final_text.contains("state=open"));
        let tgt = s.handle("[13] GET //TEST/254 TargetInterfaceState");
        assert_eq!(tgt.status, 300);
        assert!(tgt.final_text.contains("TargetInterfaceState=running"));
        assert_eq!(s.handle("[14] NET SYNC //TEST/254 fast 3").status, 200);
        // The captured NetSync progress family (issue #166): the owned runs
        // stream the exact fragments and finish on `200 OK.`.
        let sync = s.handle("[14b] NET SYNC //TEST/254 fast");
        assert_eq!(sync.status, 200);
        let sync_rows: Vec<&String> = sync.lines.iter().collect();
        assert!(sync_rows
            .iter()
            .any(|row| row.starts_with("120-Net Sync: started at ")));
        assert!(sync_rows
            .iter()
            .any(|row| row.contains("Unit error count: ")));
        assert!(sync_rows.iter().any(|row| row.contains("Unit errors at: ")));
        assert!(sync_rows.iter().any(|row| row.contains("Units at: 20")));
        assert_eq!(sync.final_text, "200 OK.");
        // The service stages SYNCNEW through this model, so the staged scan
        // stays 200; only the modeled-address abort answers the recorded
        // `Unit already in model` row here (the remaining recorded finishes
        // belong to the PCI-backed service surface).
        assert_eq!(s.handle("[15] NET SYNCNEW //TEST/254").status, 200);
        assert_eq!(
            s.handle("[15c] NET SYNCNEW //TEST/254 20").final_text,
            "408 Operation failed: Unit already in model"
        );
        assert_eq!(s.handle("[15d] NET SYNCNEW //TEST/254 21").status, 200);
        let pingu = s.handle("[16] NET PINGU //TEST/254");
        assert_eq!(pingu.status, 200);
        assert!(pingu.lines.iter().any(|l| l == "302-Units=20"));
        assert_eq!(pingu.final_text, "200 OK.");
        let check = s.handle("[17] NET CHECKUNIT //TEST/254 20");
        assert_eq!(check.status, 200);
        // Toolkit's recovered NetTextFamily fragment is the lowercase row.
        assert_eq!(check.final_text, "200 ok");
        assert_eq!(
            s.handle("[18] NET UNRAVELUNIT //TEST/254 20 matchdb")
                .status,
            200
        );
        let clocks = s.handle("[19] NET CLOCKS //TEST/254 2");
        assert_eq!(clocks.status, 200);
        assert_eq!(clocks.final_text, "200 OK");
        assert_eq!(
            clocks.lines,
            [
                "120-address=20 output_units=1 clocks_enabled=0 clocks_active=0 burdens_enabled=0"
                    .to_string()
            ]
        );
        assert_eq!(s.handle("[20] NET CLOCKS //TEST/254 R").status, 200);
        assert_eq!(s.handle("[21] TREEXML //TEST/254").status, 344);
        let calc = s.handle("[22] CALCULATOR TEST //TEST/254");
        assert_eq!(calc.status, 408);
        assert!(calc.final_text.contains("No unit catalog available"));
        assert_eq!(s.handle("[23] DBVALIDATE //TEST/254/p/20").status, 233);
        assert_eq!(
            s.handle("[24] DBCOPYSAFE //TEST/254/p/20 //TEST/254 21 Hall")
                .status,
            200
        );
        assert_eq!(s.handle("[25] DBRENAMENETSAFE 254 253").status, 200);
        assert_eq!(s.handle("[26] NET RENAME //TEST/253 252").status, 200);
        assert_eq!(
            s.handle("[27] NET SET_PROJECT_IDENTIFY //TEST/252 TEST")
                .status,
            200
        );
        assert_eq!(s.handle("[28] DBDELETE //TEST/252/p/20").status, 200);
        assert_eq!(s.handle("[29] DBDELETE //TEST/252/p/20").status, 404);
        // 347 XML snippet for DBGETXML; write-then-read via DBSETXML.
        let xml = s.handle("[30] DBGETXML //TEST/252/p/21");
        assert_eq!(xml.status, 200);
        assert!(xml.lines.iter().any(|l| l.starts_with("347-")));
        assert_eq!(
            s.handle("[31] DBADDSAFE //TEST/252 Unit 30 Study").status,
            301
        );
        // Boundary-checked delete: removing p/3 must not touch p/30.
        assert_eq!(s.handle("[32] DBDELETE //TEST/252/p/3").status, 404);
        let star = s.handle("[33] GET //TEST/252/p/30 *");
        assert_eq!(star.status, 300);
        assert!(!star
            .lines
            .iter()
            .chain(std::iter::once(&star.final_text))
            .any(|l| l.contains("UnitName=")));
        let study = s.handle("[33b] DBGET //TEST/252/p/30/UnitName");
        assert!(study
            .lines
            .iter()
            .any(|line| line.ends_with("UnitName=Study")));
        // Exact native validation + clear + scalar-move shapes.
        let valid = s.handle("[34] DBVALIDATE //TEST/252/p/30");
        assert_eq!(valid.status, 233);
        assert!(valid
            .lines
            .iter()
            .chain(std::iter::once(&valid.final_text))
            .all(|l| l.starts_with("233-") || l.starts_with("233 ")));
        let clear = s.handle("[35] LABEL CLEAREDLT //TEST/252/p/30");
        assert_eq!(clear.status, 200);
        assert!(clear.lines.is_empty() && clear.final_text == "200 OK.");
        let moved = s.handle("[36] SET //TEST/252/p/30 Address 31");
        assert_eq!(moved.status, 200);
        assert!(moved.lines.is_empty() && moved.final_text == "200 OK: //TEST/252/p/31");
        // The move is physical-only: the database object stays readable at
        // its old path while the newly observed physical object is readable
        // at the destination.
        assert_eq!(s.handle("[37] DBGET //TEST/252/p/30/UnitName").status, 200);
        assert_eq!(s.handle("[37b] GET //TEST/252/p/30 State").status, 300);
        let moved_read = s.handle("[37c] GET //TEST/252/p/31 State");
        assert_eq!(moved_read.status, 300);
        let oid_add = s.handle("[38] DBADDSAFE //TEST/252/56 Level 1 Evening");
        let oid = oid_add.final_text.rsplit('=').next().unwrap().to_string();
        let oid_get = s.handle(&format!("[39] DBGET !{oid}/OID"));
        assert_eq!(oid_get.status, 342);
        assert!(oid_get.lines.is_empty());
        assert_eq!(oid_get.final_text, format!("342 !{oid}/OID={oid}"));
        // Deleting retires the identity: the OID stops resolving.
        assert_eq!(s.handle(&format!("[40] DBDELETE !{oid}")).status, 200);
        assert_eq!(s.handle(&format!("[41] DBGET !{oid}/OID")).status, 401);
        // Unknown native object properties are 402; Type writes land in both
        // layers' struct twins (unit 40 is fresh below).
        assert_eq!(
            s.handle("[42] DBADDSAFE //TEST/252 Unit 40 Aux").status,
            301
        );
        assert_eq!(s.handle("[43] GET //TEST/252/p/40 NoSuchField").status, 402);
        assert_eq!(
            s.handle("[44] DBSETSAFE //TEST/252/p/40/Type KEYE1X")
                .status,
            200
        );
        let aliased = s.handle("[45] GET //TEST/252/p/40 Type");
        assert!(aliased.final_text.contains("Type=KEYE1X"));
    }

    #[test]
    fn lighting_levels_round_trip() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        // Lighting to a missing network is 404, not an invented success.
        assert_eq!(s.handle("[2] LIGHTING ON //TEST/254/56/1").status, 404);
        assert_eq!(
            s.handle("[3] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        // Native C-Gate rejects an unknown group until the group is created
        // by a database entry or first observed through a lighting command.
        let fresh = s.handle("[4] GET //TEST/254/56/1 level");
        assert_eq!(fresh.status, 401);
        assert_eq!(s.handle("[5] LIGHTING ON //TEST/254/56/1").status, 200);
        let on = s.handle("[6] GET //TEST/254/56/1 level");
        assert!(on.final_text.ends_with(": level=255"));
        assert_eq!(
            s.handle("[7] LIGHTING RAMP //TEST/254/56/1 128 20").status,
            200
        );
        let ramped = s.handle("[8] GET //TEST/254/56/1 level");
        assert!(ramped.final_text.ends_with(": level=128"));
        // STOP holds the current level; OFF clears it.
        assert_eq!(s.handle("[9] LIGHTING STOP //TEST/254/56/1").status, 200);
        let held = s.handle("[10] GET //TEST/254/56/1 level");
        assert!(held.final_text.ends_with(": level=128"));
        assert_eq!(s.handle("[11] LIGHTING OFF //TEST/254/56/1").status, 200);
        let off = s.handle("[12] GET //TEST/254/56/1 level");
        assert!(off.final_text.ends_with(": level=0"));
        // Groups are independent across applications.
        assert_eq!(
            s.handle("[13] LIGHTING RAMP //TEST/254/57/1 64 0").status,
            200
        );
        let other = s.handle("[14] GET //TEST/254/57/1 level");
        assert!(other.final_text.ends_with(": level=64"));
        let first = s.handle("[15] GET //TEST/254/56/1 level");
        assert!(first.final_text.ends_with(": level=0"));
        // The application object is valid, but has no `level` property.
        assert_eq!(s.handle("[16] LIGHTING ON //TEST/254/56").status, 400);
        assert_eq!(s.handle("[17] GET //TEST/254/56 level").status, 402);
        // The local STOP extension remains a side-effect-free no-op: it does
        // not manufacture a group object that native GET could resolve.
        assert_eq!(s.handle("[18] LIGHTING STOP //TEST/254/56/7").status, 200);
        let held_empty = s.handle("[19] GET //TEST/254/56/7 level");
        assert_eq!(held_empty.status, 401);
    }

    #[test]
    fn pp_session_lifecycle() {
        let mut s = Server::new(AccessLevel::Program).with_programming(true);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(
            s.handle("[3] DBADDSAFE //TEST/254 Unit 20 Lounge").status,
            301
        );
        assert_eq!(
            s.handle("[4] DBSETSAFE //TEST/254/p/20/UnitType KEY1")
                .status,
            200
        );
        assert_eq!(
            s.handle("[5] DBSETSAFE //TEST/254/p/20/FirmwareVersion 1.2.67")
                .status,
            200
        );
        assert_eq!(
            s.handle("[5b] DBSETSAFE //TEST/254/p/20/UnitName Lounge")
                .status,
            200
        );
        // Lock/start/session verbs.
        assert_eq!(s.handle("[6] PP LOCK L1 //TEST/254").status, 200);
        // Native probe shape: a refused programming lock replies 425
        // (native_cgate_programming_authorization_probe.json).
        assert_eq!(s.handle("[7] PP LOCK L1 //TEST/254").status, 425);
        assert_eq!(s.handle("[8] PP START S1 L1").status, 200);
        assert_eq!(s.handle("[9] PP START S1 L1").status, 409);
        // NEW keeps identity out of the parameter namespace (native
        // `PP GET *` carries no identity rows; export reads the struct).
        assert_eq!(s.handle("[10] PP NEW S1 KEY1 1.2.67").status, 200);
        let empty = s.handle("[10b] PP GET S1 *");
        assert_eq!(empty.status, 315);
        assert_eq!(empty.final_text, "315 ");
        assert_eq!(s.handle("[11] PP GET S1 UnitType").status, 460);
        // SET then read back the full table, including an mK-escaped
        // space end to end over the wire shapes.
        assert_eq!(s.handle("[12] PP SET S1 UnitName LOUNGE").status, 200);
        assert_eq!(
            s.handle("[12b] PP SET S1 Note \"Hello\\ World\"").status,
            200
        );
        assert_eq!(
            s.sessions["S1"].dirty,
            HashSet::from(["Note".to_string(), "UnitName".to_string()])
        );
        let all = s.handle("[13] PP GET S1 *");
        assert_eq!(all.status, 315);
        assert_eq!(all.final_text, "315 UnitName=LOUNGE");
        assert!(all.lines.iter().any(|l| l == "315-Note=Hello World"));
        // INFO envelope carries a parseable 347 schema row.
        let info = s.handle("[14] PP INFO S1 *");
        assert_eq!(info.status, 344);
        assert!(info.lines.iter().any(|l| l.starts_with("347-<Parameters>")));
        // SAVE persists staged values to the database record (physical
        // transfer is a separate unverified step, so read back via DBGET).
        assert_eq!(s.handle("[15] PP SAVE S1 /db//TEST/254/p/20").status, 200);
        assert!(s.sessions["S1"].dirty.is_empty());
        let back = s.handle("[16] DBGET //TEST/254/p/20/UnitName");
        // A colliding PP name does not replace scalar database identity.
        assert!(back.lines.iter().any(|l| l.ends_with("UnitName=Lounge")));
        let xml = s.handle("[16b] DBGETXML //TEST/254/p/20");
        assert!(xml
            .lines
            .iter()
            .any(|line| line.contains("<PP Name=\"UnitName\" Value=\"LOUNGE\"/>")));
        // LOAD seeds parameters but not identity rows; the struct
        // carries identity (see export_parameters).
        assert_eq!(s.handle("[17] PP START S2 L1").status, 200);
        assert_eq!(s.handle("[18] PP LOAD S2 /db//TEST/254/p/20").status, 200);
        assert!(s.sessions["S2"].dirty.is_empty());
        assert_eq!(s.handle("[19] PP GET S2 FirmwareVersion").status, 460);
        let reloaded = s.handle("[19b] PP GET S2 UnitName");
        assert_eq!(reloaded.final_text, "315 UnitName=LOUNGE");
        // QUICKGET reads database fields without a session.
        let quick = s.handle("[20] PP QUICKGET //TEST/254/p/20 UnitName");
        assert_eq!(quick.final_text, "315 UnitName=LOUNGE");
        // Lock inventory and teardown.
        let locks = s.handle("[21] PP LIST_LOCK");
        assert_eq!(locks.final_text, "121 name=L1 address=//TEST/254");
        assert_eq!(s.handle("[22] PP END S1").status, 200);
        assert_eq!(s.handle("[23] PP END S2").status, 200);
        assert_eq!(s.handle("[24] PP UNLOCK L1").status, 200);
        // Native probe shape: unlocking an absent lock replies 426.
        assert_eq!(s.handle("[25] PP UNLOCK L1").status, 426);
        // Starts require a held lock; saves require database destinations.
        assert_eq!(s.handle("[26] PP START S3 L1").status, 408);
        assert_eq!(
            s.handle("[26b] PP START S3 L1").final_text,
            "408 Operation failed: Unable to create programming session"
        );
        assert_eq!(s.handle("[27] PP LOCK L2 //TEST/254").status, 200);
        assert_eq!(s.handle("[28] PP START S3 L2").status, 200);
        assert_eq!(s.handle("[29] PP NEW S3 KEY1 1.2.67").status, 200);
        assert_eq!(s.handle("[30] PP SAVE S3 //TEST/254/p/20").status, 400);
        assert_eq!(s.handle("[31] PP SAVE_TO_SOURCE S3").status, 408);
    }

    #[test]
    fn event_modes_mirror_native_validation() {
        assert!(valid_event_mode("ON"));
        assert!(valid_event_mode("on"));
        assert!(valid_event_mode("OFF"));
        assert!(valid_event_mode("e8s1c1"));
        assert!(valid_event_mode("e+s0c1"));
        assert!(valid_event_mode("e8s2c9"));
        assert!(valid_event_mode("E8S1C1"));
        assert!(valid_event_mode("e8s1c20"));
        assert!(valid_event_mode("e8s1c"));
        assert!(!valid_event_mode("e10s1c1"));
        assert!(!valid_event_mode("e8sAc0"));
        assert!(!valid_event_mode(""));
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] EVENT e8s1c1").status, 200);
        assert_eq!(s.handle("[2] EVENT bogus").status, 408);
        assert_eq!(s.handle("[3] EVENT OFF").status, 200);
        assert_eq!(s.handle("[4] EVENT ON trailing").status, 200);
        assert_eq!(s.handle("[5] EXIT trailing").status, 204);
        // Subscription needs no programming rights, any role but Config.
        let mut m = Server::new(AccessLevel::Monitor);
        assert_eq!(m.handle("[1] EVENT e8s1c1").status, 200);
    }

    #[test]
    fn getstate_snapshots_network() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(s.handle("[3] GETSTATE //TEST/254").status, 200);
        let snap = s.handle("[4] GETSTATE //TEST/254");
        assert!(snap.lines.iter().any(|l| l == "state=closed"));
        assert_eq!(s.handle("[5] NET OPEN //TEST/254").status, 200);
        assert_eq!(s.handle("[6] LIGHTING ON //TEST/254/56/1").status, 200);
        let snap = s.handle("[7] GETSTATE //TEST/254");
        assert!(snap.lines.iter().any(|l| l == "state=open"));
        assert!(snap.lines.iter().any(|l| l == "level=56/1=255"));
        assert_eq!(s.handle("[8] GETSTATE //TEST/253").status, 404);
    }

    #[test]
    fn project_verbs_repositories_and_export() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(s.handle("[2] PROJECT DIR").status, 123);
        assert_eq!(s.handle("[3] PROJECT LOAD TEST").status, 200);
        assert_eq!(s.handle("[4] PROJECT LOAD NOPE").status, 404);
        // Manual 4.5.162 permits the current project to be implicit.
        assert_eq!(s.handle("[4b] PROJECT LOAD").status, 200);
        // State exists before the rename so key migration is exercised.
        assert_eq!(
            s.handle("[4b] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(
            s.handle("[4c] DBADDSAFE //TEST/254 Unit 20 Lounge").status,
            301
        );
        assert_eq!(
            s.handle("[4d] DBSETSAFE //TEST/254/p/20/UnitName LOUNGE")
                .status,
            200
        );
        assert_eq!(s.handle("[5] PROJECT RENAME TEST TEST2").status, 200);
        assert_eq!(s.handle("[6] PROJECT USE TEST").status, 404);
        assert_eq!(s.handle("[7] PROJECT USE TEST2").status, 200);
        // Database keys followed the project: new-path reads hit.
        let moved = s.handle("[7b] DBGET //TEST2/254/p/20/UnitName");
        assert_eq!(moved.status, 200);
        assert!(moved
            .lines
            .iter()
            .any(|line| line.ends_with("UnitName=LOUNGE")));
        let level = s.handle("[7b1] DBADDSAFE //TEST2/254/56/1 Level 7 Seven");
        let level_oid = level
            .final_text
            .strip_prefix("301 OID=")
            .expect("level OID")
            .to_string();
        assert_eq!(
            s.handle(&format!("[7b2] DBSETSAFE !{level_oid}/Value 77"))
                .status,
            200
        );
        // ... and a copy duplicates them while the source keeps working.
        let copied = s.handle("[7c] PROJECT COPY TEST2 TEST3");
        assert_eq!(copied.final_text, "200 OK.");
        assert_eq!(s.handle("[7d] PROJECT USE TEST3").status, 200);
        let cloned = s.handle("[7e] DBGET //TEST3/254/p/20/UnitName");
        assert_eq!(cloned.status, 200);
        assert!(cloned
            .lines
            .iter()
            .any(|line| line.ends_with("UnitName=LOUNGE")));
        // Fresh native C-Gate 3.4 evidence shows repository copies retain
        // OIDs. Selected-project context disambiguates duplicate level OIDs.
        let xml_new = s.handle("[7e1] DBGETXML //TEST3/254");
        assert_eq!(s.handle("[7e2] PROJECT USE TEST2").status, 200);
        let xml_old = s.handle("[7e3] DBGETXML //TEST2/254");
        let oids_of = |r: &Response| {
            r.lines
                .iter()
                .filter_map(|l| {
                    let (_, rest) = l.split_once("<OID>")?;
                    rest.split_once("</OID>").map(|(id, _)| id.to_string())
                })
                .collect::<Vec<_>>()
        };
        let (old_ids, new_ids) = (oids_of(&xml_old), oids_of(&xml_new));
        assert_eq!(old_ids.len(), 1);
        assert_eq!(new_ids.len(), 1);
        assert_eq!(old_ids, new_ids);
        let copied_levels: Vec<_> = s
            .db_levels
            .values()
            .filter(|level| level.oid == level_oid)
            .collect();
        assert_eq!(copied_levels.len(), 2);
        assert!(copied_levels
            .iter()
            .any(|level| level.parent.starts_with("//TEST2/")));
        assert!(copied_levels
            .iter()
            .any(|level| level.parent.starts_with("//TEST3/")));
        let selected_level = s.handle(&format!("[7e4] DBGET !{level_oid}/Value"));
        assert_eq!(
            selected_level.final_text,
            format!("342 !{level_oid}/Value=77")
        );
        assert_eq!(s.handle("[7f] PROJECT USE TEST2").status, 200);
        // The old project name is gone entirely (selection error, not a
        // stale hit); the copy below proves duplication while the source
        // keeps serving from its migrated keys.
        assert_eq!(s.handle("[7g] DBGET //TEST/254/p/20/UnitName").status, 404);
        assert_eq!(
            s.handle("[7h] DBSETSAFE //TEST3/254/p/20/UnitName CHANGED")
                .status,
            200
        );
        let source = s.handle("[7i] DBGET //TEST2/254/p/20/UnitName");
        assert!(source
            .lines
            .iter()
            .any(|line| line.ends_with("UnitName=LOUNGE")));
        // Process-local project archives round-trip under a new name.
        assert_eq!(s.handle("[8] PROJECT ARCHIVE TEST2 /tmp/x.zip").status, 200);
        assert_eq!(s.handle("[9] PROJECT RESTORE TEST4 /tmp/x.zip").status, 200);
        assert_eq!(s.handle("[9b] PROJECT USE TEST4").status, 200);
        assert_eq!(s.handle("[9c] DBGET //TEST4/254/p/20/UnitName").status, 200);
        assert_eq!(s.handle("[9d] PROJECT USE TEST2").status, 200);
        // The mock models no server repositories: exact empty 124 reply.
        let repos = s.handle("[10] REPOSITORY LIST");
        assert_eq!(repos.status, 124);
        assert!(repos.lines.is_empty());
        assert_eq!(repos.final_text, "124 no repositories found");
        // CGL EXPORT carries the native 344 envelope (network 254 was
        // created during the rename setup above).
        let export = s.handle("[12] CGL EXPORT TEST2 * *");
        assert_eq!(export.status, 344);
        assert!(export.lines[0].starts_with("343-"));
        assert!(export.lines.iter().any(|l| l.starts_with("347-")));
        assert!(export
            .final_text
            .starts_with("344 End CGL snippet [numberOfExportedObjects:"));
        // Pinned network runtime snapshot for physical guards.
        let runtime = s.handle("[13] GET //TEST2/254 *");
        assert_eq!(runtime.status, 300);
        let rows: Vec<&str> = runtime
            .lines
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(runtime.final_text.as_str()))
            .collect();
        for expected in [
            "InterfaceState=closed",
            "TargetInterfaceState=closed",
            "SyncState=idle",
            "AutoUnravel=no",
            "AutoUpdate=no",
            "Retries=2",
            "NetworkType=Wired",
            "Name=254",
            "Type=Cni",
            "InterfaceAddress=127.0.0.1:10001",
        ] {
            assert!(rows.iter().any(|l| l.contains(expected)), "{expected}");
        }
        assert_eq!(runtime.lines.len() + 1, 40);
    }

    #[test]
    fn project_copy_delete_preserve_native_identities_and_clean_only_the_target() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW SOURCE").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(
            s.handle("[3] DBADDSAFE //SOURCE/254 Unit 20 Original")
                .status,
            301
        );
        assert_eq!(
            s.handle("[4] DBSETSAFE //SOURCE/254/p/20/UnitName Unrelated")
                .status,
            200
        );
        let level = s.handle("[5] DBADDSAFE //SOURCE/254/56/1 Level 7 Seven");
        let oid = level
            .final_text
            .strip_prefix("301 OID=")
            .expect("level OID")
            .to_string();
        assert_eq!(
            s.handle(&format!("[6] DBSETSAFE !{oid}/Value 77")).status,
            200
        );
        let source_unit_oid = s.projects["SOURCE"].networks[&254].units[&20].oid.clone();
        let source_network_oid = s.projects["SOURCE"].networks[&254].oid.clone();
        assert!(s.known_oids.contains(&source_network_oid));

        let copied = s.handle("[7] PROJECT COPY SOURCE COPY");
        assert_eq!(copied.final_text, "200 OK.");
        assert_eq!(s.current.as_deref(), Some("SOURCE"));
        assert_eq!(
            s.projects["COPY"].networks[&254].units[&20].oid,
            source_unit_oid
        );
        assert_eq!(s.projects["COPY"].networks[&254].oid, source_network_oid);
        assert_eq!(
            s.db_levels
                .values()
                .filter(|level| level.oid == oid)
                .count(),
            2
        );
        assert_eq!(s.handle("[8] PROJECT USE COPY").status, 200);
        assert_eq!(
            s.handle("[9] DBSETSAFE //COPY/254/p/20/UnitName Changed")
                .status,
            200
        );
        assert_eq!(
            s.projects["SOURCE"].networks[&254].units[&20].fields["UnitName"],
            "Unrelated"
        );

        // Renaming one copy and then reusing its old destination must not
        // collide with the first copy's internally disambiguated level key.
        assert_eq!(s.handle("[9a] PROJECT RENAME COPY MOVED").status, 200);
        assert_eq!(s.handle("[9b] PROJECT COPY SOURCE COPY").status, 200);
        assert_eq!(
            s.db_levels
                .values()
                .filter(|level| level.oid == oid)
                .count(),
            3
        );
        assert_eq!(s.handle("[9c] PROJECT USE COPY").status, 200);

        let deleted = s.handle("[10] PROJECT DELETE COPY");
        assert_eq!(deleted.final_text, "200 OK.");
        assert_eq!(s.current, None);
        assert!(!s.projects.contains_key("COPY"));
        assert!(s.projects.contains_key("MOVED"));
        assert!(s.db_fields.keys().all(|key| !key.starts_with("//COPY/")));
        assert!(s
            .db_levels
            .values()
            .all(|level| !level.parent.starts_with("//COPY/")));
        assert!(s.known_oids.contains(&oid));
        assert_eq!(
            s.db_levels
                .values()
                .filter(|level| level.oid == oid)
                .count(),
            2
        );
        assert_eq!(s.handle("[11] PROJECT USE SOURCE").status, 200);
        assert_eq!(
            s.handle(&format!("[11a] DBGET !{source_network_oid}/OID"))
                .final_text,
            format!("342 !{source_network_oid}/OID={source_network_oid}")
        );
        assert_eq!(
            s.handle(&format!("[12] DBGET !{oid}/Value")).final_text,
            format!("342 !{oid}/Value=77")
        );

        for command in ["[13] PROJECT COPY", "[14] PROJECT DELETE"] {
            assert_eq!(s.handle(command).final_text, "400 Syntax Error.");
        }
        for command in [
            "[15] PROJECT COPY MISSING OTHER",
            "[16] PROJECT COPY SOURCE SOURCE",
            "[17] PROJECT COPY SOURCE bad/name",
            "[18] PROJECT COPY SOURCE NINECHARS",
        ] {
            assert_eq!(s.handle(command).status, 408, "{command}");
        }
        assert_eq!(
            s.handle("[19] PROJECT DELETE MISSING").final_text,
            "408 Operation failed: Unable to delete file"
        );
    }

    #[test]
    fn netvar_tagname_imported_parent_oid_keeps_scalar_and_xml_agreed() {
        let mut server = Server::new(AccessLevel::Program);
        let parent = "00000000-0000-4000-8000-000000000012";
        let child = "00000000-0000-4000-8000-000000000007";
        let document = concat!(
            "<Application><OID>00000000-0000-4000-8000-000000000203</OID>",
            "<TagName>Variables</TagName><Address>203</Address>",
            "<NetVar><OID>00000000-0000-4000-8000-000000000012</OID>",
            "<TagName>Old</TagName><Address>12</Address>",
            "<Level Value=\"13\"><OID>00000000-0000-4000-8000-000000000007</OID>",
            "<TagName>Child</TagName><Address>7</Address></Level>",
            "</NetVar></Application>"
        );
        // Restore a complete synthetic native XML envelope, matching the
        // scalar and XML routing of an imported pending NetVar parent.
        let document = format!(
            "<Installation><DBVersion>2.3</DBVersion><Project>\
             <TagName>NETVAR</TagName><Address>NETVAR</Address><Network>\
             <OID>00000000-0000-4000-8000-000000000011</OID>\
             <Address>11</Address><TagName>Local</TagName><NetworkNumber>11</NetworkNumber>\
             <Interface><OID>00000000-0000-4000-8000-000000000111</OID>\
             <InterfaceType>Cni</InterfaceType><InterfaceAddress>127.0.0.1:1</InterfaceAddress>\
             </Interface>{document}</Network></Project></Installation>"
        );
        let archive = "Projects/archived/netvar-import.xml";
        crate::file::create_parent_directories(&mut server, archive).unwrap();
        crate::file::write_bytes(&mut server, archive, document.into_bytes()).unwrap();
        server.native_project_archives = true;
        assert_eq!(
            server
                .handle("[1] PROJECT RESTORE NETVAR netvar-import.xml")
                .status,
            200
        );
        assert_eq!(server.handle("[1] PROJECT USE NETVAR").status, 200);
        assert!(server.level(parent).unwrap().netvar);
        assert_eq!(
            server.pending_object("NETVAR", parent).unwrap().element,
            "NetVar"
        );
        assert_eq!(server.handle("[1] PROJECT COPY NETVAR COPY").status, 200);
        assert_eq!(
            server
                .handle(&format!("[1] DBSETSAFE !{parent}/TagName New"))
                .status,
            200
        );
        for path in [format!("!{parent}"), "//NETVAR/11/203/12".to_string()] {
            assert_eq!(
                server
                    .handle(&format!("[1] DBGET {path}/TagName"))
                    .final_text,
                format!("342 {path}/TagName=New")
            );
        }
        for path in [format!("!{parent}"), "//NETVAR/11".to_string()] {
            let response = server.handle(&format!("[1] DBGETXML {path}"));
            assert_eq!(response.status, 200);
            let xml = response.lines[0].strip_prefix("347-").unwrap();
            let parsed = roxmltree::Document::parse(xml).unwrap();
            let variable = parsed
                .descendants()
                .find(|node| {
                    node.has_tag_name("NetVar")
                        && node
                            .children()
                            .any(|field| field.has_tag_name("OID") && field.text() == Some(parent))
                })
                .unwrap();
            assert!(variable
                .children()
                .any(|field| { field.has_tag_name("TagName") && field.text() == Some("New") }));
            assert!(variable
                .children()
                .any(|field| { field.has_tag_name("Address") && field.text() == Some("12") }));
        }
        assert_eq!(
            server
                .handle(&format!("[1] DBGET !{child}/TagName"))
                .final_text,
            format!("342 !{child}/TagName=Child")
        );
        assert_eq!(
            server
                .handle(&format!("[1] DBGET !{child}/Value"))
                .final_text,
            format!("342 !{child}/Value=13")
        );
        assert_eq!(
            server
                .handle(&format!("[1] DBSETSAFE !{child}/TagName ChildNew"))
                .status,
            200
        );
        assert_eq!(
            server
                .handle(&format!("[1] DBGET !{child}/TagName"))
                .final_text,
            format!("342 !{child}/TagName=ChildNew")
        );
        assert!(server
            .handle(&format!("[1] DBGETXML !{child}"))
            .lines
            .iter()
            .any(|line| line.contains("<TagName>ChildNew</TagName>")));
        assert_eq!(server.handle("[1] PROJECT USE COPY").status, 200);
        assert_eq!(
            server
                .handle(&format!("[1] DBGET !{parent}/TagName"))
                .final_text,
            format!("342 !{parent}/TagName=Old")
        );
    }

    #[test]
    fn netvar_tagname_fresh_safe_owner_still_updates_without_pending_mirror() {
        let mut server = Server::new(AccessLevel::Program);
        assert_eq!(server.handle("[1] PROJECT NEW FRESH").status, 200);
        assert_eq!(
            server
                .handle("[1] DBCREATENET 11 Local Cni 127.0.0.1:1")
                .status,
            301
        );
        assert_eq!(
            server
                .handle("[1] DBADDSAFE //FRESH/11 Application 203 Variables")
                .status,
            301
        );
        let created = server.handle("[1] DBADDSAFE //FRESH/11/203 NetVar 12 Old");
        let oid = created.final_text.strip_prefix("301 OID=").unwrap();
        assert!(server.level(oid).unwrap().netvar);
        assert!(server.pending_object("FRESH", oid).is_none());
        assert_eq!(
            server
                .handle(&format!("[1] DBSETSAFE !{oid}/TagName New"))
                .status,
            200
        );
        assert_eq!(server.level(oid).unwrap().tag, "New");
        assert!(server.pending_object("FRESH", oid).is_none());
        assert_eq!(
            server
                .handle(&format!("[1] DBGET !{oid}/TagName"))
                .final_text,
            format!("342 !{oid}/TagName=New")
        );
    }

    #[test]
    fn copied_oids_require_a_matching_project_selection() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW SOURCE").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni loopback").status,
            301
        );
        let source_network_oid = s.projects["SOURCE"].networks[&254].oid.clone();
        let level = s.handle("[3] DBADDSAFE //SOURCE/254/56/1 Level 7 Seven");
        let oid = level
            .final_text
            .strip_prefix("301 OID=")
            .expect("level OID")
            .to_string();
        assert_eq!(
            s.handle(&format!("[4] DBSETSAFE !{oid}/Value 77")).status,
            200
        );
        assert_eq!(s.handle("[5] PROJECT COPY SOURCE COPY").status, 200);
        assert_eq!(s.handle("[6] PROJECT NEW OTHER").status, 200);
        assert_eq!(
            s.handle("[7] DBCREATENET 254 Local Cni loopback").status,
            301
        );

        for command in [
            format!("[8] DBGET !{oid}/OID"),
            format!("[9] DBGET !{oid}/Value"),
            format!("[10] DBGETXML !{oid}"),
            format!("[11] GET !{oid} OID"),
            format!("[12] DBSETSAFE !{oid}/Value 88"),
            format!("[13] DBSETSAFE !{oid}/TagName Foreign"),
            format!("[14] DBCOPYSAFE !{oid} //OTHER/254/56/2 8 Foreign"),
            format!("[15] DBDELETE !{oid}"),
            format!("[15a] DBGET !{source_network_oid}/OID"),
        ] {
            assert_eq!(s.handle(&command).status, 401, "{command}");
        }
        assert_eq!(
            s.db_levels
                .values()
                .filter(|level| level.oid == oid && level.value == Some(77))
                .count(),
            2
        );
        assert!(s.known_oids.contains(&oid));
        assert!(s.objects.contains(&format!("!{oid}")));

        assert_eq!(s.handle("[16] PROJECT CLOSE").status, 200);
        assert_eq!(s.handle(&format!("[17] DBGET !{oid}/Value")).status, 401);
        assert_eq!(s.handle("[18] PROJECT USE COPY").status, 200);
        assert_eq!(
            s.handle(&format!("[18a] DBGET !{source_network_oid}/OID"))
                .final_text,
            format!("342 !{source_network_oid}/OID={source_network_oid}")
        );
        assert_eq!(
            s.handle(&format!("[19] DBSETSAFE !{oid}/Value 88")).status,
            200
        );
        assert_eq!(s.handle("[20] PROJECT USE SOURCE").status, 200);
        assert_eq!(
            s.handle(&format!("[21] DBGET !{oid}/Value")).final_text,
            format!("342 !{oid}/Value=77")
        );
        assert_eq!(s.handle("[22] PROJECT USE COPY").status, 200);
        assert_eq!(
            s.handle(&format!("[23] DBGET !{oid}/Value")).final_text,
            format!("342 !{oid}/Value=88")
        );
    }

    #[test]
    fn mock_bus_del_stages_db_without_physical() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(s.handle("[3] DBADDSAFE //TEST/254 Unit 6 Hall").status, 301);
        // Dropping bus presence keeps the database object addressable while
        // physical inventory remains empty.
        assert_eq!(s.handle("[4] MOCK BUS-DEL //TEST/254 6").status, 200);
        assert_eq!(s.handle("[5] MOCK BUS-DEL //TEST/254 6").status, 404);
        let pingu = s.handle("[6] NET PINGU //TEST/254");
        assert_eq!(pingu.status, 200);
        assert!(pingu.lines.iter().any(|l| l == "302-Units="));
        assert_eq!(pingu.final_text, "200 OK.");
        assert_eq!(s.handle("[7] DBGET //TEST/254/p/6/UnitName").status, 200);
        assert_eq!(s.handle("[8] GET //TEST/254/p/6 UnitName").status, 402);
    }

    #[test]
    fn project_xml_composes_networks_without_selection_or_mutation() {
        let mut server = Server::new(AccessLevel::Program);
        for command in [
            "PROJECT NEW SNAP",
            "DBCREATENET 254 Later Cni 127.0.0.1:1",
            "DBADDSAFE //SNAP/254 Unit 4 Owned",
            "DBSETSAFE //SNAP/254/p/4/UnitName A&B",
            "DBCREATENET 1 First Cni 127.0.0.1:1",
            "DBADDSAFE //SNAP/1 Application 56 Lighting",
            "DBADDSAFE //SNAP/1/56 Group 7 Lamp",
            "PROJECT NEW OTHER",
        ] {
            assert_eq!(
                server.handle(&format!("[1] {command}")).status,
                if command.starts_with("DBADDSAFE ") || command.starts_with("DBCREATENET ") {
                    301
                } else {
                    200
                },
                "{command}"
            );
        }
        let before = server.projects.clone();
        let selected = server.current_project();
        let response = server.handle("[8] DBGETXML //SNAP");
        assert_eq!(response.status, 200);
        assert_eq!(server.current_project(), selected);
        assert_eq!(server.projects, before);
        let document = response.lines[0].strip_prefix("347-").unwrap();
        let parsed = roxmltree::Document::parse(document).unwrap();
        assert_eq!(parsed.root_element().tag_name().name(), "Installation");
        let project = parsed.root_element().first_element_child().unwrap();
        assert_eq!(project.tag_name().name(), "Project");
        for field in ["TagName", "Address"] {
            let scalar = project
                .children()
                .find(|node| node.has_tag_name(field))
                .unwrap();
            assert_eq!(scalar.text(), Some("SNAP"));
        }
        let networks = project
            .children()
            .filter(|n| n.has_tag_name("Network"))
            .collect::<Vec<_>>();
        assert_eq!(networks.len(), 2);
        // Original build 2001 exports these numeric Networks in creation order,
        // before materialization as well as after DB save and project reload.
        let order: serde_json::Value = serde_json::from_str(include_str!(
            "../../testdata/vectors/cgate_project_export_order.json"
        ))
        .unwrap();
        let actual = networks
            .iter()
            .map(|element| {
                let field = |name| {
                    element
                        .children()
                        .find(|child| child.has_tag_name(name))
                        .unwrap()
                        .text()
                        .unwrap()
                };
                serde_json::json!({
                    "address": field("Address"),
                    "tag_name": field("TagName"),
                    "network_number": field("NetworkNumber")
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(serde_json::json!(actual), order["expected_networks"]);
        for (element, expected) in networks
            .iter()
            .zip(order["expected_networks"].as_array().unwrap())
        {
            let address = expected["address"].as_str().unwrap().parse().unwrap();
            let direct = server.network_xml("", "SNAP", address);
            assert_eq!(
                &document[element.range()],
                direct.lines[0].strip_prefix("347-").unwrap()
            );
        }
        assert!(document.contains("<UnitName>A&amp;B</UnitName>"));
        server.set_current_project(None);
        assert_eq!(server.handle("[8] DBGETXML //SNAP").lines, response.lines);
        assert!(server.current_project().is_none());
        assert_eq!(server.projects, before);
        assert_eq!(server.handle("[9] DBGETXML //MISSING").status, 401);
        assert_eq!(server.handle("[10] DBGET //SNAP").status, 400);
    }

    #[test]
    fn project_xml_empty_snapshot_has_bounded_exact_wire_vector() {
        let vector: serde_json::Value = serde_json::from_str(include_str!(
            "../../testdata/vectors/cgate_project_snapshot.json"
        ))
        .unwrap();
        let mut server = Server::new(AccessLevel::Program);
        assert_eq!(server.handle("[1] PROJECT NEW EMPTY").status, 200);
        let response = server.handle(vector["request"].as_str().unwrap().trim());
        assert_eq!(
            format_native_dbgetxml_wire_response(&response).as_deref(),
            vector["response"].as_str()
        );
    }

    #[test]
    fn network_xml_reports_model_state() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(s.handle("[3] DBADDSAFE //TEST/254 Unit 4 Key").status, 301);
        assert_eq!(
            s.handle("[4] DBSETSAFE //TEST/254/p/4/UnitType KEYE1")
                .status,
            200
        );
        assert_eq!(
            s.handle("[4b] DBSETSAFE //TEST/254/p/4/FirmwareVersion 2.5.00")
                .status,
            200
        );
        assert_eq!(
            s.handle("[5] DBSETSAFE //TEST/254/p/4/SerialNumber 101136.1558")
                .status,
            200
        );
        let xml = s.handle("[6] DBGETXML //TEST/254");
        assert_eq!(xml.status, 200);
        let doc = xml
            .lines
            .iter()
            .find(|l| l.starts_with("347-"))
            .expect("347 snippet");
        for fragment in [
            "<Network>",
            "<Address>254</Address>",
            "<InterfaceType>Cni</InterfaceType>",
            "<InterfaceAddress>127.0.0.1:10001</InterfaceAddress>",
            "<Unit><OID>00000000-0000-0000-0000-",
            "<Address>4</Address>",
            "<UnitType>KEYE1</UnitType>",
            "<FirmwareVersion>2.5.00</FirmwareVersion>",
            "<SerialNumber>101136.1558</SerialNumber>",
            "<OID>00000000-0000-0000-0000-",
        ] {
            assert!(doc.contains(fragment), "{fragment}");
        }
    }

    #[test]
    fn snippet_quoting_and_oid_retirement() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(s.handle("[3] DBADDSAFE //TEST/254 Unit 4 Key").status, 301);
        assert_eq!(
            s.handle("[4] DBSETSAFE //TEST/254/p/4/UnitName A\"B&C<D>")
                .status,
            200
        );
        // Element text escapes; the complete typed snippet stays well-formed.
        let xml = s.handle("[5] DBGETXML //TEST/254/p/4");
        let snippet = xml
            .lines
            .iter()
            .find(|l| l.starts_with("347-"))
            .expect("347 snippet");
        assert!(snippet.contains("<TagName>A&quot;B&amp;C&lt;D&gt;</TagName>"));
        // CHECKUNIT whole-network selection reports known units.
        let check = s.handle("[6] NET CHECKUNIT //TEST/254 *");
        assert_eq!(check.status, 200);
        assert!(check
            .lines
            .iter()
            .any(|l| l == "120-Single unit detected at address: 4"));
        // Deleting the unit retires its OID: `!oid/OID` stops resolving.
        let net_xml = s.handle("[7] DBGETXML //TEST/254");
        let doc = net_xml
            .lines
            .iter()
            .find(|l| l.starts_with("347-"))
            .expect("347 network");
        let oid = doc
            .split_once("<Unit>")
            .and_then(|(_, unit)| unit.split_once("<OID>"))
            .and_then(|(_, rest)| rest.split_once("</OID>"))
            .map(|(id, _)| id.to_string())
            .expect("unit OID");
        assert_eq!(s.handle("[8] DBDELETE //TEST/254/p/4").status, 200);
        assert_eq!(s.handle(&format!("[9] DBGET !{oid}/OID")).status, 401);
    }

    #[test]
    fn coded_lines_pass_through_untouched() {
        let resp = Response {
            tag: "9".to_string(),
            lines: vec![
                "343-Begin XML snippet".to_string(),
                "347-<Unit/>".to_string(),
                "plain payload".to_string(),
            ],
            final_text: "200 Done".to_string(),
            status: 200,
        };
        let wire = format_response(&resp);
        assert!(wire.contains("[9] 343-Begin XML snippet\n"));
        assert!(wire.contains("[9] 347-<Unit/>\n"));
        assert!(wire.contains("[9] 200-plain payload\n"));
        assert!(wire.contains("[9] 200 Done\n"));
    }

    #[test]
    fn dequote_value_round_trip() {
        assert_eq!(dequote_value("\"20\""), "20");
        assert_eq!(dequote_value("\"a\\ b\\\"c\\\\d\""), "a b\"c\\d");
        assert_eq!(dequote_value("bare"), "bare");
        // Only the three emitted escapes de-escape.
        assert_eq!(dequote_value("\"a\\qb\""), "a\\qb");
        assert_eq!(dequote_value("\"trailing\\\""), "trailing\\");
    }

    #[test]
    fn envelope_passthrough_is_allowlisted() {
        // Only native envelopes pass through; user text gains the status.
        assert!(has_status_prefix("300-//T/254: state=open"));
        assert!(has_status_prefix("347-<Unit/>"));
        assert!(has_status_prefix("134-result: OK"));
        assert!(has_status_prefix("315-UnitName=X"));
        assert!(has_status_prefix("342-//T/254/p/20/UnitType=KEY1"));
        assert!(has_status_prefix("303-New Unit Found: address=5"));
        assert!(has_status_prefix("408-Operation failed: no unit"));
        assert!(has_status_prefix(
            "400-Syntax Error: Integer parameter is out of range : <mode>"
        ));
        assert!(has_status_prefix(
            "501-failed: could not delete programmer: Orphan"
        ));
        assert!(has_status_prefix(
            "402-Operation not supported by: //PROJECT"
        ));
        assert!(!has_status_prefix("402-user-controlled"));
        assert!(!has_status_prefix("501-user-controlled"));
        assert!(!has_status_prefix("200-foo"));
        assert!(!has_status_prefix("301 OID=x"));
        let mut s = Server::new(AccessLevel::Program);
        // Non-envelope codes cannot spoof (they gain the reply status and
        // parse back exactly); envelope codes are rejected outright.
        assert_eq!(s.handle("[1] PROJECT NEW 200-foo").status, 200);
        assert_eq!(s.handle("[1] PROJECT NEW 315-x").status, 400);
        assert_eq!(s.handle("[1] PROJECT NEW 342-x").status, 400);
        // Coded parameter/database rows survive wire formatting with
        // their own envelope instead of gaining a 200- prefix.
        let wire = format_response(&Response {
            tag: "1".to_string(),
            lines: vec!["315-UnitName=X".to_string(), "342-P/Q=F".to_string()],
            final_text: "200 OK".to_string(),
            status: 200,
        });
        assert!(wire.contains("[1] 315-UnitName=X\n"));
        assert!(wire.contains("[1] 342-P/Q=F\n"));
        assert_eq!(s.handle("[2] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[3] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(
            s.handle("[4] DBADDSAFE //TEST/254 Unit 20 Lounge").status,
            301
        );
        // A whole-unit path has no field segment: no bogus `20` field.
        assert_eq!(s.handle("[5] DBSETSAFE //TEST/254/p/20 77").status, 200);
        let star = s.handle("[6] GET //TEST/254/p/20 *");
        assert_eq!(star.status, 300);
        let rows: Vec<&str> = star
            .lines
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(star.final_text.as_str()))
            .collect();
        assert!(!rows.iter().any(|l| l.contains(": 20=")));
        assert!(rows.iter().any(|l| l.contains(": Name=")));
        assert!(!rows.iter().any(|l| l.contains("UnitName=")));
    }

    #[test]
    fn rename_migrates_field_paths() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        assert_eq!(
            s.handle("[3] DBADDSAFE //TEST/254 Unit 20 Lounge").status,
            301
        );
        assert_eq!(
            s.handle("[4] DBSETSAFE //TEST/254/p/20/UnitName X").status,
            200
        );
        assert_eq!(s.handle("[5] DBRENAMENETSAFE 254 253").status, 200);
        // The stored database field followed the network to its new address.
        let g = s.handle("[6] DBGET //TEST/253/p/20/UnitName");
        assert_eq!(g.status, 200);
        assert!(g.lines.iter().any(|line| line.ends_with("UnitName=X")));
        let stale = s.handle("[7] DBGET //TEST/254/56");
        assert_eq!(stale.status, 401);
    }

    #[test]
    fn privileged_roles_keep_pp_denied() {
        for access in [AccessLevel::Admin, AccessLevel::Monitor] {
            let mut s = Server::new(access).with_programming(true);
            assert_eq!(s.handle("[1] PP LOCK //TEST/254").status, 420);
            assert_eq!(s.handle("[2] NET LOAD DB").status, 420);
        }
    }

    #[test]
    fn application_commands_validate_arguments() {
        let mut s = Server::new(AccessLevel::Program);
        assert_eq!(s.handle("[1] PROJECT NEW TEST").status, 200);
        assert_eq!(
            s.handle("[2] DBCREATENET 254 Local Cni 127.0.0.1:10001")
                .status,
            301
        );
        // Native scene-executor forms.
        assert_eq!(s.handle("[3] LIGHTING ON //TEST/254/56/1").status, 200);
        assert_eq!(s.handle("[4] LIGHTING OFF //TEST/254/56/1").status, 200);
        assert_eq!(
            s.handle("[5] LIGHTING RAMP //TEST/254/56/1 128 20").status,
            200
        );
        assert_eq!(
            s.handle("[6] LIGHTING RAMP //TEST/254/56/1 128 2147483647")
                .status,
            200
        );
        assert_eq!(s.handle("[7] LIGHTING BOGUS //TEST/254/56/1").status, 400);
        assert_eq!(
            s.handle("[8] LIGHTING RAMP //TEST/254/56/1 999 20").status,
            400
        );
        assert_eq!(
            s.handle("[9] LIGHTING RAMP //TEST/254/56/1 128 -1").status,
            400
        );
        // Native trigger/enable forms, including FORCE.
        assert_eq!(s.handle("[10] TRIGGER EVENT //TEST/254/56 42").status, 200);
        assert_eq!(
            s.handle("[11] TRIGGER EVENT //TEST/254/56 42 FORCE").status,
            200
        );
        assert_eq!(s.handle("[12] TRIGGER EVENT //TEST/254/56").status, 400);
        assert_eq!(
            s.handle("[13] TRIGGER INDICATORKILL //TEST/254/56").status,
            200
        );
        assert_eq!(s.handle("[14] ENABLE SET //TEST/254/56 42").status, 200);
        assert_eq!(
            s.handle("[15] ENABLE SET //TEST/254/56 42 FORCE").status,
            200
        );
        assert_eq!(s.handle("[16] ENABLE SET //TEST/254/56 999").status, 400);
        assert_eq!(s.handle("[17] ENABLE REMOVE //TEST/254/56").status, 200);
        // Label families and database paths.
        assert_eq!(
            s.handle("[18] LIGHTING LABEL //TEST/254/56 0 1 - F0 0")
                .status,
            200
        );
        assert_eq!(
            s.handle("[19] ENABLE UNICODELABEL //TEST/254/56 0 1 - F0 RAW")
                .status,
            400
        );
        assert_eq!(s.handle("[20] DBGET //TEST/254/56").status, 200);
        // Foreign-project paths are selection errors (404); objects
        // missing inside the selected project are absent (401).
        assert_eq!(s.handle("[21] DBGET //NOPE/254/56").status, 404);
        assert_eq!(s.handle("[21b] DBGET //TEST/253/56").status, 401);
        assert_eq!(s.handle("[21c] GET //TEST/253 state").status, 401);
        assert_eq!(s.handle("[22] DBGET !abc123/OID").status, 401);
        assert_eq!(s.handle("[23] DBGETXML //TEST/254/56").status, 200);
        assert_eq!(s.handle("[24] ON //TEST/254/56 42").status, 400);
    }

    #[test]
    fn pp_administration_and_raw_memory_match_retained_native_shapes() {
        let mut server = Server::new(AccessLevel::Program).with_programming(true);
        assert_eq!(
            server.handle("[1] PP LIST_LOCK").final_text,
            "122 no open locks"
        );
        assert_eq!(
            server.handle("[2] PP UNITS").final_text,
            "122 no open sessions"
        );
        assert_eq!(server.handle("[3] PP LOCK L //PPRAW/254").status, 200);
        assert_eq!(
            format_response(&server.handle("[4] PP LIST_LOCK")),
            "[4] 121 name=L address=//PPRAW/254\n"
        );
        assert_eq!(server.handle("[5] PP START S L").status, 200);
        assert_eq!(
            format_response(&server.handle("[6] PP UNITS")),
            "[6] 121 name=S address=//PPRAW/254\n"
        );
        assert_eq!(server.handle("[7] PP NEW S KEY1 1.2.67").status, 200);
        assert_eq!(
            format_response(&server.handle("[8] PP GET_RAW_DATA S 0 8")),
            "[8] 316 RawData=0000000000000000\n"
        );
        assert_eq!(
            server.handle("[9] PP SET_RAW_DATA S 0 01020304").status,
            200
        );
        assert_eq!(
            format_response(&server.handle("[10] PP GET_RAW_DATA S 0 8")),
            "[10] 316 RawData=0102030400000000\n"
        );
        let debug = format_response(&server.handle("[11] PP DEBUG mem S 0"));
        assert_eq!(debug.lines().count(), 9);
        assert!(debug.contains("199---------|00|01|02|03|04|05|06|07|08|09|0a|0b|0c|0d|0e|0f|"));
        assert!(debug.contains("199- current>01|02|03|04|00|00|00|00|00|00|00|00|00|00|00|00|"));
        assert!(debug.contains("199 endparam>nn|nn|nn|nn|nn|nn|nn|nn|nn|nn|nn|nn|nn|nn|nn|nn|"));
        assert_eq!(
            server
                .handle("[11a] PP GET_RAW_DATA S invalid 8")
                .final_text,
            "408 Invalid start address"
        );
        assert_eq!(
            server.handle("[11b] PP SET_RAW_DATA S 0 123").final_text,
            "408 Bad byte pairs (length not even)"
        );
        assert_eq!(server.handle("[12] PP CANCEL_LOCK //PPRAW/254").status, 200);
        assert_eq!(
            format_response(&server.handle("[13] PP UNITS")),
            "[13] 121 name=S address=null\n"
        );
        assert_eq!(server.handle("[14] PP END S").status, 200);
        assert_eq!(server.handle("[15] PP CANCEL_LOCK //PPRAW/254").status, 427);
    }

    #[test]
    fn pp_catalogue_is_bounded_to_configured_directory() {
        let dir = std::env::temp_dir().join(format!(
            "cbus-cgate-pp-catalog-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create catalogue directory");
        std::fs::write(
            dir.join("cbusunits.xml"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<CBusUnits><Units><Unit><Description>Test Unit</Description><CatalogNumber>TEST-1</CatalogNumber><FirmwareRevisions><Revision><UnitType>TEST</UnitType><MinVersion>1.0</MinVersion><MaxVersion>1.9.99</MaxVersion><UnitSpecName>TEST.xml</UnitSpecName></Revision></FirmwareRevisions></Unit></Units><FileVersion>1.0</FileVersion><Author>Fixture</Author><Status>Released</Status><ApprovalDate>Today</ApprovalDate></CBusUnits>"#,
        )
        .expect("write catalogue");
        std::fs::write(
            dir.join("TEST.xml"),
            r#"<UnitSpecification><Parameters><Param><Name>First</Name><Type>int</Type><Address>$00</Address><DefaultValue>$01</DefaultValue></Param><Param><Name>Tenth</Name><Type>int</Type><Address>$09</Address><DefaultValue>$FF</DefaultValue></Param></Parameters></UnitSpecification>"#,
        )
        .expect("write spec");
        let mut server = Server::new(AccessLevel::Program)
            .with_programming(true)
            .with_unitspec_dir(dir.clone());
        let info = format_response(&server.handle("[1] PP CATALOG_INFO"));
        assert_eq!(
            info,
            "[1] 133-SpecVersion=1.0\n[1] 133-Author=Fixture\n[1] 133-Status=Released\n[1] 133 ApprovalDate=Today\n"
        );
        assert_eq!(
            format_response(&server.handle("[1a] PP GET_UNIT_CATALOG")),
            "[1a] 343-Begin XML Snippet\n[1a] 347-<?xml version=\"1.0\" encoding=\"utf-8\"?>\n[1a] 347-<CBusUnits><Units><Unit><Description>Test Unit</Description><CatalogNumber>TEST-1</CatalogNumber><FirmwareRevisions><Revision><UnitType>TEST</UnitType><MinVersion>1.0</MinVersion><MaxVersion>1.9.99</MaxVersion><UnitSpecName>TEST.xml</UnitSpecName></Revision></FirmwareRevisions></Unit></Units><FileVersion>1.0</FileVersion><Author>Fixture</Author><Status>Released</Status><ApprovalDate>Today</ApprovalDate></CBusUnits>\n[1a] 344 End XML Snippet\n"
        );
        assert_eq!(
            server.handle("[1b] PP PATCH_VERSION debug").final_text,
            "408 Operation failed: Exception reading patch set: com.clipsal.cgate.cbus.pp.patch.PatchException: Unable to load patch set: Patch set patchset.zip not Found"
        );
        std::fs::write(
            dir.join("cbusunits.xml"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<CBusUnits><Units><Unit><Description>Test Unit</Description><CatalogNumber>TEST-1</CatalogNumber><FirmwareRevisions><Revision><UnitType>TEST</UnitType><MinVersion>1.0</MinVersion><MaxVersion>1.9.99</MaxVersion><UnitSpecName>TEST.xml</UnitSpecName></Revision></FirmwareRevisions></Unit></Units><FileVersion>2.0</FileVersion><Author>Fixture</Author><Status>Released</Status><ApprovalDate>Today</ApprovalDate></CBusUnits>"#,
        )
        .expect("replace catalogue");
        assert!(format_response(&server.handle("[1c] PP CATALOG_INFO")).contains("SpecVersion=1.0"));
        assert_eq!(server.handle("[1d] PP RELOAD_CATALOG ignored").status, 200);
        assert!(format_response(&server.handle("[1e] PP CATALOG_INFO")).contains("SpecVersion=2.0"));
        assert_eq!(
            format_response(&server.handle("[2] PP LIST_CATALOG_NUMBERS TEST 1.2.3")),
            "[2] 133 catalogNumber=TEST-1 description=Test Unit\n"
        );
        assert_eq!(
            server
                .handle("[2a] PP LIST_CATALOG_NUMBERS TEST 9.9")
                .final_text,
            "408 No matching catalog numbers"
        );
        let spec = format_response(&server.handle("[3] PP GET_UNIT_SPEC TEST.xml"));
        assert!(spec.contains("343-Begin XML Snippet"));
        assert!(spec.contains("347-<Parameters><Param><Name>First</Name>"));
        assert_eq!(
            server.handle("[4] PP GET_UNIT_SPEC ../TEST.xml").status,
            408
        );
        assert_eq!(server.handle("[5] PP LOCK L //TEST/254").status, 200);
        assert_eq!(server.handle("[6] PP START S L").status, 200);
        assert_eq!(
            server.handle("[7] PP LOAD_FROM_FILE S TEST.xml").status,
            200
        );
        assert_eq!(
            format_response(&server.handle("[8] PP GET_RAW_DATA S 0 16")),
            "[8] 316 RawData=010000000000000000ff000000000000\n"
        );
        std::fs::remove_dir_all(dir).expect("remove catalogue directory");
    }

    #[test]
    fn programmer_queue_matches_native_json_and_never_executes_start() {
        let mut server = Server::new(AccessLevel::Program).with_programming(true);
        assert_eq!(server.handle("[1] PROGRAMMER LIST").status, 450);
        assert_eq!(
            format_response(
                &server.handle("[2] PROGRAMMER CREATE P \"Task Name\" \"Display Route\"")
            ),
            "[2] 200 OK: created\n"
        );
        assert_eq!(
            format_response(&server.handle("[3] PROGRAMMER STATUS P")),
            "[3] 130-{\"progState\":\"INIT\",\"queueCount\":0,\"totalCount\":0,\"remainingSeconds\":0}\n[3] 200 OK.\n"
        );
        assert_eq!(server.handle("[3a] PROGRAMMER STATUS p").status, 200);
        assert_eq!(
            server
                .handle("[3b] PROGRAMMER CREATE p \"Other\" \"Route\"")
                .status,
            452
        );
        assert_eq!(
            format_response(&server.handle("[3c] PROGRAMMER STATUS missing")),
            "[3c] 451-programmer does not exist.\n[3c] 400 Syntax Error: Invalid parameter for <programmer-name>: missing\n"
        );
        assert_eq!(
            server
                .handle("[4] PROGRAMMER TEST P diagnostic payload")
                .final_text,
            "200 OK: id: 1"
        );
        assert_eq!(
            server
                .handle("[5] PROGRAMMER ADD_INSTRUCTION P PP_END S")
                .final_text,
            "200 OK: id: 2"
        );
        let queued = format_response(&server.handle("[6] PROGRAMMER STATUS P"));
        assert!(queued.contains("\"queueCount\":2"));
        assert!(queued.contains("\"remainingSeconds\":4"));
        assert_eq!(
            server
                .handle("[7] PROGRAMMER CANCEL_INSTRUCTION P 1")
                .status,
            200
        );
        assert_eq!(
            server
                .handle("[8] PROGRAMMER CANCEL_INSTRUCTION P 2")
                .status,
            200
        );
        let cancelled = format_response(&server.handle("[9] PROGRAMMER STATUS P"));
        assert!(cancelled.contains("\"queueCount\":2"));
        assert!(cancelled.contains("\"remainingSeconds\":0"));
        assert_eq!(server.handle("[10] PROGRAMMER TRIGGER P PAUSE").status, 200);
        assert_eq!(
            server.handle("[11] PROGRAMMER TRIGGER P RESUME").status,
            200
        );
        let before = format_response(&server.handle("[12] PROGRAMMER STATUS P"));
        // INIT -> PAUSED -> RESUME reaches RUNNING without a worker, exactly
        // as native C-Gate does; START is then an illegal transition.
        assert_eq!(
            server.handle("[13] PROGRAMMER TRIGGER P START").final_text,
            "400 Syntax Error: failed: transition of START is not allowed on RUNNING"
        );
        let after = format_response(&server.handle("[14] PROGRAMMER STATUS P"));
        assert_eq!(before.replace("[12]", "[x]"), after.replace("[14]", "[x]"));
        assert_eq!(server.handle("[15] PROGRAMMER TRIGGER P STOP").status, 200);
        assert_eq!(server.handle("[16] PROGRAMMER DELETE P").status, 200);
    }

    #[test]
    fn deploy_queue_noop_lifecycle_matches_native_envelopes_and_events() {
        let mut server = Server::new(AccessLevel::Program).with_programming(true);
        assert_eq!(
            server
                .handle("[1] PROGRAMMER CREATE Empty \"Empty Task\" \"Local\"")
                .status,
            200
        );
        assert_eq!(
            server.handle("[2] DEPLOY_QUEUE ADD Empty").final_text,
            "200 OK: added"
        );
        assert_eq!(
            server.drain_events(),
            [
                "#event {\"name\":\"deploy-queue.updated-entries\",\"msg\":\"addTaskGroup: Empty\"}",
                "#event {\"name\":\"deploy-queue.started\",\"msg\":{\"name\":\"Empty\",\"task\":\"Empty Task\"}}",
                "#event {\"name\":\"deploy-queue.ended\",\"msg\":{\"name\":\"Empty\",\"task\":\"Empty Task\",\"status\":\"STOPPED\"}}",
            ]
        );
        let list = server.handle("[3] DEPLOY_QUEUE LIST");
        assert_eq!(list.status, 200);
        assert_eq!(list.lines.len(), 1);
        let row = list.lines[0]
            .strip_prefix("130-")
            .expect("native queue summary envelope");
        assert!(row.starts_with(
            "{\"progName\":\"Empty\",\"progState\":\"STOPPED\",\"taskName\":\"Empty Task\",\"taskRoute\":\"Local\",\"createdTime\":"
        ));
        assert!(row.contains("\",\"startedTime\":\""));
        assert!(row.contains("\",\"endedTime\":\""));
        assert!(row.ends_with("\",\"remainingSeconds\":0}"));
        let json: serde_json::Value = serde_json::from_str(row).unwrap();
        for field in ["createdTime", "startedTime", "endedTime"] {
            chrono::DateTime::parse_from_rfc3339(json[field].as_str().unwrap()).unwrap();
        }
        assert_eq!(
            server.handle("[4] DEPLOY_QUEUE ADD empty").final_text,
            "501 can't add programmer into queue if it already exists."
        );
        assert_eq!(
            server.handle("[5] DEPLOY_QUEUE DELETE Empty").final_text,
            "200 OK: deleted"
        );
        assert_eq!(
            server.drain_events(),
            ["#event {\"name\":\"deploy-queue.updated-entries\",\"msg\":\"removeTaskGroup: Empty\"}"]
        );
        assert_eq!(server.handle("[6] PROGRAMMER LIST").status, 450);
        assert_eq!(server.handle("[7] DEPLOY_QUEUE LIST").status, 450);
    }

    #[test]
    fn deploy_queue_execution_and_retry_fail_before_mutation() {
        let mut server = Server::new(AccessLevel::Program).with_programming(true);
        assert_eq!(
            server
                .handle("[1] PROGRAMMER CREATE Work \"Physical\" \"//TEST/254\"")
                .status,
            200
        );
        assert_eq!(
            server.handle("[2] PROGRAMMER TEST Work payload").status,
            200
        );
        let before = format_response(&server.handle("[3] PROGRAMMER STATUS Work"));
        assert_eq!(
            server.handle("[4] DEPLOY_QUEUE ADD Work").final_text,
            "502 Programmer execution backend is not implemented; deployment queue remains unchanged"
        );
        assert!(server.drain_events().is_empty());
        assert_eq!(server.handle("[5] DEPLOY_QUEUE LIST").status, 450);
        let after = format_response(&server.handle("[6] PROGRAMMER STATUS Work"));
        assert_eq!(before.replace("[3]", "[x]"), after.replace("[6]", "[x]"));
        assert_eq!(
            server.handle("[7] DEPLOY_QUEUE RETRY Work").final_text,
            "502 illegal state: INIT"
        );
        assert!(server.drain_events().is_empty());
        assert_eq!(
            server
                .handle("[7a] PROGRAMMER CANCEL_INSTRUCTION Work 1")
                .status,
            200
        );
        assert_eq!(server.handle("[7b] DEPLOY_QUEUE ADD Work").status, 200);
        assert_eq!(server.drain_events().len(), 3);

        assert_eq!(
            server
                .handle("[8] PROGRAMMER CREATE Done \"No work\" \"Local\"")
                .status,
            200
        );
        assert_eq!(server.handle("[9] DEPLOY_QUEUE ADD Done").status, 200);
        server.drain_events();
        let queue_before = format_response(&server.handle("[10] DEPLOY_QUEUE LIST"));
        // Native RETRY reinitializes cancelled instructions too, so the
        // model cannot retry Work without an execution backend.
        assert_eq!(
            server.handle("[11] DEPLOY_QUEUE RETRY Work").final_text,
            "502 Programmer retry backend is not implemented; deployment queue remains unchanged"
        );
        assert!(server.drain_events().is_empty());
        let queue_after = format_response(&server.handle("[12] DEPLOY_QUEUE LIST"));
        assert_eq!(
            queue_before.replace("[10]", "[x]"),
            queue_after.replace("[12]", "[x]")
        );
        // An empty task group is re-queued and completes without bus I/O.
        assert_eq!(
            server.handle("[13] DEPLOY_QUEUE RETRY Done").final_text,
            "200 OK: retry added"
        );
        assert_eq!(
            server.drain_events(),
            [
                "#event {\"name\":\"deploy-queue.updated-entries\",\"msg\":\"removeTaskGroup: Done\"}",
                "#event {\"name\":\"deploy-queue.updated-entries\",\"msg\":\"addTaskGroup: Done\"}",
                "#event {\"name\":\"deploy-queue.started\",\"msg\":{\"name\":\"Done\",\"task\":\"No work\"}}",
                "#event {\"name\":\"deploy-queue.ended\",\"msg\":{\"name\":\"Done\",\"task\":\"No work\",\"status\":\"STOPPED\"}}",
            ]
        );
        assert_eq!(server.handle("[14] DEPLOY_QUEUE RETRY Missing").status, 400);
    }

    #[test]
    fn deploy_queue_delete_all_and_orphan_behavior_match_native() {
        let mut server = Server::new(AccessLevel::Program).with_programming(true);
        for (tag, name) in [("a", "First"), ("b", "Second")] {
            assert_eq!(
                server
                    .handle(&format!(
                        "[{tag}c] PROGRAMMER CREATE {name} \"{name}\" \"Local\""
                    ))
                    .status,
                200
            );
            assert_eq!(
                server
                    .handle(&format!("[{tag}a] DEPLOY_QUEUE ADD {name}"))
                    .status,
                200
            );
        }
        server.drain_events();
        let deleted = format_response(&server.handle("[1] DEPLOY_QUEUE DELETE_ALL completed"));
        assert_eq!(
            deleted,
            "[1] 120-deleted: First\n[1] 120-deleted: Second\n[1] 200 OK: done\n"
        );
        assert_eq!(
            server.drain_events(),
            ["#event {\"name\":\"deploy-queue.updated-entries\",\"msg\":\"removeAllCompletedTaskGroups: 2\"}"]
        );
        assert_eq!(server.handle("[2] PROGRAMMER LIST").status, 450);
        assert_eq!(
            server.handle("[3] DEPLOY_QUEUE DELETE_ALL bad").final_text,
            "400 Syntax Error: failed parse [delete-type]: bad"
        );
        assert_eq!(
            server
                .handle("[4] DEPLOY_QUEUE DELETE_ALL ALL extra")
                .final_text,
            "400 Syntax Error: Too many parameters"
        );

        assert_eq!(
            server
                .handle("[5] PROGRAMMER CREATE Orphan \"Queued\" \"Local\"")
                .status,
            200
        );
        assert_eq!(server.handle("[6] DEPLOY_QUEUE ADD Orphan").status, 200);
        server.drain_events();
        assert_eq!(server.handle("[7] PROGRAMMER DELETE Orphan").status, 200);
        assert_eq!(server.handle("[8] DEPLOY_QUEUE LIST").status, 200);
        assert_eq!(
            format_response(&server.handle("[9] DEPLOY_QUEUE DELETE Orphan")),
            "[9] 451-programmer does not exist.\n[9] 400 Syntax Error: Invalid parameter for <programmer-name>: Orphan\n"
        );
        assert_eq!(
            format_response(&server.handle("[10] DEPLOY_QUEUE DELETE_ALL")),
            "[10] 501-failed: could not delete programmer: Orphan\n[10] 200 OK: done\n"
        );
        assert_eq!(
            server.drain_events(),
            ["#event {\"name\":\"deploy-queue.updated-entries\",\"msg\":\"removeAllTaskGroups: 1\"}"]
        );
    }

    #[test]
    fn pp_and_programmer_parent_help_match_native_registration_order() {
        let mut server = Server::new(AccessLevel::Program).with_programming(true);
        let pp = format_response(&server.handle("[1] PP"));
        assert_eq!(pp.lines().count(), 30);
        assert!(pp.starts_with("[1] 101-Help: PP commands:\n"));
        assert!(pp.ends_with("[1] 101 Help:  PP WRITE_PATCH - \n"));
        let programmer = format_response(&server.handle("[2] PROGRAMMER ?"));
        assert_eq!(programmer.lines().count(), 10);
        assert!(programmer.starts_with("[2] 101-Help: PROGRAMMER commands:\n"));
        assert!(programmer.ends_with(
            "[2] 101 Help:  PROGRAMMER TRIGGER - Trigger state change for programmer.\n"
        ));
        let deploy = format_response(&server.handle("[3] DEPLOY_QUEUE"));
        assert_eq!(deploy.lines().count(), 7);
        assert!(deploy.starts_with("[3] 101-Help: DEPLOY_QUEUE commands:\n"));
        assert!(deploy
            .ends_with("[3] 101 Help:  DEPLOY_QUEUE RETRY - Retry programmer entry from queue.\n"));
    }
}
