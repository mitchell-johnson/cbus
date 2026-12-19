//! Hardware-backed C-Gate service embedded by cmqttd. The in-memory mock is
//! deliberately not the fallback for unimplemented physical operations.

use super::*;
pub(crate) mod calculator;
pub(crate) mod cgl;
mod connection_admission;
mod connection_events;
use connection_events::CommandEventDelivery;
mod dali;
mod dali_journal;
mod dali_specialized;
pub(crate) mod family_help;
mod move_journal;
mod net_lifecycle;
mod pp_patch;
mod repository_io;
mod transform;
mod unravel_plan;

fn repository_uncertain(tag: &str) -> Response {
    err(tag, 500, repository_io::UNCERTAIN_REPLY)
}

/// Stream an operator-supplied application catalogue with the native
/// 343/347/344 XML-snippet envelope. The configured unit-specification
/// directory is the only permitted source; no vendor catalogue is bundled or
/// synthesized.
pub(crate) fn applications_get_catalog(model: &Server, tag: &str, words: &[&str]) -> Response {
    if words.len() != 2 {
        return err(tag, 400, "400 Syntax Error.");
    }
    let Some(directory) = model.unitspec_dir.as_deref() else {
        return err(
            tag,
            408,
            "408 Operation failed: bad application catalog filename: unitspec/applications.xml (No such file or directory)",
        );
    };
    match unitspec::load_application_catalog(directory) {
        Ok(xml_lines) => Response {
            tag: tag.to_string(),
            lines: std::iter::once("343-Begin XML Snippet".to_string())
                .chain(xml_lines.into_iter().map(|line| format!("347-{line}")))
                .collect(),
            final_text: "344 End XML Snippet".to_string(),
            status: 344,
        },
        Err(_) => err(
            tag,
            408,
            "408 Operation failed: bad application catalog filename: unitspec/applications.xml (No such file or directory)",
        ),
    }
}
use crate::access::{
    command_minimum_for, credential_digest_for, native_probed_commands, AccessEntry,
    CgateAccessLevel,
};
use crate::auth;
use crate::config::{
    parameter as config_parameter, startup_project_names, ConfigParameter, ConfigScope,
    CONFIG_HELP, CONFIG_PARAMETERS,
};
use cbus_protocol::{
    common::{
        duration_to_ramp_rate, ramp_rate_to_duration, APP_ERROR_REPORTING, APP_IDENTIFY,
        APP_MEDIA_TRANSPORT, APP_SHORT_MESSAGE,
    },
    packet::{Meta, Packet},
    sal::{
        accesscontrol::AccessControlMessage,
        aircon::AirconCommand,
        audio::{AudioAddress, AudioCommand},
        ereport::ErrorReportMessage,
        identify::IdentifyCommand,
        label,
        measurement::MeasurementData,
        mediatransport::MediaTransportMessage,
        network_management::LocateTarget,
        security::{SecurityArmMode, SecurityCommand},
        shortmessage::ShortMessageCommand,
        telephony::{TelephonyCommand, TelephonyDirection},
        Sal,
    },
    serial_address::parse_native_serial,
};
use cbus_transport::{
    conn::{self, Endpoint},
    pci::{
        CBusEvent, GocProgramming, OemProgramming, PagedProgramming, PatchApplyDisposition,
        PatchProgrammingBlock, PciClient, ProgrammingLaneState,
    },
};
use chrono::{Datelike, Local, NaiveDate, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    io,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{lookup_host, TcpListener, TcpStream},
    sync::{broadcast, mpsc, oneshot, Mutex, RwLock, Semaphore},
};

const MAX_LINE: usize = 1024 * 1024;
const SERVICE_EVENT_CAPACITY: usize = 512;
const MAX_DOCUMENT: usize = 16 * 1024 * 1024;
const MAX_LABEL_OBSERVATIONS: usize = 4096;
const CONFIG_KEY_PREFIX: &str = "@cmqttd/config/";
const ENABLE_STATE_PREFIX: &str = "@cmqttd/enable-state/v1/";

const ACCESS_HELP: &[&str] = &[
    "Help: ACCESS commands:",
    "Help:  ACCESS ? Help for these commands",
    "Help:  ACCESS ADD - Add an entry to the access control list",
    "Help:  ACCESS DELETE - Deletes an entry from the access control list",
    "Help:  ACCESS LIST - List current access control entries",
    "Help:  ACCESS LOAD - Load an access control file in as the current access control list.",
    "Help:  ACCESS SAVE - Save an access control file from the current access control list.",
];

const ACCESS_ADD_HELP: &[&str] = &[
    "Help: Syntax:  ACCESS ADD <type> <arguments>",
    "Help: Add an entry to the access control list",
    "Help:  <type> is \"user\", \"interface\", or \"remote\"",
    "Help:  To add a user entry:",
    "Help:    user <username> <password> <access-level>",
    "Help:  To add an interface entry:",
    "Help:    interface <interface-address> <access-level",
    "Help:    where <interface address> is an hostname, IPv4 or IPv6 address",
    "Help:  To add a remote entry:",
    "Help:    remote <remote-address> <access-level>",
    "Help:    where <remote-ddress> is a hostname, IPv4 or IPv6 address",
    "Help:  <access-level> is one of: ",
    "Help:    None, Connect, Monitor, Operate, Admin, Program, Debug ",
];

const ACCESS_DELETE_HELP: &[&str] = &[
    "Help: Syntax:  ACCESS DELETE <line-no>",
    "Help: Deletes an entry from the access control list.",
    "Help:  <line-no> is the line number given from the ACCESS LIST command",
];

const ACCESS_LIST_HELP: &[&str] = &[
    "Help: Syntax:  ACCESS LIST",
    "Help: List current access control entries",
];

const ACCESS_LOAD_HELP: &[&str] = &[
    "Help: Syntax:  ACCESS LOAD [<filename>]",
    "Help: Load an access control file in as the current access control list.",
    "Help:  <filename> is the name of the file to load, relative to the directory",
    "Help:  given in the config-path variable.  If no filename is given, the access file",
    "Help:  given by the access-control-file parameter is used.",
];

const ACCESS_SAVE_HELP: &[&str] = &[
    "Help: Syntax:  ACCESS SAVE [<filename>]",
    "Help: Save an access control file from the current access control list.",
    "Help:  <filename> is the name of the file to save, relative to the directory",
    "Help:  given in the config-path variable.  If no filename is given, the access file",
    "Help:  given by the access-control-file parameter is used.",
];

const PROJECT_HELP: &[&str] = &[
    "Help: PROJECT commands:",
    "Help:  PROJECT ? Help for these commands",
    "Help:  PROJECT ARCHIVE - Save a project as an archive",
    "Help:  PROJECT CLOSE - Close a project on the server",
    "Help:  PROJECT COPY - Copy a project to a new project",
    "Help:  PROJECT DELETE - Delete a project",
    "Help:  PROJECT DIR - Return a list of available projects in the current repository or all the respositories.",
    "Help:  PROJECT DIRFULL - Return a list of available projects on the C-Gate Server",
    "Help:  PROJECT LIST - Return a list of loaded projects on the C-Gate Server",
    "Help:  PROJECT LOAD - Load a project from disk",
    "Help:  PROJECT NEW - Create a new blank project",
    "Help:  PROJECT RENAME - Rename a project",
    "Help:  PROJECT REPAIR - Repair a project",
    "Help:  PROJECT RESTORE - Restore a project from an archive",
    "Help:  PROJECT SAVE - Save a project to disk",
    "Help:  PROJECT START - Start a project",
    "Help:  PROJECT STOP - Stop a project",
    "Help:  PROJECT USE - Set the current project to be used by this command session",
];

const DBGETJSON_HELP: &[&str] = &[
    "Help: DBGETJSON commands:",
    "Help:  DBGETJSON ? Help for these commands",
    "Help:  DBGETJSON NAC_OBJECTS_LIST - ",
    "Help:  DBGETJSON NAC_ROUTING_TABLE - ",
    "Help:  DBGETJSON NAC_TAGMAP - ",
];

const EVENT_CHANNEL_HELP: &[&str] = &[
    "Help: EVENT_CHANNEL commands:",
    "Help:  EVENT_CHANNEL ? Help for these commands",
    "Help:  EVENT_CHANNEL LIST - List of subscribe-able event channel types",
    "Help:  EVENT_CHANNEL SUB - Subscribe to event channel specified",
    "Help:  EVENT_CHANNEL UNSUB - Unsubscribe from event channel specified",
];

const EVENT_CHANNELS: &[(&str, &str)] = &[
    (
        "deploy-queue.updated-entries",
        "notifies when one or more <programmer> is inserted or removed from queue. (normal operation not notified).",
    ),
    (
        "deploy-queue.debug",
        "notifies debug messages from deploy queue",
    ),
    (
        "deploy-queue.started",
        "notifies when a <programmer> becomes active on deploy queue",
    ),
    (
        "deploy-queue.ended",
        "notifies when a <programmer> failed or completed",
    ),
];

/// Why a database unit is outside the guarded physical eDLT controls
/// (`LABEL CLEAREDLT`, `DO ... FactoryDefault`). The identity is admitted by
/// the shared `edlt-label-clear` profile workflow exactly as the Python
/// label-clear and factory-default guards admit it.
fn edlt_control_refusal(unit_type: &str, firmware: &str) -> Option<String> {
    crate::dlt_profiles::refusal(
        crate::dlt_profiles::EDLT_LABEL_CLEAR,
        unit_type,
        Some(firmware),
        None,
    )
    .expect("shared table defines the eDLT control workflow")
}

/// Return the fixed channel for a native deploy-queue `#event` envelope.
/// These notifications are controlled by EVENT_CHANNEL subscriptions and
/// intentionally bypass the unrelated EVENT/EVENTS category modes.
fn deploy_queue_event_channel(line: &str) -> Option<&'static str> {
    let json = line.strip_prefix("#event {")?;
    EVENT_CHANNELS.iter().find_map(|(channel, _)| {
        json.starts_with(&format!("\"name\":\"{channel}\",\"msg\":"))
            .then_some(*channel)
    })
}

const AIRCON_HELP: &[&str] = &[
    "Help: AIRCON commands:",
    "Help:  AIRCON ? Help for these commands",
    "Help:  AIRCON REFRESH - Send a refresh request to the air-conditioning ward",
    "Help:  AIRCON SET_HUMIDITY_LOWER_GUARD_LIMIT - Sets the absolute minimum humidity allowed in the Zone.",
    "Help:  AIRCON SET_HUMIDITY_SETBACK_LIMIT - Sets the error allowed in the set humidity for the Zone. ",
    "Help:  AIRCON SET_HUMIDITY_UPPER_GUARD_LIMIT - Sets the absolute maximum humidity allowed in the Zone.",
    "Help:  AIRCON SET_HVAC_LOWER_GUARD_LIMIT - Sets the absolute minimum temperature allowed in the Zone.",
    "Help:  AIRCON SET_HVAC_SETBACK_LIMIT - Sets the error allowed in the set temperature for the Zone. ",
    "Help:  AIRCON SET_HVAC_UPPER_GUARD_LIMIT - Sets the absolute maximum temperature allowed in the Zone.",
    "Help:  AIRCON SET_WARD_OFF - Switches off all plant in all of the zones of the specific ward.",
    "Help:  AIRCON SET_WARD_ON - Returns the ward to its previous operational state.",
    "Help:  AIRCON SET_ZONE_HUMIDITY_MODE - Broadcast of Humidity mode and level required for a Zone or Zones.",
    "Help:  AIRCON SET_ZONE_HVAC_MODE - Broadcast of HVAC mode and level required for a Zone or Zones.",
];

const SECURITY_HELP: &[&str] = &[
    "Help: SECURITY commands:",
    "Help:  SECURITY ? Help for these commands",
    "Help:  SECURITY ARM - Send an arm system request to the security device",
    "Help:  SECURITY DISPLAY_MESSAGE - Send a message to display security device",
    "Help:  SECURITY EMULATE_KEYPAD - Send a keypad press to the security device",
    "Help:  SECURITY RAISE_ALARM - Raise an alarm for the security device",
    "Help:  SECURITY REQUEST_ZONE_NAME - Request a zone name from the security device",
    "Help:  SECURITY STATUS_REQUEST - Send a status request to the security device",
    "Help:  SECURITY TAMPER - Raise or drop tamper status for the security device",
];

const AUDIO_HELP: &[&str] = &[
    "Help: AUDIO commands:",
    "Help:  AUDIO ? Help for these commands",
    "Help:  AUDIO CURRENT_FEED - Send a Current Feed command",
    "Help:  AUDIO DYNAMIC_1 - Send a Dynamic 1 command",
    "Help:  AUDIO DYNAMIC_2 - Send a Dynamic 2 command",
    "Help:  AUDIO HIGH_PRIORITY - Send a High Priority command",
    "Help:  AUDIO MUTE - Send a Mute command",
    "Help:  AUDIO NEXT_FEED - Send a Next Feed command",
    "Help:  AUDIO NEXT_LANGUAGE - Send a Next Language command",
    "Help:  AUDIO OFF - Send an Off command",
    "Help:  AUDIO ON - Send an On command",
    "Help:  AUDIO OUTPUT_COMMON_CONTROL - Send an Output Common Control command",
    "Help:  AUDIO OUTPUT_DEVICE_STATUS_REQUEST - Send an Output Device Status Request command",
    "Help:  AUDIO OUTPUT_ERROR_CODE - Send an Output Error Code command",
    "Help:  AUDIO PREVIOUS_FEED - Send a Previous Feed command",
    "Help:  AUDIO RAMP - Send a Ramp command",
    "Help:  AUDIO REQUEST_CURRENT_FEED - Send a Request Current Feed command",
    "Help:  AUDIO SET_FEED - Send a Set Feed command",
    "Help:  AUDIO TERMINATERAMP - Send a Terminate Ramp command",
    "Help:  AUDIO ZONE_DESCRIPTOR_REQUEST - Send a Zone Descriptor Request command",
    "Help:  AUDIO ZONE_FEED_LABEL_REQUEST - Send a Zone Feed Label Request command",
];

const MEASUREMENT_HELP: &[&str] = &[
    "Help: MEASUREMENT commands:",
    "Help:  MEASUREMENT ? Help for these commands",
    "Help:  MEASUREMENT DATA - Channel Measurement Data produced by a Measurement Device",
];

const MEDIATRANSPORT_HELP: &[&str] = &[
    "Help: MEDIATRANSPORT commands:",
    "Help:  MEDIATRANSPORT ? Help for these commands",
    "Help:  MEDIATRANSPORT CATEGORY_NAME - The name, in characters, of the Category currently active (or to be active) in the output device in <Media Link Group>",
    "Help:  MEDIATRANSPORT ENUMERATE - The unit issuing this command is requesting a dump of the names of the first 16 categories / selections / tracks in <Media Link Group>",
    "Help:  MEDIATRANSPORT ENUMERATION_SIZE - The unit issuing this command is describing the number of entries that it is about to send as part of a previous enumeration on <Media Link Group>",
    "Help:  MEDIATRANSPORT FORWARD - The output unit in Media Link Group is to Fast forward the current track being played",
    "Help:  MEDIATRANSPORT NEXT_CATEGORY - Requests the output unit on the Media Link Group change to the next or previous Category",
    "Help:  MEDIATRANSPORT NEXT_SELECTION - Requests the output unit on a Media Link Group change to the next or previous Selection in the Active Category",
    "Help:  MEDIATRANSPORT NEXT_TRACK - Requests the output unit change to the next or previous Track in the Active Selection",
    "Help:  MEDIATRANSPORT PAUSE - The output unit on the Media Link Group is to suspend or resume media playback",
    "Help:  MEDIATRANSPORT PLAY - The output unit on the Media Link Group is to play Tracks from the Active Selection",
    "Help:  MEDIATRANSPORT REPEAT - Set the REPEAT modifier of the Media Link Group to OFF, REPEAT TRACKS or REPEAT CURRENT",
    "Help:  MEDIATRANSPORT REWIND - The output unit in Media Link Group is to play the current track but in reverse",
    "Help:  MEDIATRANSPORT SELECTION_NAME - The name, in characters, of the Selection currently active (or to be active) in the output device in <Media Link Group>",
    "Help:  MEDIATRANSPORT SET_CATEGORY - The output unit on the Media Link Group is to select a numbered Category",
    "Help:  MEDIATRANSPORT SET_SELECTION - The output unit on the Media Link Group is to select a numbered Selection in the currently active Category",
    "Help:  MEDIATRANSPORT SET_TRACK - The output unit on the Media Link Group is to select a numbered Track in the currently active Category and Selection",
    "Help:  MEDIATRANSPORT SHUFFLE - Set the SHUFFLE modifier of the Media Link Group either ON or OFF",
    "Help:  MEDIATRANSPORT SOURCE_POWER - The output unit in <Media Link Group> has its power on/off state set",
    "Help:  MEDIATRANSPORT STATUS_REQUEST - The unit issuing this command is requesting the current status of the output unit in <Media Link Group>",
    "Help:  MEDIATRANSPORT STOP - The output unit on the Media Link Group is to stop playing the Active Track",
    "Help:  MEDIATRANSPORT TOTAL_TRACKS - The output unit on the Media Link Group is describing how many tracks are available in the current Category and Selection",
    "Help:  MEDIATRANSPORT TRACK_NAME - The name, in characters, of the track being played (or to be played) by the output device in <Media Link Group>",
];

const TELEPHONY_HELP: &[&str] = &[
    "Help: TELEPHONY commands:",
    "Help:  TELEPHONY ? Help for these commands",
    "Help:  TELEPHONY CLEAR_DIVERSION - Command the telephony device to clear any diversion",
    "Help:  TELEPHONY DIVERT - Set a diversion for the telephony device",
    "Help:  TELEPHONY ISOLATE_SECONDARY_OUTLET - Set the isolation mode for the telephony device",
    "Help:  TELEPHONY RECALL_LAST_NUMBER_REQUEST - Request a last number recall from the telephony device",
    "Help:  TELEPHONY REJECT_INCOMING_CALL - Command the telephony device to reject the incoming call",
];

/// Default bound for the TLS pre-handshake accept (matches the existing
/// 10s per-write deadlines). A stalled pre-handshake connection must not
/// hold a 64-slot semaphore permit forever.
pub const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Protection class used by physical PP SAVE.
///
/// C-Gate 3.4 `lP.a(Param, ...)` promotes a `factory` field of Type `bit` to
/// its internal class 14, which the save loop writes with the ordinary tagged
/// STORE; only non-bit `factory` fields and every `special` field are
/// skipped. Treat a factory bit as `none` so its staged edit is not dropped.
fn save_protection(param: &unitspec::SpecParam) -> String {
    let protection = param
        .get("Protection")
        .unwrap_or("none")
        .trim()
        .to_ascii_lowercase();
    if protection == "factory"
        && param
            .get("Type")
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("bit"))
    {
        "none".to_string()
    } else {
        protection
    }
}

fn paged_programming(param: &unitspec::SpecParam) -> PagedProgramming {
    if param
        .get("ProgramMethod")
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("ncc")
    {
        PagedProgramming::Ncc
    } else {
        PagedProgramming::Paged
    }
}

/// Native OEM dialect for a memory parameter. Methods without a narrower
/// C-Gate limit keep the eDLT block used by the generic memory reader.
fn oem_programming(param: &unitspec::SpecParam) -> OemProgramming {
    match param
        .get("ProgramMethod")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "giu" => OemProgramming::Giu,
        "sgiu" => OemProgramming::Sgiu,
        "dali" => OemProgramming::Dali,
        _ => OemProgramming::Edlt,
    }
}

fn goc_programming(param: &unitspec::SpecParam) -> Option<GocProgramming> {
    match param
        .get("ProgramMethod")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "goc" => Some(GocProgramming::Goc),
        "gocbyt" => Some(GocProgramming::GocByt),
        "goc2" => Some(GocProgramming::Goc2),
        _ => None,
    }
}

mod legacy;
#[cfg(test)]
mod tests;

/// Durable database only. Connections, locks, staged PP sessions and observed
/// bus levels are deliberately excluded and cannot masquerade as live on boot.
#[derive(Serialize, Deserialize, PartialEq)]
struct Database {
    version: u32,
    projects: HashMap<String, Project>,
    db_fields: HashMap<String, String>,
    #[serde(default)]
    unit_documents: HashMap<String, String>,
    #[serde(default)]
    unit_pp_fields: HashMap<String, std::collections::BTreeSet<String>>,
    #[serde(default)]
    unit_pp_values: HashMap<String, std::collections::BTreeMap<String, String>>,
    /// Set after the configured project's unit templates and DLT metadata
    /// have been admitted. Older durable databases are upgraded once.
    #[serde(default)]
    imported_project_metadata: bool,
    #[serde(default)]
    saved_project_group_dlt_labels_complete: bool,
    #[serde(default)]
    db_xml_extras: HashMap<String, crate::DbXmlExtras>,
    // Persist unordered server sets in lexical order so an otherwise
    // unchanged database is byte-stable across save/restart cycles.
    objects: std::collections::BTreeSet<String>,
    known_oids: std::collections::BTreeSet<String>,
    db_levels: HashMap<String, DbLevel>,
    #[serde(default)]
    db_pending: HashMap<String, crate::DbPendingObject>,
    config_values: HashMap<String, String>,
    scene_snapshots: HashMap<String, Vec<(String, u8)>>,
    database_files: HashMap<String, Project>,
    /// Last PROJECT SAVE image per project. `None` marks a repository from
    /// before saved images existed; its projects are then treated as saved.
    #[serde(default)]
    saved_projects: Option<HashMap<String, crate::SavedProjectImage>>,
    #[serde(default)]
    database_file_unit_documents: HashMap<String, HashMap<String, String>>,
    #[serde(default)]
    database_file_unit_pp_fields:
        HashMap<String, HashMap<String, std::collections::BTreeSet<String>>>,
    #[serde(default)]
    database_file_unit_pp_values:
        HashMap<String, HashMap<String, std::collections::BTreeMap<String, String>>>,
    #[serde(default)]
    database_file_db_xml_extras: HashMap<String, HashMap<String, crate::DbXmlExtras>>,
    #[serde(default)]
    database_file_db_fields: HashMap<String, HashMap<String, String>>,
    #[serde(default)]
    database_file_objects: HashMap<String, std::collections::BTreeSet<String>>,
    #[serde(default)]
    database_file_db_levels: HashMap<String, Vec<DbLevel>>,
    #[serde(default)]
    database_file_db_pending: HashMap<String, Vec<crate::DbPendingObject>>,
    file_store: HashMap<String, Vec<u8>>,
    #[serde(default)]
    file_modified: HashMap<String, i64>,
    #[serde(default)]
    dali_saved_sessions: HashMap<String, serde_json::Value>,
    #[serde(default = "crate::access::default_access_entries")]
    access_entries: Vec<AccessEntry>,
    #[serde(default)]
    access_admission_enforced: bool,
    #[serde(default)]
    access_snapshots: HashMap<String, Vec<AccessEntry>>,
    #[serde(default)]
    access_snapshot_admission: HashMap<String, bool>,
}

#[cfg(test)]
thread_local! {
    static REPOSITORY_SNAPSHOTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl Database {
    fn from_server(s: &Server) -> Self {
        #[cfg(test)]
        REPOSITORY_SNAPSHOTS.with(|count| count.set(count.get() + 1));
        // Network retries are live command state. Normalize the cloned
        // projects before durable comparison and serialization so SET does
        // not cause an atomic database rewrite or survive daemon restart.
        let mut projects = s.projects.clone();
        let mut database_files = s.database_files.clone();
        for project in projects.values_mut().chain(database_files.values_mut()) {
            Server::reset_project_retries(project);
            // An empty OID marks the non-durable configured-interface shell
            // retained after DBNEW.  Native keeps that runtime connection
            // outside the blank tag database; omit it from the repository.
            project
                .networks
                .retain(|_, network| !network.oid.is_empty());
        }
        Self {
            version: 1,
            projects,
            db_fields: s.db_fields.clone(),
            unit_documents: s.unit_documents.clone(),
            unit_pp_fields: s.unit_pp_fields.clone(),
            unit_pp_values: s.unit_pp_values.clone(),
            imported_project_metadata: true,
            saved_project_group_dlt_labels_complete: s.saved_project_group_dlt_labels_complete,
            db_xml_extras: s.db_xml_extras.clone(),
            objects: s.objects.iter().cloned().collect(),
            known_oids: s.known_oids.iter().cloned().collect(),
            db_levels: s.db_levels.clone(),
            db_pending: s.db_pending.clone(),
            config_values: s.config_values.clone(),
            scene_snapshots: s.scene_snapshots.clone(),
            database_files,
            saved_projects: Some(s.saved_projects.clone()),
            database_file_unit_documents: s.database_file_unit_documents.clone(),
            database_file_unit_pp_fields: s.database_file_unit_pp_fields.clone(),
            database_file_unit_pp_values: s.database_file_unit_pp_values.clone(),
            database_file_db_xml_extras: s.database_file_db_xml_extras.clone(),
            database_file_db_fields: s.database_file_db_fields.clone(),
            database_file_objects: s.database_file_objects.clone(),
            database_file_db_levels: s.database_file_db_levels.clone(),
            database_file_db_pending: s.database_file_db_pending.clone(),
            file_store: s.file_store.clone(),
            file_modified: s.file_modified.clone(),
            dali_saved_sessions: s.dali_saved_sessions.clone(),
            access_entries: s.access_entries.clone(),
            access_admission_enforced: s.access_admission_enforced,
            access_snapshots: s.access_snapshots.clone(),
            access_snapshot_admission: s.access_snapshot_admission.clone(),
        }
    }

    fn restore(mut self, s: &mut Server) -> io::Result<bool> {
        if self.version != 1 {
            return Err(io::Error::other("unsupported C-Gate database version"));
        }
        let original_known_oids = self.known_oids.clone();
        let mut used_oids = self.known_oids.iter().cloned().collect::<HashSet<_>>();
        // Project identities belong to their existing envelope, including
        // internally saved incomplete graphs. Derive their global index from
        // that owner rather than requiring an older snapshot's index to have
        // already listed it. Archive/image tables use relative envelope keys.
        for project in self.projects.values() {
            if let Some(oid) = self
                .db_xml_extras
                .get(&Server::unit_document_key(
                    &project.name,
                    crate::native_archive::ENVELOPE_KEY,
                ))
                .and_then(|extras| extras.attributes.get("project-oid"))
            {
                used_oids.insert(oid.clone());
                self.objects.insert(format!("!{oid}"));
            }
        }
        for extras in self.database_file_db_xml_extras.values() {
            if let Some(oid) = extras
                .get(crate::native_archive::ENVELOPE_KEY)
                .and_then(|extras| extras.attributes.get("project-oid"))
            {
                used_oids.insert(oid.clone());
            }
        }
        for image in self.saved_projects.iter().flat_map(HashMap::values) {
            if let Some(oid) = image
                .tables
                .db_xml_extras
                .get(crate::native_archive::ENVELOPE_KEY)
                .and_then(|extras| extras.attributes.get("project-oid"))
            {
                used_oids.insert(oid.clone());
            }
        }
        for project in self.projects.values().chain(self.database_files.values()) {
            used_oids.extend(Server::tag_network_oids(project));
            for network in project.networks.values() {
                if !network.oid.is_empty() {
                    used_oids.insert(network.oid.clone());
                }
                if !network.interface_oid.is_empty() {
                    used_oids.insert(network.interface_oid.clone());
                }
                used_oids.extend(network.units.values().map(|unit| unit.oid.clone()));
            }
        }
        used_oids.extend(self.db_levels.values().map(|level| level.oid.clone()));
        used_oids.extend(self.db_pending.values().map(|object| object.oid.clone()));
        used_oids.extend(
            self.database_file_db_levels
                .values()
                .flatten()
                .map(|level| level.oid.clone()),
        );
        used_oids.extend(
            self.database_file_db_pending
                .values()
                .flatten()
                .map(|object| object.oid.clone()),
        );
        for image in self.saved_projects.iter().flat_map(HashMap::values) {
            used_oids.extend(Server::tag_network_oids(&image.project));
            for network in image.project.networks.values() {
                used_oids.insert(network.oid.clone());
                used_oids.insert(network.interface_oid.clone());
                used_oids.extend(network.units.values().map(|unit| unit.oid.clone()));
            }
            used_oids.extend(image.tables.db_levels.iter().map(|level| level.oid.clone()));
            used_oids.extend(
                image
                    .tables
                    .db_pending
                    .iter()
                    .map(|object| object.oid.clone()),
            );
        }
        used_oids.remove("");
        let migrated_oid_index = used_oids.len() != original_known_oids.len()
            || used_oids
                .iter()
                .any(|oid| !original_known_oids.contains(oid));
        for oid in &used_oids {
            reserve_restored_oid(oid);
        }
        let mut migrated_network_oids = self.projects.values().any(|project| {
            project.networks.values().any(|network| {
                !network.oid.is_empty() && !original_known_oids.contains(&network.oid)
                    || !network.interface_oid.is_empty()
                        && !original_known_oids.contains(&network.interface_oid)
            })
        });
        for project in self
            .projects
            .values_mut()
            .chain(self.database_files.values_mut())
        {
            for network in project.networks.values_mut() {
                if network.oid.is_empty() {
                    loop {
                        let oid = fresh_oid();
                        if used_oids.insert(oid.clone()) {
                            network.oid = oid;
                            migrated_network_oids = true;
                            break;
                        }
                    }
                }
                if network.interface_oid.is_empty() {
                    loop {
                        let oid = fresh_oid();
                        if used_oids.insert(oid.clone()) {
                            network.interface_oid = oid;
                            migrated_network_oids = true;
                            break;
                        }
                    }
                }
            }
        }
        s.projects = self.projects;
        s.db_fields = self.db_fields;
        s.unit_documents = self.unit_documents;
        s.unit_pp_fields = self.unit_pp_fields;
        s.unit_pp_values = self.unit_pp_values;
        s.saved_project_group_dlt_labels_complete = self.saved_project_group_dlt_labels_complete;
        s.db_xml_extras = self.db_xml_extras;
        s.objects = self.objects.into_iter().collect();
        // Network OIDs are first-class database identities. Legacy state did
        // not list them in known_oids, so use the union assembled above for
        // both migrated and already-populated network records.
        s.known_oids = used_oids;
        s.db_levels = self.db_levels;
        s.db_pending = self.db_pending;
        s.config_values = self.config_values;
        s.scene_snapshots = self.scene_snapshots;
        s.database_files = self.database_files;
        s.database_file_unit_documents = self.database_file_unit_documents;
        s.database_file_unit_pp_fields = self.database_file_unit_pp_fields;
        s.database_file_unit_pp_values = self.database_file_unit_pp_values;
        s.database_file_db_xml_extras = self.database_file_db_xml_extras;
        s.database_file_db_fields = self.database_file_db_fields;
        s.database_file_objects = self.database_file_objects;
        s.database_file_db_levels = self.database_file_db_levels;
        s.database_file_db_pending = self.database_file_db_pending;
        s.file_store = self.file_store;
        s.file_modified = self.file_modified;
        s.dali_saved_sessions = self.dali_saved_sessions;
        s.access_entries = self.access_entries;
        s.access_admission_enforced = self.access_admission_enforced;
        s.access_snapshots = self.access_snapshots;
        s.access_snapshot_admission = self.access_snapshot_admission;
        let images_missing = self.saved_projects.is_none();
        match self.saved_projects {
            Some(images) => s.saved_projects = images,
            None => s.mark_all_projects_saved(),
        }
        Ok(migrated_network_oids || migrated_oid_index || images_missing)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        repository_io::save(path, self)
    }
}

/// PP objects are owned by a command connection, but queued PROGRAMMER work
/// continues on a detached worker after its accepting command returns. Clones
/// therefore share this small ownership index: PP_END/PP_UNLOCK performed by
/// the worker must be visible to the live connection, and disconnect cleanup
/// must invalidate the worker's view before it can issue another operation.
#[derive(Clone, Default)]
struct ProgrammingNames(Arc<std::sync::Mutex<HashSet<String>>>);

impl ProgrammingNames {
    fn with<R>(&self, operation: impl FnOnce(&mut HashSet<String>) -> R) -> R {
        let mut names = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        operation(&mut names)
    }

    fn contains(&self, name: &str) -> bool {
        self.with(|names| names.contains(name))
    }

    fn insert(&self, name: String) {
        self.with(|names| {
            names.insert(name);
        });
    }

    fn remove(&self, name: &str) {
        self.with(|names| {
            names.remove(name);
        });
    }

    fn retain(&self, mut keep: impl FnMut(&String) -> bool) {
        self.with(|names| names.retain(|name| keep(name)));
    }

    fn take(&self) -> HashSet<String> {
        self.with(std::mem::take)
    }
}

/// State private to one command connection.
#[derive(Clone, Default)]
pub struct ClientState {
    current: Option<String>,
    /// The startup-only `project.default` selection is applied once per
    /// connection (and once on first dispatch for embedded callers).
    project_default_applied: bool,
    locks: ProgrammingNames,
    sessions: ProgrammingNames,
    /// Native-style command-session identifier assigned by the TCP/TLS
    /// listener. Direct `Service::handle` callers have no command session.
    command_session: Option<u64>,
    /// Session-local subscriptions to the four native deploy-queue event
    /// channels. The catalogue is fixed by C-Gate 3.4; delivery is populated
    /// only by implemented queue operations, never synthetic bus events.
    event_channels: HashSet<String>,
    /// Canonical objects locked by this connection. This index makes cleanup
    /// exact on disconnect, LOGIN and LOGOUT without scanning another
    /// connection's locks.
    advisory_locks: HashSet<String>,
    /// Direct `Service::handle` callers have no command-session id. Allocate
    /// one disjoint high-range owner lazily so their locks still conflict
    /// correctly during unit and embedded use.
    advisory_identity: Option<u64>,
    /// Session-local mutation flag for the optional recovery-token gate.
    /// A correct one-token recovery LOGIN or a Clipsal/Max native user LOGIN
    /// sets it; LOGOUT or a failed gated login clears it. It is never
    /// consulted when no auth file is configured.
    authenticated: bool,
    /// Consecutive failed LOGIN attempts on this connection (saturating).
    /// Recorded for future rate-limiting; no cap is enforced in this slice.
    login_attempts: u32,
    /// Current native ACCESS level. `None` means it has not yet been derived
    /// from the connection's local/peer addresses.
    access_level: Option<CgateAccessLevel>,
    /// An explicitly unmatched peer admitted only so the configured recovery
    /// token can repair address policy. All non-session commands stay closed
    /// until the one-token LOGIN succeeds.
    recovery_only: bool,
    local_address: Option<std::net::IpAddr>,
    remote_address: Option<std::net::IpAddr>,
    /// A macro may not invoke another macro on the same command session.
    macro_active: bool,
    /// Critical operations require a second command on the same session.
    pending_exit: Option<crate::ExitRequest>,
}

type PendingLightingRamps = HashMap<(u8, u8), (u64, oneshot::Sender<()>)>;

/// Event transport selected from durable CONFIG once when the daemon starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StartupEventTransport {
    Server { port: u16 },
    Socket { host: String, port: u16 },
    Disabled { reason: String },
}

/// Read-only load/config change port selected from durable CONFIG at startup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StartupChangePort {
    Server { port: u16 },
    Disabled { reason: String },
}

/// Startup change-port settings sampled once, like native `CGateManager` and
/// `BA`/`BL` static state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartupChangePorts {
    pub load_change: StartupChangePort,
    pub config_change: StartupChangePort,
    pub load_change_buffer_size: usize,
    pub ccp_display_oids: bool,
    pub ccp_display_state: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChangePortKind {
    LoadChange,
    ConfigChange,
}

impl ChangePortKind {
    fn label(self) -> &'static str {
        match self {
            Self::LoadChange => "load change",
            Self::ConfigChange => "config change",
        }
    }

    fn is_load_change(self) -> bool {
        matches!(self, Self::LoadChange)
    }
}

/// Startup sampling for normal-operation background jobs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartupBackground {
    pub state_interval: Option<Duration>,
    pub sync_time: Option<Duration>,
    pub report_new_objects: bool,
    pub clock_master: bool,
    pub clock_master_primary: bool,
    pub clock_update_interval: Duration,
}

fn startup_change_port(
    enabled: bool,
    saved: &str,
    name: &str,
    default_port: u16,
) -> StartupChangePort {
    if !enabled {
        return StartupChangePort::Disabled {
            reason: format!("disabled by saved CONFIG use-{name}"),
        };
    }
    match saved.trim().parse::<i64>() {
        Ok(port) if (0..=u16::MAX as i64).contains(&port) => {
            StartupChangePort::Server { port: port as u16 }
        }
        Ok(_) => StartupChangePort::Disabled {
            reason: format!("saved CONFIG {name} is not a valid TCP port: {saved}"),
        },
        Err(_) => StartupChangePort::Server { port: default_port },
    }
}

fn network_state_label(state: NetworkState) -> &'static str {
    match state {
        NetworkState::Closed => "closed",
        NetworkState::Open => "open",
        NetworkState::Syncing => "syncing",
        NetworkState::Ok => "ok",
    }
}

fn oid_or_null(value: &str) -> &str {
    if value.is_empty() {
        "null"
    } else {
        value
    }
}

/// One real, explicitly selected C-Bus network, shared with the MQTT gateway.
pub struct Service {
    model: Mutex<Server>,
    /// Native CONFIG marks these global options effective on restart. Capture
    /// durable values once, after loading the repository, so CONFIG SET/LOAD
    /// cannot silently reconfigure a running listener.
    command_show_responses: bool,
    command_show_time: bool,
    event_millis: bool,
    /// Native `event.display-oids`, sampled at startup like `event-millis`.
    event_display_oids: bool,
    startup_event_transport: StartupEventTransport,
    startup_change_ports: StartupChangePorts,
    startup_background: StartupBackground,
    background_started: OnceLock<()>,
    /// The native e+ selector samples this global value at startup, despite
    /// CONFIG INFO describing the parameter as effective immediately.
    global_event_level: u8,
    /// Native 3.4 fails during startup on a nonnumeric value and never opens
    /// its command listener. cmqttd keeps MQTT/PCI running and skips its
    /// optional C-Gate listener for this one bounded configuration failure.
    global_event_level_invalid: bool,
    heartbeat_interval: Option<Duration>,
    heartbeat_started: OnceLock<()>,
    /// Native C-Gate snapshots this global key at startup.  Project presence
    /// is checked when each session opens, so loading the originally named
    /// project later can activate it without resampling a same-process SET.
    startup_project_default: Option<String>,
    /// An explicitly stored startup `project.start` samples durable project names once.
    /// This runtime view records which named projects were started or later
    /// loaded; CONFIG SET/LOAD cannot alter it in the current process. The
    /// configured bridge project remains independently owned by MQTT/PCI.
    startup_projects: Option<Mutex<BTreeMap<String, bool>>>,
    pci: RwLock<Arc<PciClient>>,
    /// Replacement epoch for operations that build a live snapshot outside
    /// the model lock. A reconnect invalidates every in-flight snapshot.
    pci_generation: AtomicU64,
    next_physical_pp_attempt: AtomicU64,
    /// Serializes PCI replacement with the final generation check and commit.
    pci_generation_gate: Mutex<()>,
    project: String,
    network: u8,
    state_path: PathBuf,
    /// Durable physical move journal beside `state_path`; see
    /// [`move_journal`].
    move_journal_dir: PathBuf,
    events: broadcast::Sender<String>,
    /// Native `BA` config-change rows are separate from `SysEvent`; command
    /// connections with a `c` event level and the config-change port observe
    /// this stream. Load-change (`#s#`) rows use the shared `events` stream.
    config_events: broadcast::Sender<String>,
    observed_labels: Mutex<ObservedLabels>,
    measurement_state: Mutex<HashMap<(u8, u8), Option<MeasurementObservation>>>,
    dali_state: Mutex<dali_specialized::DaliState>,
    command_sessions: Mutex<CommandSessions>,
    /// Native advisory LOCK/UNLOCK ownership, separate from PP locks and from
    /// the durable database. Entries are released at session boundaries.
    advisory_locks: Mutex<HashMap<String, u64>>,
    next_advisory_identity: AtomicU64,
    /// Unique names for temporary PP/DALI resources owned by one queued
    /// PROGRAMMER instruction. These resources remain volatile like the
    /// native PROGRAMMER registry and are never written to the database.
    next_programmer_identity: AtomicU64,
    deploy_worker: std::sync::Mutex<DeployWorker>,
    // Serialize command intents without preventing readback/event processing.
    commands: Mutex<()>,
    /// One cancellable final read per direct Lighting group. A later command
    /// to that group supersedes its pending ramp; other groups in the same
    /// status block retain their own completion deadlines.
    pending_lighting_ramps: Mutex<PendingLightingRamps>,
    next_lighting_ramp_timer: AtomicU64,
    /// SHA-256 digest of the optional recovery LOGIN token. `None` (unset)
    /// means the additional mutation gate is dormant while native ACCESS
    /// LOGIN/LOGOUT remain available. Set once at startup from
    /// `--cgate-auth-file` via [`Service::set_auth_token_hash`].
    auth_token_hash: OnceLock<[u8; 32]>,
    /// Endpoint already owned by cmqttd. PORT PROBE must reject it instead
    /// of disrupting the daemon's shared PCI connection.
    port_endpoint: OnceLock<Endpoint>,
    shutdown: broadcast::Sender<()>,
    ci_errors: Mutex<std::collections::VecDeque<u16>>,
    ci_samples: Mutex<HashMap<(u8, u8), Vec<u8>>>,
    ci_group_values: Mutex<HashMap<(u8, u8, u8), i32>>,
    restart: broadcast::Sender<()>,
    spam_sessions: Arc<Mutex<SpamSessions>>,
    audit_log: Mutex<VecDeque<AuditRecord>>,
}

struct AuditRecord {
    timestamp: i64,
    command: String,
}

#[derive(Default)]
struct SpamSessions {
    next_id: u64,
    sessions: BTreeMap<u64, SpamSession>,
}

struct SpamSession {
    kind: &'static str,
    network: u8,
    interval_ms: u64,
    maximum: Option<u64>,
    current: Arc<AtomicU64>,
    started: String,
    cancel: tokio::sync::watch::Sender<bool>,
}

#[derive(Clone, Serialize)]
struct LabelObservation {
    sequence: u64,
    direction: String,
    source_unit: Option<u8>,
    application: u8,
    payload_hex: String,
}

#[derive(Default)]
struct ObservedLabels {
    next_sequence: u64,
    observations: VecDeque<LabelObservation>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InstructionOutcome {
    Completed,
    Failed,
    Interrupted,
}

/// The single native-style deployment worker and the connection snapshot
/// (PP lock/session ownership) captured when each task group was queued.
#[derive(Default)]
struct DeployWorker {
    running: bool,
    clients: HashMap<u64, ClientState>,
    /// The connection that issued each ADD_INSTRUCTION, by (programmer
    /// serial, instruction id).
    instruction_clients: HashMap<(u64, u64), ClientState>,
    /// Only an accepted explicit RETRY authorizes a fresh LOAD before replay.
    retries: HashSet<u64>,
}

/// Exact admission and commit witnesses for an asynchronous physical LOAD.
#[derive(Default)]
struct PpLoadObservation {
    expected: Option<crate::PpSession>,
    committed: Option<crate::PpSession>,
}

/// Prefix of a private broadcast carrying one PROGRAMMER instruction reply
/// line for exactly one command session. It is never delivered verbatim.
const PROGRAMMER_REPLY_MARKER: &str = "\u{0}programmer-reply ";

#[derive(Clone, Copy)]
struct MeasurementObservation {
    data: MeasurementData,
    observed_at: Instant,
}

#[derive(Clone)]
struct CommandSession {
    origin: String,
    connected_at: String,
    tag: Option<String>,
}

#[derive(Serialize)]
struct NacTagRow {
    address: String,
    cbustagmap: NacTagMap,
}

#[derive(Serialize)]
struct NacTagMap {
    #[serde(skip_serializing_if = "Option::is_none")]
    node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subgroup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<Vec<NacLevelRow>>,
}

#[derive(Serialize)]
struct NacLevelRow {
    value: u8,
    text: String,
}

#[derive(Serialize)]
struct EventChannelDescriptor<'a> {
    name: &'a str,
    description: &'a str,
}

/// Live command sessions are endpoint state, not durable C-Gate database
/// state. Native C-Gate allocates odd-numbered `cmdN` identifiers to command
/// connections (the intervening identifiers belong to its other interfaces),
/// so this service preserves that externally visible sequence shape.
struct CommandSessions {
    next_id: u64,
    sessions: BTreeMap<u64, CommandSession>,
}

impl Default for CommandSessions {
    fn default() -> Self {
        let mut sessions = BTreeMap::new();
        sessions.insert(
            1,
            CommandSession {
                origin: "internal".to_string(),
                connected_at: Local::now().format("%Y%m%d-%H%M%S").to_string(),
                tag: Some("Console".to_string()),
            },
        );
        Self {
            // Native C-Gate reports cmd1 as its internal Console session.
            // Keep the compatibility row even though cmqttd has no interactive
            // console; external command connections still begin at cmd3.
            next_id: 3,
            sessions,
        }
    }
}

impl CommandSessions {
    fn register(&mut self, origin: String) -> u64 {
        loop {
            let id = self.next_id;
            self.next_id = self.next_id.checked_add(2).unwrap_or(3);
            if let std::collections::btree_map::Entry::Vacant(slot) = self.sessions.entry(id) {
                slot.insert(CommandSession {
                    origin,
                    connected_at: Local::now().format("%Y%m%d-%H%M%S").to_string(),
                    tag: None,
                });
                return id;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ClockSummary {
    address: u8,
    enabled: bool,
    active: bool,
    burden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ConfigObject {
    Global,
    Project(String),
    Network { project: String, network: u8 },
}

impl ConfigObject {
    fn accepts(&self, parameter: &ConfigParameter) -> bool {
        match self {
            Self::Global => true,
            Self::Project(_) => parameter.scope != ConfigScope::Global,
            Self::Network { .. } => parameter.scope == ConfigScope::Network,
        }
    }
}

fn config_component(value: &str) -> String {
    hex::encode(value.as_bytes())
}

fn config_global_prefix() -> String {
    format!("{CONFIG_KEY_PREFIX}active/global/")
}

fn config_project_prefix(project: &str) -> String {
    format!(
        "{CONFIG_KEY_PREFIX}active/project/{}/",
        config_component(project)
    )
}

fn config_network_prefix(project: &str, network: u8) -> String {
    format!(
        "{CONFIG_KEY_PREFIX}active/network/{}/{network}/",
        config_component(project)
    )
}

fn config_key(target: &ConfigObject, name: &str) -> String {
    match target {
        ConfigObject::Global => format!("{}{name}", config_global_prefix()),
        ConfigObject::Project(project) => {
            format!("{}{name}", config_project_prefix(project))
        }
        ConfigObject::Network { project, network } => {
            format!("{}{name}", config_network_prefix(project, *network))
        }
    }
}

fn config_global_value(model: &Server, parameter: &ConfigParameter) -> String {
    model
        .config_values
        .get(&config_key(&ConfigObject::Global, parameter.name))
        .cloned()
        .unwrap_or_else(|| parameter.default.to_string())
}

fn config_project_value(model: &Server, project: &str, parameter: &ConfigParameter) -> String {
    model
        .config_values
        .get(&config_key(
            &ConfigObject::Project(project.to_string()),
            parameter.name,
        ))
        .cloned()
        .unwrap_or_else(|| config_global_value(model, parameter))
}

fn config_object_value(
    model: &Server,
    target: &ConfigObject,
    parameter: &ConfigParameter,
) -> Result<String, &'static str> {
    match target {
        ConfigObject::Global => Ok(config_global_value(model, parameter)),
        ConfigObject::Project(project) => Ok(config_project_value(model, project, parameter)),
        ConfigObject::Network {
            project,
            network: _,
        } => {
            if parameter.scope == ConfigScope::Global {
                return Err("Property name cannot be found in the project.");
            }
            Ok(model
                .config_values
                .get(&config_key(target, parameter.name))
                .cloned()
                .unwrap_or_else(|| config_project_value(model, project, parameter)))
        }
    }
}

fn enable_state_key(project: &str, network: u8, variable: u8) -> String {
    format!(
        "{ENABLE_STATE_PREFIX}{}/{network}/{variable}",
        hex::encode(project.as_bytes())
    )
}

fn enable_save_state_enabled(model: &Server, project: &str, network: u8) -> bool {
    config_parameter("enable.save-state")
        .and_then(|parameter| {
            config_object_value(
                model,
                &ConfigObject::Network {
                    project: project.to_string(),
                    network,
                },
                parameter,
            )
            .ok()
        })
        .is_some_and(|value| value.eq_ignore_ascii_case("yes"))
}

fn persist_enable_state(
    model: &mut Server,
    project: &str,
    network: u8,
    variable: u8,
    value: u8,
) -> bool {
    if !enable_save_state_enabled(model, project, network) {
        return false;
    }
    let key = enable_state_key(project, network, variable);
    let new_value = value.to_string();
    if model.config_values.get(&key) == Some(&new_value) {
        return false;
    }
    model.config_values.insert(key, new_value);
    true
}

fn remove_enable_state(model: &mut Server, project: &str, network: u8, variable: u8) -> bool {
    model
        .config_values
        .remove(&enable_state_key(project, network, variable))
        .is_some()
}

fn restore_enable_state(model: &mut Server, project: &str, network: u8) {
    if !enable_save_state_enabled(model, project, network) {
        return;
    }
    let prefix = format!(
        "{ENABLE_STATE_PREFIX}{}/{network}/",
        hex::encode(project.as_bytes())
    );
    let entries = model
        .config_values
        .iter()
        .filter_map(|(key, value)| {
            let variable = key.strip_prefix(&prefix)?.parse::<u8>().ok()?;
            let value = value.parse::<u8>().ok()?;
            Some((variable, value))
        })
        .collect::<Vec<_>>();
    if let Some(network) = model
        .projects
        .get_mut(project)
        .and_then(|project| project.networks.get_mut(&network))
    {
        for (variable, value) in entries {
            network.levels.insert((203, variable), value);
        }
    }
}

fn restore_all_enable_states(model: &mut Server) {
    let targets = model
        .projects
        .iter()
        .flat_map(|(project, record)| {
            record
                .networks
                .keys()
                .map(move |network| (project.clone(), *network))
        })
        .collect::<Vec<_>>();
    for (project, network) in targets {
        restore_enable_state(model, &project, network);
    }
}

fn config_legacy_value(
    model: &Server,
    current: Option<&str>,
    parameter: &ConfigParameter,
) -> String {
    if parameter.scope != ConfigScope::Global {
        if let Some(project) = current {
            return config_project_value(model, project, parameter);
        }
    }
    config_global_value(model, parameter)
}

fn config_help(tag: &str) -> Response {
    let mut rows = CONFIG_HELP
        .iter()
        .map(|line| (*line).to_string())
        .collect::<Vec<_>>();
    let final_text = format!("101 {}", rows.pop().expect("CONFIG help is nonempty"));
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text,
        status: 101,
    }
}

fn config_payload_response(tag: &str, status: u16, mut rows: Vec<String>) -> Response {
    let final_row = rows.pop().expect("CONFIG payload response is nonempty");
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text: format!("{status} {final_row}"),
        status,
    }
}

fn config_status_response(tag: &str, mut rows: Vec<(u16, String)>) -> Response {
    let (status, final_row) = rows.pop().expect("CONFIG status response is nonempty");
    Response {
        tag: tag.to_string(),
        lines: rows
            .into_iter()
            .map(|(code, row)| {
                if code == status {
                    row
                } else {
                    format!("{code}-{row}")
                }
            })
            .collect(),
        final_text: format!("{status} {final_row}"),
        status,
    }
}

fn config_remaining_value(body: &str, tokens: usize) -> String {
    let bytes = body.as_bytes();
    let mut offset = 0;
    for _ in 0..tokens {
        while offset < bytes.len() && bytes[offset].is_ascii_whitespace() {
            offset += 1;
        }
        while offset < bytes.len() && !bytes[offset].is_ascii_whitespace() {
            offset += 1;
        }
    }
    while offset < bytes.len() && bytes[offset].is_ascii_whitespace() {
        offset += 1;
    }
    // Command.remainingArgsAsDequotedString removes quote delimiters across
    // the entire remaining tail, rather than requiring one pair to wrap the
    // complete value. Thus `"a b" ignored` becomes `a b ignored`.
    let mut value = String::with_capacity(body.len() - offset);
    let mut chars = body[offset..].chars();
    while let Some(character) = chars.next() {
        match character {
            '"' => {}
            '\\' => match chars.clone().next() {
                Some(next @ ('\\' | '"' | ' ')) => {
                    chars.next();
                    value.push(next);
                }
                _ => value.push('\\'),
            },
            _ => value.push(character),
        }
    }
    value
}

fn resolve_config_object(
    model: &Server,
    tag: &str,
    current: Option<&str>,
    object: &str,
) -> Result<ConfigObject, Response> {
    if object == "global" || object.eq_ignore_ascii_case("cgate") {
        return Ok(ConfigObject::Global);
    }
    if object == "project" {
        return current
            .filter(|project| model.projects.contains_key(*project))
            .map(|project| ConfigObject::Project(project.to_string()))
            .ok_or_else(|| err(tag, 440, "440 No object specified."));
    }

    let qualified = object.starts_with('/') || object.contains('/');
    let parts = object
        .trim_start_matches('/')
        .split('/')
        .collect::<Vec<_>>();
    if qualified {
        match parts.as_slice() {
            [project] => {
                return model
                    .projects
                    .contains_key(*project)
                    .then(|| ConfigObject::Project((*project).to_string()))
                    .ok_or_else(|| err(tag, 440, "440 No object specified."));
            }
            [project, network] => {
                let Some(project_model) = model.projects.get(*project) else {
                    return Err(err(tag, 440, "440 No object specified."));
                };
                let Ok(network) = network.parse::<u8>() else {
                    return Err(err(
                        tag,
                        401,
                        &format!("401 Bad object or device ID: {object} (Network not found)"),
                    ));
                };
                if !project_model.networks.contains_key(&network) {
                    return Err(err(
                        tag,
                        401,
                        &format!("401 Bad object or device ID: {object} (Network not found)"),
                    ));
                }
                return Ok(ConfigObject::Network {
                    project: (*project).to_string(),
                    network,
                });
            }
            [project, network, rest @ ..] => {
                let Some(project_model) = model.projects.get(*project) else {
                    return Err(err(tag, 440, "440 No object specified."));
                };
                let Some(network_address) = network.parse::<u8>().ok() else {
                    return Err(err(
                        tag,
                        401,
                        &format!("401 Bad object or device ID: {object} (Network not found)"),
                    ));
                };
                let Some(network_model) = project_model.networks.get(&network_address) else {
                    return Err(err(
                        tag,
                        401,
                        &format!("401 Bad object or device ID: {object} (Network not found)"),
                    ));
                };
                if let [kind, unit] = rest {
                    if kind.eq_ignore_ascii_case("p") {
                        let exists = unit.parse::<u8>().ok().is_some_and(|address| {
                            network_model.units.contains_key(&address)
                                || network_model.physical.contains_key(&address)
                        });
                        if !exists {
                            return Err(err(
                                tag,
                                401,
                                &format!("401 Bad object or device ID: {object} (Unit not found)"),
                            ));
                        }
                        return Err(err(tag, 440, "440 Not an object with config parameters."));
                    }
                }
                let normalized = format!("//{project}/{network_address}/{}", rest.join("/"));
                let exists = model.objects.contains(&normalized)
                    || model.db_fields.keys().any(|path| {
                        path == &normalized || path.starts_with(&format!("{normalized}/"))
                    });
                if exists {
                    return Err(err(tag, 440, "440 Not an object with config parameters."));
                }
                return Err(err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {object} (Object not found)"),
                ));
            }
            [] => {}
        }
    }

    if let (Some(project), Ok(network)) = (current, object.parse::<u8>()) {
        if model
            .projects
            .get(project)
            .is_some_and(|project| project.networks.contains_key(&network))
        {
            return Ok(ConfigObject::Network {
                project: project.to_string(),
                network,
            });
        }
    }
    Err(err(
        tag,
        401,
        &format!("401 Bad object or device ID: {object} (Network not found)"),
    ))
}

fn config_snapshot_prefix(kind: &str, identity: &str) -> String {
    format!(
        "{CONFIG_KEY_PREFIX}snapshot/{kind}/{}/",
        config_component(identity)
    )
}

fn save_config_snapshot(
    model: &mut Server,
    kind: &str,
    identity: &str,
    active_prefixes: &[String],
) {
    let snapshot_prefix = config_snapshot_prefix(kind, identity);
    model
        .config_values
        .retain(|key, _| !key.starts_with(&snapshot_prefix));
    let active = model
        .config_values
        .iter()
        .filter(|(key, _)| active_prefixes.iter().any(|prefix| key.starts_with(prefix)))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Vec<_>>();
    model
        .config_values
        .insert(format!("{snapshot_prefix}@present"), "1".to_string());
    for (key, value) in active {
        model.config_values.insert(
            format!("{snapshot_prefix}{}", hex::encode(key.as_bytes())),
            value,
        );
    }
}

fn load_config_snapshot(
    model: &mut Server,
    kind: &str,
    identity: &str,
    active_prefixes: &[String],
    allow_implicit_empty: bool,
) -> bool {
    let snapshot_prefix = config_snapshot_prefix(kind, identity);
    let present = model
        .config_values
        .contains_key(&format!("{snapshot_prefix}@present"));
    if !present && !allow_implicit_empty {
        return false;
    }
    let restored = model
        .config_values
        .iter()
        .filter_map(|(key, value)| {
            let encoded = key.strip_prefix(&snapshot_prefix)?;
            if encoded == "@present" {
                return None;
            }
            let decoded = hex::decode(encoded).ok()?;
            let active_key = String::from_utf8(decoded).ok()?;
            active_prefixes
                .iter()
                .any(|prefix| active_key.starts_with(prefix))
                .then(|| (active_key, value.clone()))
        })
        .collect::<Vec<_>>();
    model
        .config_values
        .retain(|key, _| !active_prefixes.iter().any(|prefix| key.starts_with(prefix)));
    model.config_values.extend(restored);
    true
}

fn config_info_statuses(
    model: &Server,
    current: Option<&str>,
    parameter: &ConfigParameter,
) -> Vec<(u16, String)> {
    // Native resolves INFO through the selected project's property set before
    // it consults the obsolete registration. Thus a global obsolete name is a
    // project-property miss while a project is selected, but a plain config
    // parameter miss with no selected project.
    if current.is_some() && parameter.scope == ConfigScope::Global {
        return vec![(
            408,
            "Operation failed: project property not found".to_string(),
        )];
    }
    if parameter.obsolete {
        return vec![(
            408,
            "Operation failed: config parameter not found".to_string(),
        )];
    }
    let value = if let Some(project) = current {
        config_project_value(model, project, parameter)
    } else {
        config_global_value(model, parameter)
    };
    vec![
        (304, format!("parameter={}", parameter.name)),
        (304, format!("value={value}")),
        (304, format!("description={}", parameter.description)),
        (304, format!("defaultValue={}", parameter.default)),
        (304, format!("scope={}", parameter.scope.as_str())),
        (304, format!("effective={}", parameter.effective)),
    ]
}

fn config_command(
    model: &mut Server,
    tag: &str,
    body: &str,
    words: &[&str],
    upper: &[String],
    current: Option<&str>,
) -> Response {
    if words.len() == 1 || upper.get(1).is_some_and(|word| word == "?") {
        return config_help(tag);
    }
    let sub = upper.get(1).map(String::as_str).unwrap_or("");
    match sub {
        "GET" => {
            let Some(name) = words.get(2) else {
                return err(tag, 400, "400 Syntax Error.");
            };
            if *name == "*" {
                let rows = CONFIG_PARAMETERS
                    .iter()
                    .filter(|parameter| parameter.listed)
                    .map(|parameter| {
                        format!(
                            "{}={}",
                            parameter.name,
                            config_legacy_value(model, current, parameter)
                        )
                    })
                    .collect();
                return config_payload_response(tag, 303, rows);
            }
            let Some(parameter) = config_parameter(name).filter(|parameter| !parameter.obsolete)
            else {
                return err(tag, 408, "408 Operation failed: config parameter not found");
            };
            config_payload_response(
                tag,
                303,
                vec![format!(
                    "{}={}",
                    parameter.name,
                    config_legacy_value(model, current, parameter)
                )],
            )
        }
        "INFO" => {
            let Some(name) = words.get(2) else {
                return err(tag, 400, "400 Syntax Error.");
            };
            let statuses = if *name == "*" {
                CONFIG_PARAMETERS
                    .iter()
                    .flat_map(|parameter| config_info_statuses(model, current, parameter))
                    .collect::<Vec<_>>()
            } else {
                let Some(parameter) = config_parameter(name) else {
                    return err(tag, 408, "408 Operation failed: config parameter not found");
                };
                config_info_statuses(model, current, parameter)
            };
            config_status_response(tag, statuses)
        }
        "SET" => {
            let Some(name) = words.get(2) else {
                return err(tag, 400, "400 Syntax Error.");
            };
            let Some(parameter) = config_parameter(name) else {
                return err(tag, 408, "408 Operation failed: config parameter not found");
            };
            if parameter.obsolete {
                return err(
                    tag,
                    408,
                    "408 Operation failed: Can't set an obsolete option.",
                );
            }
            let target = match (parameter.scope, current) {
                (ConfigScope::Global, _) | (_, None) => ConfigObject::Global,
                (_, Some(project)) => ConfigObject::Project(project.to_string()),
            };
            model.config_values.insert(
                config_key(&target, parameter.name),
                config_remaining_value(body, 3),
            );
            ok(tag, vec![], "200 OK.")
        }
        "OBGET" => {
            let Some(object) = words.get(2) else {
                return err(tag, 400, "400 Syntax Error: Missing parameter : <object>");
            };
            let Some(name) = words.get(3) else {
                return err(
                    tag,
                    400,
                    "400 Syntax Error: Missing parameter : <config-parameter>",
                );
            };
            let target = match resolve_config_object(model, tag, current, object) {
                Ok(target) => target,
                Err(response) => return response,
            };
            if *name == "*" {
                let rows = CONFIG_PARAMETERS
                    .iter()
                    .filter(|parameter| parameter.listed && target.accepts(parameter))
                    .filter_map(|parameter| {
                        config_object_value(model, &target, parameter)
                            .ok()
                            .map(|value| format!("{}={value}", parameter.name))
                    })
                    .collect::<Vec<_>>();
                return config_payload_response(tag, 303, rows);
            }
            let Some(parameter) = config_parameter(name).filter(|parameter| !parameter.obsolete)
            else {
                return err(tag, 408, "408 Operation failed: config parameter not found");
            };
            if !target.accepts(parameter) {
                // Native 3.4 sends no response for this branch. Returning 408
                // is an intentional liveness repair retained in capabilities.
                return err(tag, 408, "408 Operation failed: config parameter not found");
            }
            match config_object_value(model, &target, parameter) {
                Ok(value) => {
                    config_payload_response(tag, 303, vec![format!("{}={value}", parameter.name)])
                }
                Err(message) => err(tag, 408, &format!("408 Operation failed: {message}")),
            }
        }
        "OBSET" => {
            let Some(object) = words.get(2) else {
                return err(tag, 400, "400 Syntax Error: Missing parameter : <object>");
            };
            let Some(name) = words.get(3) else {
                return err(
                    tag,
                    400,
                    "400 Syntax Error: Missing parameter : <config-parameter>",
                );
            };
            let target = match resolve_config_object(model, tag, current, object) {
                Ok(target) => target,
                Err(response) => return response,
            };
            let Some(parameter) = config_parameter(name) else {
                return err(tag, 408, "408 Operation failed: config parameter not found");
            };
            if parameter.obsolete {
                return err(
                    tag,
                    408,
                    "408 Operation failed: Can't set an obsolete option.",
                );
            }
            let value = config_remaining_value(body, 4);
            let existing = match config_object_value(model, &target, parameter) {
                Ok(value) => value,
                Err(message) => return err(tag, 408, &format!("408 Operation failed: {message}")),
            };
            if existing == value {
                return err(
                    tag,
                    408,
                    "408 Operation failed: Config value is still the same.",
                );
            }
            model
                .config_values
                .insert(config_key(&target, parameter.name), value);
            ok(tag, vec![], "200 OK.")
        }
        "OBRESET" => {
            let Some(object) = words.get(2) else {
                return err(tag, 400, "400 Syntax Error: Missing parameter : <object>");
            };
            let target = match resolve_config_object(model, tag, current, object) {
                Ok(target) => target,
                Err(response) => return response,
            };
            if target == ConfigObject::Global {
                return err(tag, 440, "440 No object specified.");
            }
            let name = words.get(3).copied();
            if let Some(name) = name {
                let Some(parameter) = config_parameter(name) else {
                    return err(tag, 408, "408 Operation failed: config parameter not found");
                };
                if parameter.obsolete {
                    return err(
                        tag,
                        408,
                        "408 Operation failed: Can't reset an obsolete option.",
                    );
                }
            }
            match &target {
                ConfigObject::Project(project) => {
                    let project_prefix = config_project_prefix(project);
                    let network_prefix = format!(
                        "{CONFIG_KEY_PREFIX}active/network/{}/",
                        config_component(project)
                    );
                    model.config_values.retain(|key, _| {
                        let in_scope =
                            key.starts_with(&project_prefix) || key.starts_with(&network_prefix);
                        !in_scope || name.is_some_and(|name| !key.ends_with(&format!("/{name}")))
                    });
                }
                ConfigObject::Network { project, network } => {
                    let prefix = config_network_prefix(project, *network);
                    model.config_values.retain(|key, _| {
                        !key.starts_with(&prefix)
                            || name.is_some_and(|name| !key.ends_with(&format!("/{name}")))
                    });
                }
                ConfigObject::Global => unreachable!(),
            }
            ok(tag, vec![], "200 OK.")
        }
        "LOAD" | "SAVE" => {
            let Some(kind) = upper.get(2).map(String::as_str) else {
                return err(tag, 400, "400 Syntax Error.");
            };
            if !matches!(kind, "GLOBAL" | "PROJECT" | "ALL") {
                return err(tag, 400, "400 Syntax Error.");
            }
            let filename = words.get(3).copied();
            let mut statuses = Vec::new();
            if matches!(kind, "GLOBAL" | "ALL") {
                let identity = filename.unwrap_or("<default>");
                if sub == "SAVE" {
                    save_config_snapshot(model, "global", identity, &[config_global_prefix()]);
                } else if load_config_snapshot(
                    model,
                    "global",
                    identity,
                    &[config_global_prefix()],
                    filename.is_none(),
                ) {
                    statuses.push((200, "OK.".to_string()));
                } else {
                    statuses.push((
                        408,
                        format!(
                            "Operation failed: Global config load from {identity} failed:Config file not found"
                        ),
                    ));
                }
            }
            if matches!(kind, "PROJECT" | "ALL") {
                if let Some(project) = current.filter(|name| model.projects.contains_key(*name)) {
                    let prefixes = vec![
                        config_project_prefix(project),
                        format!(
                            "{CONFIG_KEY_PREFIX}active/network/{}/",
                            config_component(project)
                        ),
                    ];
                    if sub == "SAVE" {
                        save_config_snapshot(model, "project", project, &prefixes);
                    } else {
                        load_config_snapshot(model, "project", project, &prefixes, true);
                        statuses.push((200, "OK.".to_string()));
                    }
                } else {
                    statuses.push((408, "Operation failed: No project in use".to_string()));
                }
            }
            if sub == "SAVE" {
                // Native SAVE has one final success even after its project
                // branch emitted a 408 continuation.
                statuses.push((200, "OK.".to_string()));
            }
            config_status_response(tag, statuses)
        }
        _ => err(tag, 400, "400 Syntax Error."),
    }
}

fn patch_progress(patch: &pp_patch::ResolvedPatch, simulate: bool) -> Vec<String> {
    let mut lines = vec![
        format!(
            "120-PatchWrite: manifest {} version {} sha256 {} target {:02X}{}",
            patch.manifest_path,
            patch.manifest_version,
            patch.manifest_sha256,
            patch.target_version,
            if simulate { " (simulate)" } else { "" }
        ),
        "120-PatchWrite: patch disable".to_string(),
        "120-PatchWrite: setting patch version to $ff".to_string(),
        "120-PatchWrite: starting write".to_string(),
    ];
    for (index, block) in patch.blocks.iter().enumerate() {
        lines.push(format!(
            "120-PatchWrite: {} block {} of {} at ${:02x}:{}{}",
            if simulate { "simulating" } else { "writing" },
            index + 1,
            patch.blocks.len(),
            block.parameter,
            hex::encode(&block.data),
            if block.unlock { " unlock" } else { "" }
        ));
    }
    lines.extend([
        "120-PatchWrite: write complete".to_string(),
        "120-PatchWrite: verify complete".to_string(),
        format!(
            "120-PatchWrite: setting patch version to ${:02x}",
            patch.target_version
        ),
        "120-PatchWrite: patch enable".to_string(),
    ]);
    lines
}

fn patch_result_progress(
    patch: &pp_patch::ResolvedPatch,
    disposition: PatchApplyDisposition,
) -> Vec<String> {
    let mut lines = vec![format!(
        "120-PatchWrite: manifest {} version {} sha256 {} target {:02X}",
        patch.manifest_path, patch.manifest_version, patch.manifest_sha256, patch.target_version,
    )];
    match disposition {
        PatchApplyDisposition::AppliedFullPipeline => {
            lines.extend(patch_progress(patch, false).into_iter().skip(1));
        }
        PatchApplyDisposition::RepairedEnableOnly => lines.extend([
            "120-PatchWrite: existing target version and blocks verified".to_string(),
            "120-PatchWrite: repaired and verified patch enable".to_string(),
            "120-PatchWrite: final patch version verified".to_string(),
        ]),
        PatchApplyDisposition::AlreadyVerifiedReadOnly => lines.extend([
            "120-PatchWrite: existing target version and blocks verified".to_string(),
            "120-PatchWrite: patch enable verified".to_string(),
            "120-PatchWrite: no physical mutation required".to_string(),
        ]),
    }
    lines
}

fn commit_verified_patch_version(
    model: &mut Server,
    project: &str,
    network: u8,
    unit: u8,
    expected: &Unit,
    target_version: u8,
    manifest: (&str, &str),
) -> Result<(), &'static str> {
    let Some(network_record) = model
        .projects
        .get_mut(project)
        .and_then(|project| project.networks.get_mut(&network))
    else {
        return Err("disappeared");
    };
    let Some(record) = network_record.units.get_mut(&unit) else {
        return Err("disappeared");
    };
    if record != expected {
        return Err("changed");
    }
    // Unit PatchVersion is a numeric database field. Keep the same canonical
    // decimal representation used by SHOW/DBGET rather than ambiguous bare
    // hexadecimal text (for example 0xAF is stored as 175).
    record
        .fields
        .insert("PatchVersion".to_string(), target_version.to_string());
    record
        .fields
        .insert("PatchManifestSha256".to_string(), manifest.0.to_string());
    record
        .fields
        .insert("PatchManifestVersion".to_string(), manifest.1.to_string());
    Ok(())
}

fn update_physical_patch_version(
    model: &mut Server,
    project: &str,
    network: u8,
    unit: u8,
    target_version: u8,
) {
    if let Some(physical) = model
        .projects
        .get_mut(project)
        .and_then(|project| project.networks.get_mut(&network))
        .and_then(|network| network.physical.get_mut(&unit))
    {
        physical
            .fields
            .insert("PatchVersion".to_string(), target_version.to_string());
    }
}

impl Service {
    /// Import the supplied project on first start; thereafter load the atomic
    /// database. A corrupt or mismatched database is an error, never reset.
    pub fn new(
        xml: &str,
        network_name: Option<&str>,
        state_path: PathBuf,
        pci: Arc<PciClient>,
        unitspec: Option<PathBuf>,
    ) -> io::Result<Arc<Self>> {
        let (mut model, project, network) = import_project(xml, network_name)?;
        let configured_runtime_template = model
            .projects
            .get(&project)
            .and_then(|project| project.networks.get(&network))
            .cloned()
            .expect("import_project selected an existing network");
        if let Some(dir) = unitspec {
            model = model.with_unitspec_dir(dir);
        }
        model = model.with_native_project_archives();
        match repository_io::load::<Database>(&state_path) {
            Ok(database) => {
                let needs_import = !database.imported_project_metadata;
                let migrated = database.restore(&mut model)?;
                if needs_import {
                    seed_project_xml_metadata(&mut model, xml, &project)?;
                }
                if migrated || needs_import {
                    Database::from_server(&model).save(&state_path)?;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                seed_project_xml_metadata(&mut model, xml, &project)?;
                // The imported project file is the first saved image.
                model.mark_all_projects_saved();
                Database::from_server(&model).save(&state_path)?
            }
            Err(e) => return Err(e),
        }
        if net_lifecycle::seed_catalogs(&mut model)? {
            Database::from_server(&model).save(&state_path)?;
        }
        if !model
            .projects
            .get(&project)
            .is_some_and(|record| record.networks.contains_key(&network))
        {
            // A durable DBNEW contains only the Installation/Project.  Keep
            // the configured CNI as runtime state so the blank database can
            // still be repopulated by DBCREATE after restart.
            let mut runtime = configured_runtime_template;
            runtime.oid.clear();
            runtime.name.clear();
            runtime.units.clear();
            runtime.physical.clear();
            runtime.levels.clear();
            runtime.retries = 2;
            model
                .projects
                .entry(project.clone())
                .or_insert_with(|| Project {
                    tag_networks: Default::default(),
                    name: project.clone(),
                    networks: HashMap::new(),
                })
                .networks
                .insert(network, runtime);
        }
        let selected = model
            .projects
            .get_mut(&project)
            .and_then(|p| p.networks.get_mut(&network))
            .ok_or_else(|| {
                io::Error::other("configured network is absent from persisted C-Gate database")
            })?;
        selected.state = NetworkState::Open;
        open_reachable_networks(&mut model, &project, network);
        restore_all_enable_states(&mut model);
        let command_show_responses = config_parameter("command.show-responses")
            .is_some_and(|parameter| config_global_value(&model, parameter) == "yes");
        let command_show_time = config_parameter("command.show-time")
            .is_some_and(|parameter| config_global_value(&model, parameter) == "yes");
        let event_millis = config_parameter("event-millis")
            .is_some_and(|parameter| config_global_value(&model, parameter) == "yes");
        let event_display_oids = config_parameter("event.display-oids")
            .is_some_and(|parameter| config_global_value(&model, parameter) == "yes");
        let event_mode = config_parameter("event-mode")
            .map(|parameter| config_global_value(&model, parameter))
            .unwrap_or_else(|| "server".to_string());
        let event_port = config_parameter("event-port")
            .map(|parameter| config_global_value(&model, parameter))
            .unwrap_or_else(|| "20024".to_string())
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0);
        let startup_event_transport = match (event_mode.as_str(), event_port) {
            ("server", Some(port)) => StartupEventTransport::Server { port },
            ("socket", Some(port)) => {
                let host = config_parameter("event-host")
                    .map(|parameter| config_global_value(&model, parameter))
                    .unwrap_or_else(|| "localhost".to_string());
                if host.is_empty() {
                    StartupEventTransport::Disabled {
                        reason: "saved CONFIG event-host is empty".to_string(),
                    }
                } else {
                    StartupEventTransport::Socket { host, port }
                }
            }
            (_, None) => StartupEventTransport::Disabled {
                reason: "saved CONFIG event-port is not a valid nonzero TCP port".to_string(),
            },
            _ => StartupEventTransport::Disabled {
                reason: format!("saved CONFIG event-mode is unsupported: {event_mode}"),
            },
        };
        // Native `CGateManager` starts the load/config change listeners from
        // these CONFIG keys and falls back to the catalogue default when the
        // port text is not an integer. Class initializers in `BA` and `BL`
        // also sample the display flags and load buffer size once.
        let use_load_change_port =
            config_parameter("use-load-change-port").is_some_and(|parameter| {
                config_global_value(&model, parameter).eq_ignore_ascii_case("yes")
            });
        let load_change_port_value = config_parameter("load-change-port")
            .map(|parameter| config_global_value(&model, parameter))
            .unwrap_or_else(|| "20025".to_string());
        let load_change = startup_change_port(
            use_load_change_port,
            &load_change_port_value,
            "load-change-port",
            20025,
        );
        let use_config_change_port =
            config_parameter("use-config-change-port").is_some_and(|parameter| {
                config_global_value(&model, parameter).eq_ignore_ascii_case("yes")
            });
        let config_change_port_value = config_parameter("config-change-port")
            .map(|parameter| config_global_value(&model, parameter))
            .unwrap_or_else(|| "20026".to_string());
        let config_change = startup_change_port(
            use_config_change_port,
            &config_change_port_value,
            "config-change-port",
            20026,
        );
        let load_change_buffer_size = config_parameter("load-change.buffer-size")
            .and_then(|parameter| config_global_value(&model, parameter).parse::<usize>().ok())
            .filter(|size| (1..=1_000_000).contains(size))
            .unwrap_or(500);
        let ccp_display_oids = config_parameter("ccp.display-oids").is_some_and(|parameter| {
            config_global_value(&model, parameter).eq_ignore_ascii_case("yes")
        });
        let ccp_display_state = config_parameter("ccp.display-state").is_some_and(|parameter| {
            config_global_value(&model, parameter).eq_ignore_ascii_case("yes")
        });
        let startup_change_ports = StartupChangePorts {
            load_change,
            config_change,
            load_change_buffer_size,
            ccp_display_oids,
            ccp_display_state,
        };
        let state_interval = config_parameter("network.state-interval")
            .and_then(|parameter| config_global_value(&model, parameter).parse::<i64>().ok())
            .filter(|seconds| (1..=86_400).contains(seconds))
            .map(|seconds| Duration::from_secs(seconds as u64));
        let network_config = ConfigObject::Network {
            project: project.clone(),
            network,
        };
        let sync_time = config_parameter("sync-time")
            .and_then(|parameter| {
                config_object_value(&model, &network_config, parameter)
                    .ok()
                    .and_then(|value| value.parse::<i64>().ok())
            })
            .filter(|seconds| (1..=86_400).contains(seconds))
            .map(|seconds| Duration::from_secs(seconds as u64));
        let report_new_objects = config_parameter("report-new-objects")
            .and_then(|parameter| config_object_value(&model, &network_config, parameter).ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("yes"));
        let clock_master = config_parameter("clock.master")
            .and_then(|parameter| config_object_value(&model, &network_config, parameter).ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("yes"));
        let clock_master_primary = config_parameter("clock.mastermode")
            .and_then(|parameter| config_object_value(&model, &network_config, parameter).ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("primary"));
        let clock_update_minutes = config_parameter("clock.update-interval")
            .and_then(|parameter| config_object_value(&model, &network_config, parameter).ok())
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(30)
            .max(30);
        let clock_update_interval =
            Duration::from_secs((clock_update_minutes as u64).saturating_mul(60));
        let startup_background = StartupBackground {
            state_interval,
            sync_time,
            report_new_objects,
            clock_master,
            clock_master_primary,
            clock_update_interval,
        };
        // The owned startup sweep covers 0..9 and the numeric boundaries -1
        // and 10. Native startup with text or blank throws NumberFormatException
        // before opening its command listeners. Keep Service construction
        // available to cmqttd so the bridge can continue without C-Gate.
        let parsed_global_event_level = config_parameter("global-event-level")
            .and_then(|parameter| config_global_value(&model, parameter).parse::<i32>().ok());
        let global_event_level_invalid = parsed_global_event_level.is_none();
        let global_event_level = parsed_global_event_level
            .map(|level| level.clamp(0, 9) as u8)
            .unwrap_or(5);
        // Native heartbeat-time takes effect at startup. Bound the timer to
        // one day so a malformed or extreme stored value cannot panic a
        // listener or create a high-frequency event loop.
        let heartbeat_interval = config_parameter("heartbeat-time")
            .and_then(|parameter| config_global_value(&model, parameter).parse::<u64>().ok())
            .filter(|seconds| (1..=86_400).contains(seconds))
            .map(Duration::from_secs);
        let startup_project_default = config_parameter("project.default")
            .map(|parameter| config_global_value(&model, parameter))
            .filter(|name| !name.is_empty());
        let startup_projects = config_parameter("project.start")
            .filter(|parameter| {
                model
                    .config_values
                    .contains_key(&config_key(&ConfigObject::Global, parameter.name))
            })
            .map(|parameter| config_global_value(&model, parameter))
            .map(|value| {
                let mut projects = BTreeMap::new();
                for name in startup_project_names(&value) {
                    // Unlike vendor C-Gate, cmqttd has no Schneider project
                    // directory. Only already durable JSON projects can be
                    // started; a missing name does not stop later names.
                    if model.projects.contains_key(name) {
                        projects.insert(name.to_string(), true);
                    }
                }
                Mutex::new(projects)
            });
        let shutdown = broadcast::channel(8).0;
        let move_journal_dir = move_journal::journal_directory(&state_path);
        Self::log_move_journal_startup(&move_journal_dir);
        Ok(Arc::new(Self {
            dali_state: Mutex::new(dali_specialized::DaliState::from_server(&model, &project)),
            model: Mutex::new(model),
            command_show_responses,
            command_show_time,
            event_millis,
            event_display_oids,
            startup_event_transport,
            startup_change_ports,
            startup_background,
            background_started: OnceLock::new(),
            global_event_level,
            global_event_level_invalid,
            heartbeat_interval,
            heartbeat_started: OnceLock::new(),
            startup_project_default,
            startup_projects,
            pci: RwLock::new(pci),
            pci_generation: AtomicU64::new(0),
            next_physical_pp_attempt: AtomicU64::new(1),
            pci_generation_gate: Mutex::new(()),
            project,
            network,
            state_path,
            move_journal_dir,
            events: broadcast::channel(SERVICE_EVENT_CAPACITY).0,
            config_events: broadcast::channel(SERVICE_EVENT_CAPACITY).0,
            observed_labels: Mutex::new(ObservedLabels::default()),
            measurement_state: Mutex::new(HashMap::new()),
            command_sessions: Mutex::new(CommandSessions::default()),
            advisory_locks: Mutex::new(HashMap::new()),
            next_advisory_identity: AtomicU64::new(1),
            next_programmer_identity: AtomicU64::new(1),
            deploy_worker: std::sync::Mutex::new(DeployWorker::default()),
            commands: Mutex::new(()),
            pending_lighting_ramps: Mutex::new(HashMap::new()),
            next_lighting_ramp_timer: AtomicU64::new(1),
            auth_token_hash: OnceLock::new(),
            port_endpoint: OnceLock::new(),
            shutdown,
            ci_errors: Mutex::default(),
            ci_samples: Mutex::default(),
            ci_group_values: Mutex::new(HashMap::new()),
            restart: broadcast::channel(8).0,
            spam_sessions: Arc::new(Mutex::new(SpamSessions::default())),
            audit_log: Mutex::new(VecDeque::new()),
        }))
    }

    /// Native C-Gate leaves its command listeners unopened when the saved
    /// global event level is nonnumeric. The bridge may still run MQTT/PCI.
    pub fn global_event_listener_invalid(&self) -> bool {
        self.global_event_level_invalid
    }

    /// Return the CONFIG transport selected at startup. SET and LOAD update
    /// GET immediately but do not move a running event connection or listener.
    pub fn startup_event_transport(&self) -> StartupEventTransport {
        self.startup_event_transport.clone()
    }

    /// Return the load/config change listeners and `ccp`/buffer settings
    /// sampled from durable CONFIG at startup.
    pub fn startup_change_ports(&self) -> StartupChangePorts {
        self.startup_change_ports.clone()
    }

    /// Return the background sync/state-interval/report-new-objects settings
    /// sampled at startup.
    pub fn startup_background(&self) -> StartupBackground {
        self.startup_background.clone()
    }

    async fn startup_default_for_loaded_project(&self) -> Option<String> {
        let name = self.startup_project_default.as_ref()?;
        self.model
            .lock()
            .await
            .projects
            .contains_key(name)
            .then(|| name.clone())
    }

    /// Report the startup project's loaded/started view with native LIST
    /// envelopes. This view is enabled when `project.start` was explicitly
    /// stored at launch, preserving the existing all-durable-project approximation
    /// for installations that have not opted into this lifecycle setting.
    async fn startup_project_list(&self, tag: &str) -> Option<Response> {
        let projects = self.startup_projects.as_ref()?.lock().await;
        let mut rows = projects
            .iter()
            .map(|(name, started)| {
                format!(
                    "project={name} state={}",
                    if *started { "started" } else { "stopped" }
                )
            })
            .collect::<Vec<_>>();
        let Some(last) = rows.pop() else {
            return Some(Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: "124 no projects found".to_string(),
                status: 124,
            });
        };
        Some(Response {
            tag: tag.to_string(),
            lines: rows,
            final_text: format!("123 {last}"),
            status: 123,
        })
    }

    /// Arm the optional shared-secret LOGIN gate with the SHA-256 digest of
    /// the configured token (see [`auth::load_token_hash`]). Called once at
    /// startup after the auth file has loaded fail-closed and before the
    /// listener binds. Fails if a hash was already installed.
    pub fn set_auth_token_hash(&self, hash: [u8; 32]) -> Result<(), [u8; 32]> {
        self.auth_token_hash.set(hash)
    }

    /// Record the endpoint already owned by cmqttd so `PORT LIST` can mark a
    /// serial port in use and `PORT PROBE` cannot steal the active transport.
    pub fn set_port_endpoint(&self, endpoint: Endpoint) -> Result<(), Endpoint> {
        self.port_endpoint.set(endpoint)
    }

    /// Subscribe to a confirmed restart request, distinct from normal shutdown.
    pub fn subscribe_restart(&self) -> broadcast::Receiver<()> {
        self.restart.subscribe()
    }

    /// Subscribe to a confirmed command-layer shutdown request.
    pub fn subscribe_shutdown(&self) -> broadcast::Receiver<()> {
        self.shutdown.subscribe()
    }

    /// Capture the current shared PCI and its replacement epoch atomically
    /// with respect to [`Self::set_pci`]. Physical work may run without the
    /// generation gate, but any resulting volatile-cache mutation or success
    /// event must reacquire [`Self::pci_commit_guard`] first.
    async fn current_pci_epoch(&self) -> (u64, Arc<PciClient>) {
        let _generation_gate = self.pci_generation_gate.lock().await;
        (
            self.pci_generation.load(Ordering::Acquire),
            self.pci.read().await.clone(),
        )
    }

    /// Admit a cache mutation or success event only while it still belongs to
    /// the captured connected PCI. The returned guard must remain held through
    /// the mutation and event publication so reconnect invalidation cannot be
    /// followed by an old operation's commit.
    async fn pci_commit_guard(
        &self,
        generation: u64,
        pci: &Arc<PciClient>,
    ) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        let generation_gate = self.pci_generation_gate.lock().await;
        let current_pci = self.pci.read().await;
        let current = self.pci_generation.load(Ordering::Acquire) == generation
            && Arc::ptr_eq(&current_pci, pci)
            && pci.is_connected();
        drop(current_pci);
        current.then_some(generation_gate)
    }

    /// Admit invalidation of data produced by one captured PCI generation.
    ///
    /// Unlike [`Self::pci_commit_guard`], this deliberately accepts the same
    /// client after it has retired itself. An incomplete programming exchange
    /// must be able to remove stale values before the connection manager has
    /// installed the replacement, while an old task must never clear values
    /// that belong to a newer generation.
    async fn pci_invalidation_guard(
        &self,
        generation: u64,
        pci: &Arc<PciClient>,
    ) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        let generation_gate = self.pci_generation_gate.lock().await;
        let current_pci = self.pci.read().await;
        let current = self.pci_generation.load(Ordering::Acquire) == generation
            && Arc::ptr_eq(&current_pci, pci);
        drop(current_pci);
        current.then_some(generation_gate)
    }

    async fn invalidate_level_for_epoch(
        &self,
        generation: u64,
        pci: &Arc<PciClient>,
        network: u8,
        application: u8,
        group: u8,
    ) -> Result<(), ()> {
        let Some(_commit_guard) = self.pci_commit_guard(generation, pci).await else {
            return Err(());
        };
        if let Some(network) = self
            .model
            .lock()
            .await
            .projects
            .get_mut(&self.project)
            .and_then(|project| project.networks.get_mut(&network))
        {
            network.levels.remove(&(application, group));
        }
        Ok(())
    }

    /// Replace the shared PCI after cmqttd reconnects; invalidate all live data.
    pub async fn set_pci(&self, pci: Arc<PciClient>) {
        let _generation_gate = self.pci_generation_gate.lock().await;
        self.pci_generation.fetch_add(1, Ordering::AcqRel);
        for (_, (_, cancel)) in self.pending_lighting_ramps.lock().await.drain() {
            let _ = cancel.send(());
        }
        self.observe(&CBusEvent::ConnectionLost).await;
        *self.pci.write().await = pci;
        let mut model = self.model.lock().await;
        open_reachable_networks(&mut model, &self.project, self.network);
        restore_all_enable_states(&mut model);
    }

    /// Feed genuine bus observations to C-Gate clients as well as MQTT.
    pub async fn observe(&self, event: &CBusEvent) {
        match event {
            CBusEvent::DynamicLabel {
                source,
                application,
                payload,
            } => {
                self.record_label("received", *source, *application, payload)
                    .await;
            }
            CBusEvent::ConnectionLost => {
                self.observed_labels.lock().await.observations.clear();
                self.measurement_state.lock().await.clear();
                self.ci_group_values.lock().await.clear();
                self.ci_samples.lock().await.clear();
                let mut errors = self.ci_errors.lock().await;
                for code in [841, 820] {
                    if !errors.contains(&code) {
                        errors.push_back(code)
                    }
                }
                drop(errors);
                self.dali_state.lock().await.invalidate_physical();
            }
            _ => {}
        }
        let mut model = self.model.lock().await;
        if matches!(event, CBusEvent::ConnectionLost) {
            for session in model.sessions.values_mut() {
                if session.physical_load != PpPhysicalLoadState::NotPhysical {
                    session.physical_load = PpPhysicalLoadState::Invalidated;
                    session.physical_load_attempt = self
                        .next_physical_pp_attempt
                        .fetch_add(1, Ordering::Relaxed);
                }
            }
            if let Some(project) = model.projects.get_mut(&self.project) {
                for network in project.networks.values_mut() {
                    network.levels.clear();
                    network.physical.clear();
                    network.state = NetworkState::Closed;
                }
            }
            model.application_state.clear();
            return;
        }
        let enable_save = enable_save_state_enabled(&model, &self.project, self.network);
        let Some(net) = model
            .projects
            .get_mut(&self.project)
            .and_then(|p| p.networks.get_mut(&self.network))
        else {
            return;
        };
        let mut updates = Vec::new();
        let mut lighting_change = None;
        let mut identify_change = None;
        let mut application_update = None;
        let mut enable_state_update = None;
        match event {
            CBusEvent::MeasurementData {
                source,
                measurement,
            } => {
                self.measurement_state.lock().await.insert(
                    (measurement.device, measurement.channel),
                    Some(MeasurementObservation {
                        data: *measurement,
                        observed_at: Instant::now(),
                    }),
                );
                let address = format!(
                    "{}/228/{}/{}",
                    self.network_address(),
                    measurement.device,
                    measurement.channel
                );
                let values = measurement.event_arguments();
                self.send_application_event(
                    &address,
                    "measurement",
                    "data",
                    &values,
                    &values,
                    false,
                    *source,
                );
            }
            CBusEvent::AccessControl { source, message } => {
                self.send_application_event(
                    &format!("{}/213", self.network_address()),
                    "accesscontrol",
                    message.event_name(),
                    &message.event_detail(),
                    &message.event_arguments(),
                    message.is_report(),
                    *source,
                );
            }
            CBusEvent::AirconCommand { source, command } => {
                self.send_application_event(
                    &format!("{}/172", self.network_address()),
                    "aircon",
                    command.event_name(),
                    &command.event_detail(),
                    &command.event_arguments(),
                    false,
                    *source,
                );
            }
            CBusEvent::AirconStatus { source, status } => {
                self.send_application_event(
                    &format!("{}/172", self.network_address()),
                    "aircon",
                    status.event_name(),
                    &status.event_detail(),
                    &status.event_arguments(),
                    true,
                    *source,
                );
            }
            CBusEvent::AudioCommand { source, command } => {
                self.send_application_event(
                    &format!("{}/205", self.network_address()),
                    "audio",
                    command.event_name(),
                    &command.event_detail(),
                    &command.event_arguments(),
                    false,
                    *source,
                );
            }
            // Native build 2001 drops valid A0 label and load-icon SALs (a
            // documented decoder defect); cmqttd reports them as an extension
            // in the shared application layout with positional values.
            CBusEvent::AudioEvent { source, event } => {
                let values = event.event_arguments();
                self.send_application_event(
                    &format!("{}/205", self.network_address()),
                    "audio",
                    event.event_name(),
                    &values,
                    &values,
                    false,
                    *source,
                );
            }
            CBusEvent::SecurityCommand { source, command } => {
                self.send_security_event(
                    command.event_name(),
                    command.zone(),
                    &command.event_arguments(),
                    false,
                    *source,
                );
            }
            CBusEvent::SecurityEvent { source, event } => {
                self.send_security_event(
                    event.event_name(),
                    event.zone(),
                    &event.event_arguments(),
                    true,
                    *source,
                );
            }
            CBusEvent::MediaTransport { source, message } => {
                self.send_application_event(
                    &format!("{}/192", self.network_address()),
                    "mediatransport",
                    message.event_name(),
                    &message.event_arguments(),
                    &message.status_values(),
                    false,
                    *source,
                );
            }
            CBusEvent::NetworkLocate { source, command } => {
                let target = match &command.target {
                    LocateTarget::Unit(unit) => format!("unit={unit}"),
                    LocateTarget::Application(application) => {
                        format!("application={application}")
                    }
                    LocateTarget::Group { application, group } => {
                        format!("application={application} group={group}")
                    }
                    LocateTarget::Serial {
                        manufacturer,
                        serial,
                    } => format!("manufacturer={manufacturer} serial={}", serial.canonical),
                };
                let source = source.unwrap_or(0);
                let _ = self.events.send(format!(
                    "#e# network locate //{}/{}/208 {target} mode={} sourceUnit={source}",
                    self.project, self.network, command.mode
                ));
            }
            CBusEvent::LearnMode { source, command } => {
                let source = source.unwrap_or(0);
                let _ = self.events.send(format!(
                    "#e# net learn //{}/{} application={} grade={} group={} sourceUnit={source}",
                    self.project, self.network, command.application, command.grade, command.group
                ));
            }
            CBusEvent::TelephonyCommand { source, command } => {
                let values = command.event_arguments();
                self.send_application_event(
                    &format!("{}/224", self.network_address()),
                    "telephony",
                    command.event_name(),
                    &values,
                    &values,
                    false,
                    *source,
                );
            }
            CBusEvent::TelephonyEvent { source, event } => {
                let values = event.event_arguments();
                self.send_application_event(
                    &format!("{}/224", self.network_address()),
                    "telephony",
                    event.event_name(),
                    &values,
                    &values,
                    false,
                    *source,
                );
            }
            CBusEvent::Identify { source, command } => {
                // Build 2001 reports Identify through the Lighting group
                // class: level-7 event 730 plus an `identify` load-change row.
                let source = source.unwrap_or(0);
                let group = command.group();
                let address = format!("{}/251/{group}", self.network_address());
                match command {
                    IdentifyCommand::On { .. } => {
                        net.levels.insert((APP_IDENTIFY, group), 255);
                        identify_change = Some((address, 255, 0, source));
                    }
                    IdentifyCommand::Off { .. } => {
                        net.levels.insert((APP_IDENTIFY, group), 0);
                        identify_change = Some((address, 0, 0, source));
                    }
                    IdentifyCommand::Ramp {
                        duration, level, ..
                    } => {
                        if *duration == 0 {
                            net.levels.insert((APP_IDENTIFY, group), *level);
                        } else {
                            net.levels.remove(&(APP_IDENTIFY, group));
                        }
                        identify_change = Some((address, *level, *duration, source));
                    }
                    IdentifyCommand::TerminateRamp { .. } => {
                        // Native interpolates an in-progress ramp; cmqttd
                        // reports the last settled level (0 when unknown).
                        let level = net.levels.get(&(APP_IDENTIFY, group)).copied().unwrap_or(0);
                        let timestamp = self.event_timestamp();
                        let _ = self.events.send(format!(
                            "#e# {timestamp} 730 {address} - ramp terminated new level={level} sourceunit={source}"
                        ));
                        let _ = self.events.send(format!(
                            "#s# identify terminateramp {address} #level={level} #sourceunit={source} OID="
                        ));
                    }
                }
            }
            CBusEvent::ShortMessage { source, event } => {
                self.send_application_event(
                    &format!("{}/173", self.network_address()),
                    "shortmessage",
                    event.event_name(),
                    &event.event_arguments(),
                    &event.status_values(),
                    false,
                    *source,
                );
            }
            CBusEvent::ErrorReport { source, message } => {
                // Native's Error Reporting event omits the source unit and
                // keeps a trailing space: `[ereport] ereport message VALUES `.
                let source = source.unwrap_or(0);
                let address = format!("{}/206", self.network_address());
                let values = message.event_arguments();
                let timestamp = self.event_timestamp();
                let _ = self.events.send(format!(
                    "#e# {timestamp} 702 {address} - [ereport] ereport message {values} "
                ));
                let _ = self.events.send(format!(
                    "#s# ereport message {address} {values} #sourceunit={source} OID="
                ));
            }
            // The PCI decoder represents a zero source byte as None. Java
            // still applies these SALs and reports sourceunit=0 on both channels.
            CBusEvent::LightingOn { source, app, group } => {
                net.levels.insert((*app, *group), 255);
                lighting_change = Some((*app, *group, 255, 0, source.unwrap_or(0)));
            }
            CBusEvent::LightingOff { source, app, group } => {
                net.levels.insert((*app, *group), 0);
                lighting_change = Some((*app, *group, 0, 0, source.unwrap_or(0)));
            }
            CBusEvent::LightingRamp {
                source,
                app,
                group,
                duration,
                level,
            } => {
                if *duration == 0 {
                    net.levels.insert((*app, *group), *level);
                } else {
                    net.levels.remove(&(*app, *group));
                }
                lighting_change = Some((*app, *group, *level, *duration, source.unwrap_or(0)));
            }
            CBusEvent::LevelReport {
                app,
                block_start,
                levels,
            } => {
                for (i, value) in levels.iter().enumerate() {
                    if let (Some(group), Some(value)) = (
                        usize::from(*block_start)
                            .checked_add(i)
                            .filter(|g| *g <= 255),
                        value,
                    ) {
                        updates.push((*app, group as u8, *value));
                    }
                }
            }
            CBusEvent::BinaryReport {
                app,
                block_start,
                states,
            } => {
                for (i, value) in states.iter().enumerate() {
                    if usize::from(*block_start) + i <= 255 {
                        let group = block_start.wrapping_add(i as u8);
                        if *value == 2 {
                            updates.push((*app, group, 0));
                        } else if *value == 1 && net.levels.get(&(*app, group)) == Some(&0) {
                            net.levels.remove(&(*app, group));
                        }
                    }
                }
            }
            CBusEvent::TriggerEvent {
                source: Some(source),
                group,
                selector,
            } => {
                net.levels.insert((202, *group), *selector);
                self.send_application_event(
                    &format!("{}/202/{group}", self.network_address()),
                    "trigger",
                    "event",
                    &format!("action={selector}"),
                    &selector.to_string(),
                    false,
                    Some(*source),
                );
            }
            CBusEvent::TriggerIndicatorKill {
                source: Some(source),
                group,
            } => {
                self.send_application_event(
                    &format!("{}/202/{group}", self.network_address()),
                    "trigger",
                    "indicatorkill",
                    "action=-1",
                    "",
                    true,
                    Some(*source),
                );
            }
            CBusEvent::EnableSet {
                source: Some(source),
                variable,
                value,
            } => {
                net.levels.insert((203, *variable), *value);
                enable_state_update = Some((*variable, *value));
                self.send_application_event(
                    &format!("{}/203/{variable}", self.network_address()),
                    "enable",
                    "set",
                    &format!("value={value}"),
                    &value.to_string(),
                    false,
                    Some(*source),
                );
            }
            CBusEvent::ClockDate {
                source,
                year,
                month,
                day,
            } => {
                application_update = Some((
                    "CLOCK DATE".to_string(),
                    format!("{year:04}-{month:02}-{day:02}"),
                ));
                // Native echoes the wire weekday byte; the decoded date keeps
                // only the derived Monday-based weekday, equal for any
                // conforming clock.
                let weekday = chrono::NaiveDate::from_ymd_opt(
                    i32::from(*year),
                    u32::from(*month),
                    u32::from(*day),
                )
                .map_or(0, |date| date.weekday().num_days_from_monday());
                let values = format!("{year}-{month:02}-{day:02} {weekday}");
                self.send_application_event(
                    &format!("{}/223", self.network_address()),
                    "clock",
                    "date",
                    &values,
                    &values,
                    false,
                    *source,
                );
            }
            CBusEvent::ClockTime {
                source,
                hour,
                minute,
                second,
            } => {
                application_update = Some((
                    "CLOCK TIME".to_string(),
                    format!("{hour:02}:{minute:02}:{second:02}"),
                ));
                // The decoded time keeps no daylight-saving byte; cmqttd's
                // own encoder and the captured vectors carry 255.
                let values = format!("{hour:02}:{minute:02}:{second:02} 255");
                self.send_application_event(
                    &format!("{}/223", self.network_address()),
                    "clock",
                    "time",
                    &values,
                    &values,
                    false,
                    *source,
                );
            }
            CBusEvent::ClockRequest { source } => {
                // Native appends a comma to the empty request detail.
                let source = source.unwrap_or(0);
                let address = format!("{}/223", self.network_address());
                let timestamp = self.event_timestamp();
                let _ = self.events.send(format!(
                    "#e# {timestamp} 702 {address} - [clock] request_refresh, sourceUnit={source}"
                ));
                let _ = self.events.send(format!(
                    "#s# clock request_refresh {address}  #sourceunit={source} OID="
                ));
            }
            CBusEvent::TemperatureBroadcast {
                source,
                group,
                temperature,
            } => {
                let address = format!("{}/25/{group}", self.network_address());
                application_update = Some((
                    "TEMPERATURE BROADCAST".to_string(),
                    format!("{address} {}", format_temperature(*temperature)),
                ));
                // Native prints the Java double: `5.0`, `1.25`.
                let value = format!("{temperature:?}");
                self.send_application_event(
                    &address,
                    "temperature",
                    "broadcast",
                    &value,
                    &value,
                    false,
                    *source,
                );
            }
            _ => {}
        }
        for (app, group, value) in updates {
            // Native `bq` raises its 738 SyncUpdate only when a status report
            // changes the group's level; repeated identical MMI stays silent.
            if net.levels.insert((app, group), value) == Some(value) {
                continue;
            }
            let _ = self.events.send(format!(
                "#e# lighting //{}/{}/{app}/{group} level={value}",
                self.project, self.network
            ));
        }
        if let Some((app, group, level, ramptime, source)) = lighting_change {
            let address = format!("//{}/{}/{app}/{group}", self.project, self.network);
            let oid = model.lighting_group_oid(&self.project, &address);
            for line in lighting_change_events(
                &self.event_timestamp(),
                "lighting",
                &address,
                oid,
                level,
                ramptime,
                source,
            ) {
                let _ = self.events.send(line);
            }
        }
        if let Some((address, level, ramptime, source)) = identify_change {
            for line in lighting_change_events(
                &self.event_timestamp(),
                "identify",
                &address,
                None,
                level,
                ramptime,
                source,
            ) {
                let _ = self.events.send(line);
            }
        }
        if let Some((key, value)) = application_update {
            model.application_state.insert(key, value);
        }
        if let Some((variable, value)) = enable_state_update {
            if enable_save {
                let changed =
                    persist_enable_state(&mut model, &self.project, self.network, variable, value);
                if changed {
                    if let Err(error) = Database::from_server(&model).save(&self.state_path) {
                        tracing::error!("C-Gate enable state commit failed: {error}");
                    }
                }
            }
        }
    }

    /// `//PROJECT/NETWORK` of the bound network.
    fn network_address(&self) -> String {
        format!("//{}/{}", self.project, self.network)
    }

    /// Native rows for one inbound specialist-application SAL.
    ///
    /// Build 2001 `CBusBaseApplication.d` logs level-8 event 702 `ADDRESS -
    /// [TAG] NAME DETAIL sourceUnit=N` and load-change formatter `BL` writes
    /// `#s# [# ]TAG NAME ADDRESS VALUES #sourceunit=N OID=`; `# ` marks
    /// device reports rather than commands. `native_cgate_specialist_events.json`
    /// pins each application's detail, values and report marker.
    #[allow(clippy::too_many_arguments)]
    fn send_application_event(
        &self,
        address: &str,
        tag: &str,
        name: &str,
        detail: &str,
        values: &str,
        report: bool,
        source: Option<u8>,
    ) {
        let source = source.unwrap_or(0);
        let detail = if detail.is_empty() {
            String::new()
        } else {
            format!(" {detail}")
        };
        let marker = if report { "# " } else { "" };
        let timestamp = self.event_timestamp();
        let _ = self.events.send(format!(
            "#e# {timestamp} 702 {address} - [{tag}] {name}{detail} sourceUnit={source}"
        ));
        let _ = self.events.send(format!(
            "#s# {marker}{tag} {name} {address} {values} #sourceunit={source} OID="
        ));
    }

    fn send_security_event(
        &self,
        name: &str,
        zone: Option<u8>,
        arguments: &str,
        report: bool,
        source: Option<u8>,
    ) {
        let zone = zone.map_or_else(String::new, |zone| format!("/{zone}"));
        self.send_application_event(
            &format!("{}/208{zone}", self.network_address()),
            "security",
            name,
            arguments,
            arguments,
            report,
            source,
        );
    }

    /// Native `BA` config-change rows are raw `#c#` events for command
    /// connections and CCP clients; the CCP listener strips the marker.
    fn publish_config_change(&self, row: impl Into<String>) {
        let _ = self.config_events.send(format!("#c# {}", row.into()));
    }

    fn publish_config_state(&self, path: &str, oid: Option<&str>, state: &str) {
        if !self.startup_change_ports.ccp_display_state {
            return;
        }
        let mut row = format!("{path} #State={state}");
        if self.startup_change_ports.ccp_display_oids {
            if let Some(oid) = oid.filter(|value| !value.is_empty()) {
                row.push_str(" #OID=");
                row.push_str(oid);
            }
        }
        self.publish_config_change(row);
    }

    fn publish_config_interface_state(&self, path: &str, oid: Option<&str>, state: &str) {
        let mut row = format!("{path} #InterfaceState={state}");
        if self.startup_change_ports.ccp_display_oids {
            if let Some(oid) = oid.filter(|value| !value.is_empty()) {
                row.push_str(" #OID=");
                row.push_str(oid);
            }
        }
        self.publish_config_change(row);
    }

    fn publish_config_new_unit(
        &self,
        network_oid: &str,
        address: u8,
        unit_type: &str,
        firmware: &str,
        unit_oid: &str,
    ) {
        self.publish_config_change(format!(
            "New Unit Detected NetworkOID={} Address={address} UnitType={unit_type} FirmwareVersion={firmware} NewUnitOID={}",
            oid_or_null(network_oid),
            oid_or_null(unit_oid),
        ));
    }

    fn publish_new_unit_events(
        &self,
        network_path: &str,
        network_oid: &str,
        address: u8,
        unit_type: &str,
        firmware: &str,
    ) {
        let oid = if network_oid.is_empty() {
            "-"
        } else {
            network_oid
        };
        let timestamp = self.event_timestamp();
        let _ = self.events.send(format!(
            "#e# {timestamp} 733 {network_path} {oid} address: {address} unit type: {unit_type} version: {firmware}"
        ));
        if self.startup_background.report_new_objects {
            let _ = self.events.send(format!(
                "#e# {timestamp} 829 {network_path} {oid} new cbus unit: address={address} type={unit_type} version={firmware} not defined for this network."
            ));
        }
    }

    async fn record_label(
        &self,
        direction: &str,
        source_unit: Option<u8>,
        application: u8,
        payload: &[u8],
    ) {
        let mut labels = self.observed_labels.lock().await;
        let sequence = labels.next_sequence;
        labels.next_sequence = labels.next_sequence.wrapping_add(1);
        if labels.observations.len() == MAX_LABEL_OBSERVATIONS {
            labels.observations.pop_front();
        }
        labels.observations.push_back(LabelObservation {
            sequence,
            direction: direction.to_string(),
            source_unit,
            application,
            payload_hex: hex::encode(payload),
        });
    }

    fn addressed_group(&self, address: &str) -> Option<(u8, u8, u8)> {
        if address.starts_with('!') {
            return None;
        }
        let parts: Vec<_> = address.trim_start_matches('/').split('/').collect();
        let [project, network, application, group] = parts.as_slice() else {
            return None;
        };
        let network = network.parse::<u8>().ok()?;
        let application = parse_application(application)?;
        let group = group.parse::<u8>().ok()?;
        (*project == self.project).then_some((network, application, group))
    }

    fn bound_group(&self, address: &str) -> Option<(u8, u8)> {
        self.addressed_group(address)
            .and_then(|(network, application, group)| {
                (network == self.network).then_some((application, group))
            })
    }

    fn bound_network(&self, address: &str) -> bool {
        let parts: Vec<_> = address.trim_start_matches('/').split('/').collect();
        match parts.as_slice() {
            [network] => network.parse::<u8>() == Ok(self.network),
            [project, network] => {
                *project == self.project && network.parse::<u8>() == Ok(self.network)
            }
            _ => false,
        }
    }

    fn addressed_network(&self, address: &str) -> Option<u8> {
        if address.starts_with('!') {
            return None;
        }
        let parts = address
            .trim_start_matches('/')
            .split('/')
            .collect::<Vec<_>>();
        match parts.as_slice() {
            [network] => network.parse::<u8>().ok(),
            [project, network] if *project == self.project => network.parse::<u8>().ok(),
            _ => None,
        }
    }

    async fn route_to_network(&self, target: u8) -> Result<Vec<u8>, String> {
        let model = self.model.lock().await;
        let project = model
            .projects
            .get(&self.project)
            .ok_or_else(|| "configured project is absent".to_string())?;
        network_path(project, self.network, target)
    }

    /// Execute a tagged command. Hardware work releases the database mutex.
    pub async fn handle(self: &Arc<Self>, client: &mut ClientState, line: &str) -> Response {
        let previous = client.pending_exit.take();
        if !client.project_default_applied {
            // A caller may pass a client that already selected a project.
            // Only fresh sessions without a selection inherit the startup
            // default; never discard an explicit session choice.
            if client.current.is_none() {
                client.current = self.startup_default_for_loaded_project().await;
            }
            client.project_default_applied = true;
        }
        let cmd = match parse_command(line) {
            Ok(c) => c,
            Err(e) => return err("", 400, &format!("400 {e}")),
        };
        let words: Vec<&str> = cmd.body.split_whitespace().collect();
        let mut upper: Vec<String> = words.iter().map(|s| s.to_ascii_uppercase()).collect();
        // Java registers ? as the same handler. Normalize before the access checks.
        if upper.first().is_some_and(|root| root == "?") {
            upper[0] = "HELP".to_owned();
        }
        let tag = &cmd.tag;
        let verb = upper.first().map(String::as_str).unwrap_or("");
        let sub = upper.get(1).map(String::as_str).unwrap_or("");
        {
            let mut audit = self.audit_log.lock().await;
            if audit.len() == 10_000 {
                audit.pop_front();
            }
            let command = if verb == "LOGIN"
                || (verb == "ACCESS"
                    && sub == "ADD"
                    && upper.get(2).is_some_and(|kind| kind == "USER"))
            {
                format!("{verb} <redacted>")
            } else {
                cmd.body.clone()
            };
            audit.push_back(AuditRecord {
                timestamp: chrono::Utc::now().timestamp(),
                command,
            });
        }
        // Untagged comment lines are consumed by connection_io before they
        // become commands. Once a client prefixes a command id, native C-Gate
        // treats either marker as command text and rejects it.
        if cmd.body.trim_start().starts_with('#') || cmd.body.trim_start().starts_with("//") {
            return err(tag, 400, "400 Syntax Error.");
        }
        // An unregistered root never reaches native command dispatch. It is
        // a syntax error, not an unavailable physical operation. The same
        // recognition boundary controls whether a 761 entry was published.
        if !Self::native_logs_command_entry(&cmd.body) {
            return err(tag, 400, "400 Syntax Error.");
        }
        // LOGIN/LOGOUT expose the native ACCESS session view. When the
        // optional cmqttd high-entropy token is configured, its historical
        // one-argument LOGIN form remains available as an operator recovery
        // credential; two-argument LOGIN uses native username/password rows.
        if verb == "LOGIN" || verb == "LOGOUT" {
            return self.session_auth(client, tag, &words).await;
        }
        if client.recovery_only {
            return err(tag, 420, "420 LOGIN required");
        }
        if verb == "QUIT" || verb == "EXIT" {
            // Native C-Gate admits connection closure from Connect upward.
            // EXIT is the documented QUIT alias and must not bypass that gate.
            if self.ensure_access_level(client).await < CgateAccessLevel::Connect {
                return err(tag, 420, "420 Access denied.");
            }
            return Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: "204 Closing connection.".to_string(),
                status: 204,
            };
        }
        // A family-help leaf such as `CGL IMPORT ?` is not an import. Keep
        // it readable without the optional mutation token, but still apply
        // any native ACCESS floor below before returning the help response.
        let family_help = family_help::response(tag, &words, &upper);
        if self.auth_token_hash.get().is_some()
            && !client.authenticated
            && family_help.is_none()
            && requires_programming_auth(verb, sub, &upper)
        {
            return err(tag, 420, "420 LOGIN required");
        }
        if let Some(minimum) = command_minimum_for(&upper) {
            if self.ensure_access_level(client).await < minimum {
                return err(tag, 420, "420 Access denied.");
            }
        }
        if let Some(response) = self.object_access(client, tag, &words, verb).await {
            return response;
        }
        // Keep ACCESS help behind its additional management-level check.
        if verb == "HELP" && sub != "ACCESS" {
            if let Some(response) = crate::manual::topic_help(tag, &upper[1..]) {
                return response;
            }
        }
        if let Some(response) = family_help {
            return response;
        }
        if verb == "START_BACKGROUND_JOB" {
            return self.start_background_job(tag, &words);
        }
        if let Some(floor) = legacy::minimum(verb) {
            if self.ensure_access_level(client).await < floor {
                return err(tag, 420, "420 Access denied.");
            }
            return self.legacy_command(client, tag, verb, &words).await;
        }
        if matches!(verb, "RECALL" | "GETSTATUS") {
            let minimum = if verb == "RECALL" {
                CgateAccessLevel::Program
            } else {
                CgateAccessLevel::Debug
            };
            if self.ensure_access_level(client).await < minimum {
                return err(tag, 420, "420 Access denied.");
            }
            return self.unit_byte_command(tag, &words, verb).await;
        }
        if verb == "DBGETMETA" {
            if self.ensure_access_level(client).await < CgateAccessLevel::Monitor {
                return err(tag, 420, "420 Access denied.");
            }
            return self.model.lock().await.dbgetmeta(tag, &words);
        }
        if verb == "ID" {
            return self.identify_unit(tag, &words).await;
        }
        if verb == "SEND" {
            return self.send_literal(client, tag, &words).await;
        }
        if verb == "SESSION_ID" {
            return self.session_id(client, tag, &words, &upper).await;
        }
        if matches!(verb, "SHUTDOWN" | "RESTART" | "CONFIRM") {
            if (verb != "CONFIRM" || previous.is_some())
                && self.ensure_access_level(client).await < CgateAccessLevel::Admin
            {
                return err(tag, 420, "420 Access denied.");
            }
            client.pending_exit = previous;
            let response = crate::exit_command(tag, verb, words.len(), &mut client.pending_exit);
            match response.status {
                205 => {
                    let _ = self.restart.send(());
                }
                206 => {
                    let _ = self.shutdown.send(());
                }
                _ => {}
            }
            return response;
        }
        if matches!(verb, "JPYTHON" | "=" | "WEB") {
            if verb != "WEB" && self.ensure_access_level(client).await < CgateAccessLevel::Debug {
                return err(tag, 420, "420 Access denied.");
            }
            return crate::unavailable_extension(tag, verb);
        }
        if let Some(response) = net_lifecycle::help(tag, &words, &upper) {
            return response;
        }
        if verb == "GET" {
            if let Some(response) = self.net_definition_get(client, tag, &words).await {
                return response;
            }
        }
        // A string-addressed tag row is never a transport alias. Legacy
        // decimal aliases remain admitted only when no independent row owns
        // that exact spelling. Database commands resolve through the tree.
        if let Some(target_index) = independent_network_target_index(verb, sub) {
            let mut model = self.model.lock().await;
            model.current = Some(
                client
                    .current
                    .clone()
                    .unwrap_or_else(|| self.project.clone()),
            );
            if verb == "GET" {
                if let Some(response) = model.tag_database_command(tag, &words) {
                    return response;
                }
            }
            if words
                .get(target_index)
                .is_some_and(|target| model.independent_tag_target(target))
            {
                return err(
                    tag,
                    404,
                    "404 Named database Network is not connected to a physical interface",
                );
            }
        }
        if verb == "PORT" {
            return crate::port::handle(tag, &words, self.port_endpoint.get()).await;
        }
        if verb == "PROJECT" && (words.len() == 1 || (words.len() == 2 && words[1] == "?")) {
            return command_help(tag, PROJECT_HELP);
        }
        if verb == "PROJECT" && sub == "LIST" && words.len() == 2 {
            if let Some(response) = self.startup_project_list(tag).await {
                return response;
            }
        }
        if verb == "PROJECT" && sub == "USE" && words.len() == 2 {
            return Response {
                tag: tag.to_string(),
                lines: vec![],
                final_text: format!(
                    "123 project={}",
                    client.current.as_deref().unwrap_or("null")
                ),
                status: 123,
            };
        }
        if verb == "PROJECT" && sub == "DIRFULL" {
            return self.project_dirfull(tag, &words).await;
        }
        if verb == "DBGETJSON" {
            if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
                return command_help(tag, DBGETJSON_HELP);
            }
            return self.dbgetjson(client, tag, &words, &upper).await;
        }
        if verb == "EVENT_CHANNEL" {
            return self.event_channel(client, tag, &words, &upper);
        }
        if matches!(verb, "LOCK" | "UNLOCK") {
            return self
                .advisory_lock(client, tag, &words, verb == "LOCK")
                .await;
        }
        if verb == "CMQTT" && sub == "CAPABILITIES" && words.len() == 2 {
            let physical_paths = crate::capability_matrix::CAPABILITY_MATRIX
                .iter()
                .filter(|entry| entry.class == crate::capability_matrix::RoutingClass::Physical)
                .count();
            let local_paths = crate::capability_matrix::CAPABILITY_MATRIX
                .iter()
                .filter(|entry| {
                    entry.class == crate::capability_matrix::RoutingClass::LocalDatabase
                })
                .count();
            let fail_closed_paths = crate::capability_matrix::CAPABILITY_MATRIX
                .iter()
                .filter(|entry| {
                    entry.class == crate::capability_matrix::RoutingClass::FailClosed502
                })
                .count();
            let obsolete_paths = crate::capability_matrix::CAPABILITY_MATRIX
                .iter()
                .filter(|entry| entry.class == crate::capability_matrix::RoutingClass::Obsolete400)
                .count();
            let rejected_paths = crate::capability_matrix::CAPABILITY_MATRIX
                .iter()
                .filter(|entry| entry.class == crate::capability_matrix::RoutingClass::Rejected4xx)
                .count();
            let inventory_paths = crate::capability_matrix::CAPABILITY_MATRIX.len();
            let non_obsolete_paths = inventory_paths - obsolete_paths;
            let mut capabilities = serde_json::json!({"service":"cmqttd", "physical_bus":true,
                "full_cgate_compatibility":false, "memory_read":true, "memory_write":true,
                "physical_pp_load":true, "physical_pp_save":true,
                "physical_pp_save_cbus3_nvm":true,
                "physical_pp_save_methods":["dali","direct","edlt","giu","goc","goc2","gocbyt","ncc","paged","sgiu"],
                "physical_pp_save_protection":["none","checksum","lock"],
                "physical_pp_save_lock_methods":["direct","ncc","paged"],
                "pp_reset_to_defaults":true,
                "trigger_control":true, "enable_control":true, "clock_control":true,
                "temperature_broadcast":true,
                "dynamic_labels":true,
                "dynamic_label_observation":true,
                "dynamic_label_device_readback":false,
                "dynamic_label_families":["enable","lighting","trigger"],
                "dynamic_label_modes":["dynamic_icon","icon","language","raw","unicode"],
                "edlt_label_clear":true,
                "edlt_factory_default":true,
                "named_scenes":true,
                "do_methods":["factorydefault","lighting","sync","unravel","qsync","psync","readrawvalues","resethardware","recallopstats","resetopstats","maisync"],
                "network_clocks":true,
                "install_mmi":true, "network_pingu":true,
                "network_sync":true, "network_syncnew":true,
                "network_set_project_identify":true, "network_checkunit":true,
                "unit_readdress":true,
                "net_unravelunit_matchdb_duplicate_255":true,
                "event_subscriptions":true,
                "session_id":true,
                "quit":true,
                "project":self.project,"network":self.network,"persistent_database":true,
                // Opt-in command-layer LOGIN gate (see Service::set_auth_token_hash):
                // false with the dormant default, true once armed.
                "cgate_auth":self.auth_token_hash.get().is_some()});
            capabilities["repository_max_bytes"] =
                serde_json::Value::from(repository_io::MAX_BYTES);
            capabilities["repository_storage"] =
                serde_json::Value::String("bounded-streamed-atomic-json-v1".to_string());
            capabilities["repository_snapshot_free_reads"] =
                serde_json::json!(["DBGET", "DBGETXML"]);
            capabilities["repository_commit_uncertainty"] = serde_json::json!({
                "applied_reply": repository_io::UNCERTAIN_REPLY,
                "model_matches_replaced_image": true,
                "automatic_retry": false,
                "power_loss_durability_confirmed": false
            });
            capabilities["saved_project_group_dlt_labels"] = serde_json::Value::Bool(
                self.model
                    .lock()
                    .await
                    .saved_project_group_dlt_labels_complete,
            );
            // Keep the new flat flag out of the already recursion-deep json! invocation.
            capabilities["physical_pp_routed_load"] = serde_json::Value::Bool(true);
            capabilities["physical_pp_routed_save"] = serde_json::Value::Bool(true);
            capabilities["physical_pp_routed_methods"] = serde_json::json!([
                "dali", "direct", "edlt", "giu", "goc", "goc2", "gocbyt", "ncc", "paged", "sgiu"
            ]);
            capabilities["physical_pp_routed_save_protection"] =
                serde_json::json!(["none", "checksum", "lock"]);
            capabilities["physical_pp_routed_lock_methods"] =
                serde_json::json!(["direct", "ncc", "paged"]);
            capabilities["physical_pp_routed_unsupported_methods"] = serde_json::json!([]);
            capabilities["physical_pp_routed_lock"] = serde_json::Value::Bool(true);
            capabilities["physical_pp_routed_nvm_commit"] = serde_json::Value::Bool(true);
            capabilities["physical_pp_routed_nvm_delivery_semantics"] = serde_json::Value::String(
                "reply-network-unit-group-operation-correlated-execute-poll-exactly-once-no-replay"
                    .to_string(),
            );
            capabilities["physical_pp_routed_delivery_semantics"] = serde_json::Value::String(
                "reply-network-unit-parameter-tag-correlated-exactly-once-no-replay".to_string(),
            );
            capabilities["physical_pp_routed_state_scope"] =
                serde_json::Value::String("owned-session-target-network".to_string());
            capabilities["unit_readdress_routed"] = serde_json::Value::Bool(true);
            capabilities["unit_readdress_routed_max_hops"] = serde_json::Value::from(6);
            capabilities["unit_readdress_routed_delivery_semantics"] = serde_json::Value::String(
                "reply-network-route-source-destination-ack-correlated-exactly-once-no-replay"
                    .to_string(),
            );
            capabilities["unit_readdress_routed_state_scope"] =
                serde_json::Value::String("target-network-volatile-cache-only".to_string());
            capabilities["unit_readdress_routed_physical_persistence_verified"] =
                serde_json::Value::Bool(false);
            capabilities["full_cgate_command_path_coverage"] = serde_json::Value::Bool(
                inventory_paths == 434 && fail_closed_paths == 0 && rejected_paths == 0,
            );
            capabilities["cgate_inventory_paths"] = serde_json::json!(inventory_paths);
            capabilities["cgate_non_obsolete_paths"] = serde_json::json!(non_obsolete_paths);
            capabilities["cgate_physical_paths"] = serde_json::json!(physical_paths);
            capabilities["cgate_local_session_paths"] = serde_json::json!(local_paths);
            capabilities["cgate_fail_closed_paths"] = serde_json::json!(fail_closed_paths);
            capabilities["cgate_obsolete_paths"] = serde_json::json!(obsolete_paths);
            capabilities["cgate_rejected_paths"] = serde_json::json!(rejected_paths);
            let (runtime_generation, runtime_pci) = self.current_pci_epoch().await;
            capabilities["pci_generation"] = serde_json::json!(runtime_generation);
            capabilities["pci_connected"] = serde_json::json!(runtime_pci.is_connected());
            capabilities["programming_lane_state"] =
                serde_json::json!(match runtime_pci.programming_lane_state() {
                    ProgrammingLaneState::Ready => "ready",
                    ProgrammingLaneState::ReconnectRequired => "reconnect-required",
                });
            capabilities["cgate_compatibility_limitations"] = serde_json::json!([
                "vendor-patchset-zip",
                "vendor-repository-archive-sqlite-xml-formats",
                "typed-dali-session-selectors",
                "remaining-routed-mutations",
                "native-access-handler-and-tls-client-identity-matrix",
                "device-family-topology-timing-power-cycle-hardware-acceptance"
            ]);
            capabilities["label_kfi"] = serde_json::Value::Bool(true);
            capabilities["label_management_routed"] = serde_json::Value::Bool(true);
            capabilities["label_management_routed_commands"] =
                serde_json::json!(["clear", "clearedlt", "kfiget", "kfiset", "factorydefault"]);
            capabilities["label_management_routed_max_hops"] = serde_json::Value::from(6);
            capabilities["label_management_routed_delivery_semantics"] = serde_json::Value::String(
                "pci-confirmed-exactly-once-route-unit-tag-correlated-no-replay".to_string(),
            );
            capabilities["net_unravel"] = serde_json::Value::Bool(true);
            capabilities["net_unravel_direct_safe_planner"] = serde_json::Value::Bool(true);
            capabilities["net_unravel_routed_safe_planner"] = serde_json::Value::Bool(true);
            capabilities["net_unravel_routed_max_hops"] = serde_json::json!(6);
            capabilities["net_unravel_routed_state_scope"] =
                serde_json::Value::String("target-network-only".to_string());
            capabilities["net_unravel_routed_delivery_semantics"] = serde_json::Value::String(
                "reply-network-route-and-serial-correlated-exactly-once-no-replay".to_string(),
            );
            capabilities["net_unravel_physical_persistence_accepted"] =
                serde_json::Value::Bool(false);
            capabilities["network_project_identify"] = serde_json::Value::Bool(true);
            capabilities["label_clear"] = serde_json::Value::Bool(true);
            capabilities["edlt_widget_groups"] = serde_json::Value::Bool(true);
            capabilities["edlt_extended_firmware"] = serde_json::Value::Bool(true);
            capabilities["edlt_applications"] = serde_json::Value::Bool(true);
            capabilities["edlt_sync_metadata_routed"] = serde_json::Value::Bool(true);
            capabilities["edlt_sync_metadata_routed_fields"] = serde_json::json!([
                "FirmwareVersion",
                "Application",
                "Application2",
                "WidgetGroups"
            ]);
            capabilities["edlt_sync_metadata_routed_max_hops"] = serde_json::Value::from(6);
            capabilities["edlt_sync_metadata_routed_delivery_semantics"] =
                serde_json::Value::String(
                    "reply-network-unit-parameter-tag-count-correlated-exactly-once".to_string(),
                );
            capabilities["pp_local_administration"] = serde_json::json!([
                "cancel_lock",
                "catalog_info",
                "debug",
                "get_raw_data",
                "get_unit_catalog",
                "get_unit_spec",
                "list_catalog_numbers",
                "list_lock",
                "load_from_file",
                "patch_version",
                "reload_catalog",
                "set_raw_data",
                "units"
            ]);
            capabilities["pp_catalog_scope"] =
                serde_json::Value::String("configured-unitspec-directory-only".to_string());
            capabilities["pp_raw_session_memory"] = serde_json::Value::Bool(true);
            capabilities["pp_write_patch"] = serde_json::Value::Bool(true);
            capabilities["pp_write_patch_manifest"] = serde_json::json!({
                "schema":pp_patch::SCHEMA,
                "project_path":format!("%{}%/{}", self.project, pp_patch::PROJECT_MANIFEST),
                "fallback_path":pp_patch::PROJECT_MANIFEST,
                "vendor_patchset_zip":false,
                "simulate":true,
                "expected_sha256":true,
                "verified_physical_pipeline":true,
                "firmware_comparison":"native-case-sensitive-lexical-inclusive",
                "catalogue_missing":"reject-constrained-selector",
                "exact_one_live_identity":true,
                "patch_version_parameter":242,
                "reserved_target_version":255,
                "effective_maximum_patch_bytes":136,
                "version_precondition":"admitted-current-or-verified-already-target",
                "readback":true,
                "full_second_verification":true,
                "commit_manifest_revision_guard":true,
                "durable_provenance":["PatchVersion", "PatchManifestSha256", "PatchManifestVersion"],
                "automatic_retry":false
            });
            capabilities["programmer_queue"] = serde_json::Value::Bool(true);
            capabilities["programmer_commands"] = serde_json::json!([
                "add_instruction",
                "cancel_instruction",
                "create",
                "delete",
                "list",
                "status",
                "test",
                "trigger"
            ]);
            capabilities["programmer_execution"] = serde_json::Value::Bool(true);
            capabilities["programmer_instruction_types"] = serde_json::json!([
                "test",
                "pp_copy",
                "pp_save",
                "pp_set",
                "pp_end",
                "pp_unlock",
                "dali_read",
                "dali_program",
                "dali"
            ]);
            capabilities["programmer_delivery_semantics"] = serde_json::Value::String(
                "source-correlated-exactly-once-no-automatic-replay".to_string(),
            );
            capabilities["programmer_runtime_persistence"] = serde_json::Value::Bool(false);
            capabilities["deploy_queue_commands"] =
                serde_json::json!(["add", "delete", "delete_all", "list", "retry"]);
            capabilities["deploy_queue_local_administration"] =
                serde_json::json!(["delete", "delete_all", "list"]);
            capabilities["deploy_queue_empty_programmer_add"] = serde_json::Value::Bool(true);
            capabilities["deploy_queue_execution"] = serde_json::Value::Bool(true);
            capabilities["deploy_queue_retry"] = serde_json::Value::Bool(true);
            capabilities["deploy_queue_receipt"] =
                serde_json::Value::String("accepted-before-terminal-state".to_string());
            capabilities["deploy_queue_delivery_semantics"] = serde_json::Value::String(
                "first-fault-stop-no-automatic-replay-explicit-retry".to_string(),
            );
            capabilities["deploy_queue_runtime_persistence"] = serde_json::Value::Bool(false);
            capabilities["deploy_queue_event_delivery"] = serde_json::json!([
                "deploy-queue.updated-entries",
                "deploy-queue.started",
                "deploy-queue.ended"
            ]);
            capabilities["deploy_queue_debug_events"] = serde_json::Value::Bool(true);
            // Native C-Gate 3.4.0.2001 runs one task group at a time and
            // echoes instruction replies to the ADD_INSTRUCTION connection
            // (native_cgate_programmer_lifecycle.json).
            capabilities["deploy_queue_serial_execution"] = serde_json::Value::Bool(true);
            capabilities["programmer_instruction_reply_echo"] = serde_json::Value::Bool(true);
            capabilities["broadcast_event"] = serde_json::Value::Bool(true);
            capabilities["broadcast_event_code"] = serde_json::Value::from(703);
            capabilities["broadcast_event_level"] = serde_json::Value::from(3);
            capabilities["broadcast_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["broadcast_event_persistence"] = serde_json::Value::Bool(false);
            capabilities["document_framing"] = serde_json::Value::Bool(true);
            capabilities["database_documents"] = serde_json::Value::Bool(true);
            capabilities["database_document_scope"] = serde_json::json!([
                "scalar-field",
                "typed-unit",
                "typed-level",
                "typed-netvar",
                "typed-group",
                "typed-application",
                "typed-network",
                "typed-network-with-unit"
            ]);
            capabilities["database_document_network_units"] = serde_json::Value::Bool(true);
            capabilities["database_network_languages"] = serde_json::Value::Bool(true);
            capabilities["database_network_language_operations"] = serde_json::json!([
                "DBADD Languages",
                "DBADD Language",
                "DBGET",
                "DBSET ID",
                "DBSET TagValue",
                "DBDELETE",
                "complete Network XML"
            ]);
            capabilities["database_network_language_physical_io"] = serde_json::Value::Bool(false);
            capabilities["database_document_configured_network"] =
                serde_json::Value::String("same-address-same-interface-binding".to_string());
            capabilities["database_document_physical_io"] = serde_json::Value::Bool(false);
            capabilities["legacy_database_local_commands"] = serde_json::json!([
                "dbadd",
                "dbcopy",
                "dbnew",
                "dbrenamenet",
                "dbrenamenetsafe",
                "dbset",
                "dbtaglist"
            ]);
            capabilities["legacy_database_physical_commands"] =
                serde_json::json!(["dbcreate", "dbupdate", "dbverify"]);
            capabilities["legacy_database_fail_closed"] = serde_json::json!([]);
            capabilities["legacy_database_incomplete_oid_objects"] = serde_json::Value::Bool(true);
            capabilities["legacy_database_recursive_copy"] = serde_json::Value::Bool(true);
            capabilities["legacy_database_physical_refresh"] = serde_json::Value::Bool(true);
            capabilities["legacy_database_verify_differences"] = serde_json::Value::Bool(true);
            capabilities["legacy_database_selected_project_tags"] = serde_json::Value::Bool(true);
            capabilities["legacy_database_unique_address_repair"] = serde_json::Value::Bool(true);
            capabilities["legacy_database_configured_project_rename"] =
                serde_json::Value::Bool(false);
            capabilities["project_archive_restore"] =
                serde_json::Value::String("cmqttd-internal".to_string());
            capabilities["project_rename_secondary"] = serde_json::Value::Bool(true);
            capabilities["project_copy"] = serde_json::Value::String("cmqttd-internal".to_string());
            capabilities["project_delete_secondary"] =
                serde_json::Value::String("cmqttd-internal".to_string());
            capabilities["repository_list"] = serde_json::Value::Bool(true);
            capabilities["repository_type"] = serde_json::Value::String("cmqttd-json".to_string());
            capabilities["project_dirfull"] = serde_json::Value::Bool(true);
            capabilities["general_object_commands"] = serde_json::json!([
                "broadcast_event",
                "comments",
                "new",
                "oid",
                "report",
                "show",
                "tree",
                "treexml",
                "treexmldetail"
            ]);
            capabilities["tree_inventory_source"] = serde_json::Value::String(
                "observed-physical-cache-plus-durable-database-objects".to_string(),
            );
            capabilities["tree_implicit_physical_scan"] = serde_json::Value::Bool(false);
            capabilities["new_objects_database_only"] = serde_json::Value::Bool(true);
            capabilities["oid_factory"] =
                serde_json::Value::String("non-resolvable-rfc4122-version-1".to_string());
            capabilities["comment_syntax"] =
                serde_json::json!({"untagged": "silent", "tagged": "syntax-error"});
            capabilities["database_json_commands"] =
                serde_json::json!(["nac_objects_list", "nac_routing_table", "nac_tagmap"]);
            capabilities["database_json_nac_object_definitions"] = serde_json::Value::Bool(false);
            capabilities["database_json_tagmap_scope"] =
                serde_json::Value::String("network-application-group-level-tags".to_string());
            capabilities["event_channel_catalog"] = serde_json::json!([
                "deploy-queue.updated-entries",
                "deploy-queue.debug",
                "deploy-queue.started",
                "deploy-queue.ended"
            ]);
            capabilities["event_channel_session_subscriptions"] = serde_json::Value::Bool(true);
            capabilities["advisory_locks"] =
                serde_json::Value::String("session-scoped-durable-database-objects".to_string());
            capabilities["config_commands"] = serde_json::json!([
                "get", "info", "load", "obget", "obreset", "obset", "save", "set"
            ]);
            capabilities["config_catalog_parameters"] = serde_json::Value::from(148);
            capabilities["config_get_parameters"] = serde_json::Value::from(122);
            capabilities["config_persistence"] =
                serde_json::Value::String("cmqttd-json".to_string());
            capabilities["config_runtime_reconfiguration"] = serde_json::Value::Bool(false);
            capabilities["config_command_admission_numeric_ip"] = serde_json::Value::Bool(true);
            capabilities["config_command_admission_localhost"] = serde_json::Value::Bool(true);
            capabilities["config_command_admission_hostnames"] = serde_json::Value::Bool(true);
            capabilities["config_command_admission_tls"] = serde_json::Value::Bool(true);
            capabilities["config_command_admission_ipv4_mapped"] = serde_json::Value::Bool(true);
            capabilities["config_event_transport_server"] = serde_json::Value::Bool(true);
            capabilities["config_event_transport_socket"] = serde_json::Value::Bool(true);
            capabilities["config_event_server_command_admission"] = serde_json::Value::Bool(true);
            capabilities["config_event_server_tls_loopback"] = serde_json::Value::Bool(true);
            capabilities["config_command_accept_diagnostics"] = serde_json::Value::Bool(true);
            capabilities["config_event_catalogue_complete"] = serde_json::Value::Bool(false);
            {
                use crate::config::disposition::{
                    names_with, ConfigDisposition, CONFIG_DISPOSITIONS,
                };
                capabilities["config_restart_effects"] =
                    serde_json::json!(names_with(ConfigDisposition::Restart));
                capabilities["config_live_effects"] =
                    serde_json::json!(names_with(ConfigDisposition::Live));
                capabilities["config_dispositions"] = CONFIG_DISPOSITIONS
                    .iter()
                    .map(|entry| (entry.name.to_string(), entry.disposition.as_str().into()))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
                capabilities["config_disposition_counts"] = ConfigDisposition::ALL
                    .iter()
                    .map(|disposition| {
                        (
                            disposition.as_str().to_string(),
                            names_with(*disposition).len().into(),
                        )
                    })
                    .collect::<serde_json::Map<_, _>>()
                    .into();
            }
            capabilities["config_native_obget_missing_reply_repaired"] =
                serde_json::Value::Bool(true);
            capabilities["file_commands"] =
                serde_json::json!(["delete", "dir", "download", "ls", "mkdir", "sha256", "upload"]);
            capabilities["file_storage"] = serde_json::Value::String("cmqttd-json".to_string());
            capabilities["file_binary_transfer"] = serde_json::Value::String(
                "base64-here-document-and-345-347-346-envelope".to_string(),
            );
            capabilities["file_host_filesystem"] = serde_json::Value::Bool(false);
            capabilities["port_commands"] =
                serde_json::json!(["cniscan", "cniscan2", "iflist", "list", "probe", "refresh"]);
            capabilities["port_discovery_protocols"] =
                serde_json::json!(["legacy-cni-udp-30718", "cni2-ccp-udp-20050"]);
            capabilities["port_probe_types"] =
                serde_json::json!(["serial", "socket", "cni", "wiser", "etherlite"]);
            capabilities["access_commands"] =
                serde_json::json!(["add", "delete", "list", "load", "save"]);
            capabilities["access_persistence"] =
                serde_json::Value::String("cmqttd-json".to_string());
            capabilities["access_host_filesystem"] = serde_json::Value::Bool(false);
            capabilities["access_password_list_redacted"] = serde_json::Value::Bool(true);
            capabilities["access_unresolved_address_poisoning_repaired"] =
                serde_json::Value::Bool(true);
            capabilities["access_loopback_recovery"] = serde_json::Value::Bool(true);
            capabilities["access_connection_admission"] = serde_json::Value::Bool(true);
            capabilities["access_admission_mode"] =
                serde_json::Value::String("compatibility-bootstrap-then-explicit".to_string());
            capabilities["access_token_recovery_admission"] = serde_json::Value::Bool(true);
            capabilities["access_global_command_level_matrix"] = serde_json::Value::Bool(false);
            capabilities["access_native_handler_probe_levels"] = serde_json::Value::Array(
                native_probed_commands()
                    .map(|(path, level)| serde_json::json!({"path": path, "minimum": level.name()}))
                    .collect(),
            );
            capabilities["cgl_import"] = serde_json::Value::Bool(true);
            capabilities["cgl_export"] = serde_json::Value::Bool(true);
            capabilities["cgl_scope"] = serde_json::Value::String(
                "native-cgl-1.1-label-graph-bridge-unit-routes".to_string(),
            );
            // CGL moves project labels only; programming a controller is the
            // controller software's job and the native import sends no PCI traffic.
            capabilities["cgl_controller_side_effects"] = serde_json::Value::Bool(false);
            capabilities["cgl_pci_traffic"] = serde_json::Value::Bool(false);
            capabilities["cgl_application_export_order"] =
                serde_json::Value::String("tracked-creation-with-unknown-legacy-prefix".into());
            capabilities["cgl_group_level_export_order"] =
                serde_json::Value::String("address-order-native-order-unverified".into());
            capabilities["applications_catalog"] = serde_json::Value::String(
                "configured-unitspec-directory-applications.xml".to_string(),
            );
            capabilities["network_calculator"] =
                serde_json::Value::String("configured-cbusunits-database-records".to_string());
            capabilities["network_calculator_physical_measurement"] =
                serde_json::Value::Bool(false);
            capabilities["repository_use"] = serde_json::Value::Bool(true);
            capabilities["project_repair"] = serde_json::Value::Bool(true);
            capabilities["portable_repository_transforms"] = serde_json::json!([
                "migrate_sql",
                "project",
                "sql_to_xml",
                "sql_to_xml_cgate2",
                "xml_to_sql"
            ]);
            capabilities["portable_repository_sqlite_schema"] =
                serde_json::Value::String("cmqttd-portable-project-v14".to_string());
            capabilities["vendor_repository_transforms"] = serde_json::Value::Bool(false);
            capabilities["macro_execution"] = serde_json::Value::Bool(true);
            capabilities["macro_storage"] =
                serde_json::Value::String("controlled-file-namespace".to_string());
            capabilities["shutdown_confirm"] = serde_json::Value::Bool(true);
            capabilities["restart_confirm_exit_code"] = serde_json::json!(126);
            capabilities["java_unimplemented_roots"] = serde_json::json!(JAVA_UNIMPLEMENTED_ROOTS);
            capabilities["java_partial_roots"] = serde_json::json!([
                "CI",
                "DEBUG",
                "STORE",
                "SAVE_TO_NVM",
                "TEST_RESPONSE",
                "DBGETMETA",
                "ID"
            ]);
            capabilities["allow_recall_write"] =
                serde_json::json!(Self::recall_write_enabled(&*self.model.lock().await));
            capabilities["unit_byte_reads"] = serde_json::json!({"RECALL":8,"GETSTATUS":16});
            capabilities["apiver_profile"] = serde_json::json!("3.4.0.2001-default");
            capabilities["log_extract"] = serde_json::Value::Bool(true);
            capabilities["convertunit_database"] = serde_json::Value::Bool(true);
            capabilities["test_spam_commands"] =
                serde_json::json!(["ereport", "lighting", "list", "stop"]);
            capabilities["access_control_commands"] = serde_json::json!(["close", "lock"]);
            capabilities["access_control_reports"] = serde_json::json!([
                "close_access_point",
                "lock_access_point",
                "access_point_left_open",
                "access_point_forced_open",
                "access_point_closed",
                "exit_request",
                "access_request_valid",
                "access_request_invalid"
            ]);
            capabilities["access_control_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["access_control_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["native_family_help_roots"] = serde_json::json!([
                "applications",
                "calculator",
                "cgl",
                "clock",
                "enable",
                "ereport",
                "identify",
                "lighting",
                "repository",
                "shortmessage",
                "temperature",
                "test_spam",
                "transform",
                "trigger"
            ]);
            capabilities["bridged_read_only_discovery"] = serde_json::Value::Bool(true);
            capabilities["bridged_syncnew_general"] = serde_json::Value::Bool(true);
            capabilities["bridged_project_identity_write"] = serde_json::Value::Bool(true);
            capabilities["physical_application_routed_control"] = serde_json::Value::Bool(true);
            capabilities["physical_application_routed_families"] = serde_json::json!([
                "lighting",
                "trigger",
                "enable-set",
                "network-management",
                "aircon",
                "audio",
                "security",
                "measurement",
                "media-transport",
                "telephony",
                "identify",
                "short-message",
                "error-reporting",
                "access-control",
                "dynamic-label",
                "clock",
                "temperature",
                "named-scene-playback"
            ]);
            capabilities["specialist_application_routed_families"] = serde_json::json!([
                "aircon",
                "audio",
                "security",
                "measurement",
                "media-transport",
                "telephony",
                "identify",
                "short-message",
                "error-reporting",
                "access-control"
            ]);
            capabilities["specialist_application_routed_max_hops"] = serde_json::Value::from(6);
            capabilities["specialist_application_routed_readback"] = serde_json::Value::Bool(false);
            capabilities["physical_application_routed_commands"] = serde_json::json!([
                "ON",
                "OFF",
                "RAMP",
                "TERMINATERAMP",
                "LIGHTING ON",
                "LIGHTING OFF",
                "LIGHTING RAMP",
                "LIGHTING STOP",
                "LIGHTING TERMINATERAMP",
                "DO lighting",
                "TRIGGER EVENT",
                "TRIGGER INDICATORKILL",
                "ENABLE SET",
                "NET LEARN",
                "NETWORK LOCATE UNIT",
                "NETWORK LOCATE APP",
                "NETWORK LOCATE GROUP",
                "NETWORK LOCATE SERIAL",
                "AIRCON *",
                "AUDIO *",
                "SECURITY *",
                "MEASUREMENT DATA",
                "MEDIATRANSPORT *",
                "TELEPHONY *",
                "IDENTIFY *",
                "SHORTMESSAGE *",
                "EREPORT MESSAGE",
                "ACCESS_CONTROL CLOSE|LOCK",
                "LIGHTING LABEL|UNICODELABEL",
                "TRIGGER LABEL|UNICODELABEL",
                "ENABLE LABEL",
                "CLOCK DATE|TIME|REQUEST_REFRESH",
                "TEMPERATURE BROADCAST",
                "SCENE PLAY"
            ]);
            capabilities["physical_application_routed_delivery_semantics"] =
                serde_json::Value::String(
                    "pci-confirmed-exactly-once-no-replay-no-device-readback".to_string(),
                );
            capabilities["physical_application_routed_state_scope"] =
                serde_json::Value::String("target-network-only".to_string());
            capabilities["physical_application_routed_readback"] = serde_json::Value::Bool(false);
            capabilities["bridged_mutation_commands"] = serde_json::json!([
                "LIGHTING",
                "DO lighting",
                "TRIGGER",
                "ENABLE SET",
                "NET LEARN",
                "NETWORK LOCATE",
                "AIRCON",
                "AUDIO",
                "SECURITY",
                "MEASUREMENT DATA",
                "MEDIATRANSPORT",
                "TELEPHONY",
                "IDENTIFY",
                "SHORTMESSAGE",
                "EREPORT MESSAGE",
                "ACCESS_CONTROL",
                "LIGHTING|TRIGGER|ENABLE LABEL",
                "LABEL CLEAR|CLEAREDLT|KFIGET|KFISET",
                "DO FactoryDefault",
                "CLOCK",
                "TEMPERATURE BROADCAST",
                "SCENE PLAY",
                "NET SET_PROJECT_IDENTIFY",
                "NET UNRAVEL",
                "NET UNRAVELUNIT",
                "DO UNRAVEL",
                "SET Address",
                "PP SAVE",
                "PP SAVE_TO_SOURCE"
            ]);
            capabilities["bridged_read_only_commands"] = serde_json::json!([
                "DBNETWORKPATH",
                "NET PINGU",
                "NET SYNC",
                "NET SYNCNEW",
                "NET CHECKUNIT",
                "DO SYNC",
                "PP LOAD"
            ]);
            capabilities["bridged_network_max_hops"] = serde_json::Value::from(6);
            capabilities["net_catalog_commands"] =
                serde_json::json!(["create", "delete", "flush", "list", "load", "rename", "save"]);
            capabilities["net_catalog_storage"] =
                serde_json::Value::String("cmqttd-json".to_string());
            capabilities["net_catalog_file_storage"] =
                serde_json::Value::String("cmqttd-internal".to_string());
            capabilities["net_learn"] = serde_json::Value::Bool(true);
            capabilities["network_locate"] = serde_json::Value::Bool(true);
            capabilities["network_management_routed"] = serde_json::Value::Bool(true);
            capabilities["network_management_routed_selectors"] =
                serde_json::json!(["learn", "unit", "application", "group", "serial"]);
            capabilities["network_management_routed_max_hops"] = serde_json::Value::from(6);
            capabilities["network_management_routed_readback"] = serde_json::Value::Bool(false);
            capabilities["network_management_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-exactly-once-no-replay".to_string());
            capabilities["dynamic_labels_routed"] = serde_json::Value::Bool(true);
            capabilities["clock_control_routed"] = serde_json::Value::Bool(true);
            capabilities["temperature_broadcast_routed"] = serde_json::Value::Bool(true);
            capabilities["named_scene_playback_routed"] = serde_json::Value::Bool(true);
            capabilities["routed_scene_preflight"] =
                serde_json::Value::String("all-target-routes-before-first-write".to_string());
            capabilities["net_lifecycle_commands"] =
                serde_json::json!(["close", "open", "unravel", "topology_explore"]);
            capabilities["net_lifecycle_fail_closed"] = serde_json::json!([]);
            capabilities["net_open_close_preserves_mqtt"] = serde_json::Value::Bool(true);
            capabilities["project_runtime_start_stop"] = serde_json::Value::Bool(true);
            capabilities["topology_explore"] = serde_json::Value::Bool(true);
            capabilities["topology_explore_physical"] = serde_json::Value::Bool(true);
            capabilities["topology_explore_transient_interfaces"] =
                serde_json::json!(["cni", "serial", "socket", "wiser"]);
            capabilities["aircon_control"] = serde_json::Value::Bool(true);
            capabilities["aircon_application"] = serde_json::Value::from(172);
            capabilities["aircon_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-broadcast".to_string());
            capabilities["aircon_commands"] = serde_json::json!([
                "refresh",
                "set_ward_off",
                "set_ward_on",
                "set_zone_hvac_mode",
                "set_zone_humidity_mode",
                "set_hvac_upper_guard_limit",
                "set_hvac_lower_guard_limit",
                "set_hvac_setback_limit",
                "set_humidity_upper_guard_limit",
                "set_humidity_lower_guard_limit",
                "set_humidity_setback_limit"
            ]);
            capabilities["aircon_reports"] = serde_json::json!([
                "hvac_schedule_entry",
                "humidity_schedule_entry",
                "zone_hvac_plant_status",
                "zone_humidity_plant_status",
                "zone_temperature",
                "zone_humidity",
                "set_plant_hvac_level",
                "set_plant_humidity_level"
            ]);
            capabilities["aircon_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["aircon_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["audio_control"] = serde_json::Value::Bool(true);
            capabilities["audio_application"] = serde_json::Value::from(205);
            capabilities["audio_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-broadcast".to_string());
            capabilities["audio_commands"] = serde_json::json!([
                "current_feed",
                "dynamic_1",
                "dynamic_2",
                "high_priority",
                "mute",
                "next_feed",
                "next_language",
                "off",
                "on",
                "output_common_control",
                "output_device_status_request",
                "output_error_code",
                "previous_feed",
                "ramp",
                "request_current_feed",
                "set_feed",
                "terminateramp",
                "zone_descriptor_request",
                "zone_feed_label_request"
            ]);
            capabilities["audio_events"] = serde_json::json!([
                "current_feed",
                "dynamic_1",
                "dynamic_2",
                "high_priority",
                "mute",
                "next_feed",
                "next_language",
                "off",
                "on",
                "output_common_control",
                "output_device_status_request",
                "output_error_code",
                "previous_feed",
                "ramp",
                "request_current_feed",
                "set_feed",
                "terminateramp",
                "zone_descriptor_request",
                "zone_feed_label_request",
                "label",
                "load_icon"
            ]);
            capabilities["audio_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["audio_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["security_control"] = serde_json::Value::Bool(true);
            capabilities["security_application"] = serde_json::Value::from(208);
            capabilities["security_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-broadcast".to_string());
            capabilities["security_commands"] = serde_json::json!([
                "status_request",
                "arm",
                "tamper",
                "raise_alarm",
                "emulate_keypad",
                "display_message",
                "request_zone_name"
            ]);
            capabilities["security_reports"] = serde_json::json!([
                "system_arm",
                "exit_delay_started",
                "entry_delay_started",
                "alarm_on",
                "alarm_off",
                "tamper_on",
                "tamper_off",
                "panic_activated",
                "panic_cleared",
                "zone_unsealed",
                "zone_sealed",
                "zone_open",
                "zone_short",
                "zone_isolated",
                "low_battery_detected",
                "low_battery_corrected",
                "battery_charging",
                "zone_name",
                "status_report_1",
                "status_report_2",
                "password_entry_status",
                "mains_failure",
                "mains_restored",
                "arm_ready",
                "arm_not_ready",
                "current_alarm_type",
                "line_cut_alarm",
                "arm_failed",
                "fire_alarm",
                "gas_alarm",
                "other_alarm"
            ]);
            capabilities["security_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["security_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["measurement_control"] = serde_json::Value::Bool(true);
            capabilities["measurement_application"] = serde_json::Value::from(228);
            capabilities["measurement_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-broadcast".to_string());
            capabilities["measurement_commands"] = serde_json::json!(["data"]);
            capabilities["measurement_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["measurement_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["mediatransport_control"] = serde_json::Value::Bool(true);
            capabilities["mediatransport_application"] = serde_json::Value::from(192);
            capabilities["mediatransport_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-broadcast".to_string());
            capabilities["mediatransport_retry_policy"] =
                serde_json::Value::String("exactly-once-no-replay".to_string());
            capabilities["mediatransport_commands"] = serde_json::json!([
                "stop",
                "play",
                "pause",
                "set_category",
                "set_selection",
                "set_track",
                "shuffle",
                "repeat",
                "next_category",
                "next_selection",
                "next_track",
                "forward",
                "rewind",
                "source_power",
                "total_tracks",
                "status_request",
                "enumerate",
                "enumeration_size",
                "track_name",
                "selection_name",
                "category_name"
            ]);
            capabilities["mediatransport_reports"] =
                capabilities["mediatransport_commands"].clone();
            capabilities["mediatransport_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["mediatransport_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["telephony_control"] = serde_json::Value::Bool(true);
            capabilities["telephony_application"] = serde_json::Value::from(224);
            capabilities["telephony_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-broadcast".to_string());
            capabilities["telephony_commands"] = serde_json::json!([
                "clear_diversion",
                "divert",
                "isolate_secondary_outlet",
                "recall_last_number_request",
                "reject_incoming_call"
            ]);
            capabilities["telephony_reports"] = serde_json::json!([
                "line_on_hook",
                "line_off_hook",
                "dial_out_failure",
                "dial_in_failure",
                "ringing",
                "last_number",
                "internet_connection_request_made"
            ]);
            capabilities["telephony_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["telephony_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["telephony_minimum_access_level"] =
                serde_json::Value::String("Program".to_string());
            capabilities["telephony_access_level_enforced"] = serde_json::Value::Bool(true);
            capabilities["identify_control"] = serde_json::Value::Bool(true);
            capabilities["identify_application"] = serde_json::Value::from(APP_IDENTIFY);
            capabilities["identify_commands"] =
                serde_json::json!(["off", "on", "ramp", "terminateramp"]);
            capabilities["identify_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-exactly-once-no-replay".to_string());
            capabilities["identify_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["identify_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["shortmessage_control"] = serde_json::Value::Bool(true);
            capabilities["shortmessage_application"] = serde_json::Value::from(APP_SHORT_MESSAGE);
            capabilities["shortmessage_commands"] = serde_json::json!(["refresh", "send"]);
            capabilities["shortmessage_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-exactly-once-no-replay".to_string());
            capabilities["shortmessage_send_compatibility"] = serde_json::Value::String(
                "repaired-coherent-utf8-native-decoder-layout".to_string(),
            );
            capabilities["shortmessage_native_3_4_malformed_send_reproduced"] =
                serde_json::Value::Bool(false);
            capabilities["shortmessage_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["shortmessage_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["ereport_control"] = serde_json::Value::Bool(true);
            capabilities["ereport_application"] = serde_json::Value::from(APP_ERROR_REPORTING);
            capabilities["ereport_commands"] = serde_json::json!(["message"]);
            capabilities["ereport_delivery_semantics"] =
                serde_json::Value::String("pci-confirmed-exactly-once-no-replay".to_string());
            capabilities["ereport_event_fanout"] = serde_json::Value::Bool(true);
            capabilities["ereport_mqtt_state"] = serde_json::Value::Bool(false);
            capabilities["dali_core_commands"] = serde_json::Value::from(48);
            capabilities["dali_emergency_commands"] = serde_json::Value::from(14);
            capabilities["dali_physical_leaf_commands"] = serde_json::Value::from(103);
            capabilities["dali_local_help_roots"] = serde_json::Value::from(6);
            capabilities["dali_specialized_local_leaf_commands"] = serde_json::Value::from(19);
            capabilities["dali_specialized_physical_leaf_commands"] = serde_json::Value::from(41);
            capabilities["dali_specialized_commands_fail_closed"] = serde_json::Value::from(0);
            capabilities["dali_full_compatibility"] = serde_json::Value::Bool(false);
            capabilities["dali_extended_cal"] = serde_json::Value::Bool(true);
            capabilities["dali_delivery_semantics"] =
                serde_json::Value::String("source-correlated-exactly-once-no-replay".to_string());
            capabilities["dali_auto_poll_limit"] = serde_json::Value::from(10);
            capabilities["dali_native_help_paths"] = serde_json::Value::from(128);
            capabilities["dali_session_ext_only"] = serde_json::Value::Bool(true);
            capabilities["dali_session_extended_proxy"] = dali_specialized::proxy_capabilities();
            capabilities["dali_session_typed_device_plans"] =
                serde_json::Value::String("complete-extract-and-typed-deploy".to_string());
            capabilities["dali_session_typed_extract_plans"] = serde_json::json!([
                "DALI_ONLY",
                "FULL",
                "REFRESH_STATUS_INFO",
                "RETRIEVE_RECONCILE",
                "COND_QUICK",
                "COND_EXTENDED",
                "RESCAN_FAULT"
            ]);
            capabilities["dali_session_typed_extract_plans_remaining"] = serde_json::json!([]);
            capabilities["dali_session_conditional_extract_commit"] = serde_json::Value::String(
                "atomic-before-address-unknown-step-by-step-after".to_string(),
            );
            capabilities["dali_session_address_unknown_budget"] =
                serde_json::json!({"max_polls": 67, "poll_interval_ms": 3000});
            capabilities["dali_session_typed_deploy_plans"] =
                serde_json::json!(["EXT_ONLY", "DALI_ONLY", "FULL"]);
            capabilities["dali_session_typed_deploy_plans_remaining"] = serde_json::json!([]);
            capabilities["dali_session_typed_deploy_model_validation"] =
                serde_json::Value::String("complete-plan-before-io".to_string());
            capabilities["dali_session_typed_deploy_failure"] =
                serde_json::Value::String("stop-at-first-fault-no-rollback-no-replay".to_string());
            capabilities["dali_session_typed_deploy_readback"] =
                serde_json::Value::String("none-native".to_string());
            capabilities["dali_commissioning_journal"] =
                serde_json::Value::String("cmqttd-dali-commissioning-journal-v1".to_string());
            self.move_journal_capabilities(&mut capabilities);
            return ok(tag, vec![capabilities.to_string()], "200 OK");
        }
        if verb == "HELP" && sub == "DALI" {
            return dali::help(tag, &upper[1..])
                .unwrap_or_else(|| err(tag, 400, "400 Syntax Error: DALI command not found"));
        }
        if verb == "DALI" {
            return self.dali(tag, &cmd.body, &words, &upper).await;
        }
        if verb == "CONFIG" {
            return self.config(client, tag, &cmd.body, &words, &upper).await;
        }
        if verb == "ACCESS" || (verb == "HELP" && sub == "ACCESS") {
            return self.access(client, tag, &words, &upper).await;
        }
        if verb == "FILE" {
            return self.file(tag, &cmd.body, None).await;
        }
        if verb == "RUN" {
            return self.run_macro(client, tag, &cmd.body).await;
        }
        if verb == "STOP" {
            return self.stop_background(tag, &words).await;
        }
        if verb == "TEST_SPAM" {
            return self.test_spam(tag, &words, &upper).await;
        }
        if verb == "LOG" && sub == "EXTRACT" {
            return self.log_extract(tag, &cmd.body).await;
        }
        if verb == "APPLICATIONS" && sub == "GET_CATALOG" {
            let model = self.model.lock().await;
            return applications_get_catalog(&model, tag, &words);
        }
        if verb == "CALCULATOR" && sub == "TEST" {
            let mut model = self.model.lock().await;
            model.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            return calculator::command(&model, tag, &words);
        }
        if verb == "CGL" && sub == "EXPORT" {
            let model = self.model.lock().await;
            let current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            return cgl::export(&model, tag, &words, current.as_deref());
        }
        if verb == "CGL" && sub == "IMPORT" {
            let model = self.model.lock().await;
            return cgl::import_without_document(&model, tag, &words);
        }
        if verb == "MEASUREMENT" {
            if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
                return measurement_help(tag);
            }
            if sub != "DATA" {
                return err(tag, 400, "400 Syntax Error.");
            }
            return self.measurement(tag, &words).await;
        }
        if verb == "AIRCON" {
            if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
                return aircon_help(tag);
            }
            // Toolkit's recovered method facade spells the method in lowercase
            // and expects the queued/unknown replies, while the uppercase
            // console grammar keeps its captured native behavior (#160/#180).
            if words[1].bytes().any(|byte| byte.is_ascii_lowercase()) {
                let method = words[1].to_ascii_lowercase();
                if !matches!(
                    method.as_str(),
                    "refresh"
                        | "set_ward_off"
                        | "set_ward_on"
                        | "set_zone_hvac_mode"
                        | "set_zone_humidity_mode"
                        | "set_hvac_upper_guard_limit"
                        | "set_hvac_lower_guard_limit"
                        | "set_hvac_setback_limit"
                        | "set_humidity_upper_guard_limit"
                        | "set_humidity_lower_guard_limit"
                        | "set_humidity_setback_limit"
                ) {
                    return err(tag, 402, &format!("402 method {method} not found"));
                }
                return ok(tag, vec![], "200 OK: queued for sending");
            }
            if !is_aircon_subcommand(sub) {
                return err(tag, 400, "400 Syntax Error.");
            }
            return self.aircon(tag, &words, sub).await;
        }
        if verb == "AUDIO" {
            if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
                return audio_help(tag);
            }
            if !is_audio_subcommand(sub) {
                return err(tag, 400, "400 Syntax Error.");
            }
            return self.audio(tag, &words, sub).await;
        }
        if verb == "SECURITY" {
            if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
                return security_help(tag);
            }
            if !is_security_subcommand(sub) {
                return err(tag, 400, "400 Syntax Error.");
            }
            return self.security(tag, &words, sub).await;
        }
        if verb == "MEDIATRANSPORT" {
            if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
                return mediatransport_help(tag);
            }
            if !is_mediatransport_subcommand(sub) {
                return err(tag, 400, "400 Syntax Error.");
            }
            return self.mediatransport(tag, &words, sub).await;
        }
        if verb == "TELEPHONY" {
            if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
                return telephony_help(tag);
            }
            if !is_telephony_subcommand(sub) {
                return err(tag, 400, "400 Syntax Error.");
            }
            // All five native forms reach missing-object resolution at
            // Operate. Successful physical delivery at that role has not
            // been established, so keep the later Program gate for targets
            // that exist and could send a C-Bus message.
            let probed = true;
            let level = self.ensure_access_level(client).await;
            if level < CgateAccessLevel::Program {
                if probed && level >= CgateAccessLevel::Operate {
                    if let Some(response) = self
                        .telephony_missing_target_before_access(client, tag, &words, sub)
                        .await
                    {
                        return response;
                    }
                }
                if probed {
                    return err(tag, 420, "420 Access denied.");
                }
                return err(
                    tag,
                    420,
                    "420 Access denied: TELEPHONY (Program access required)",
                );
            }
            return self.telephony(tag, &words, sub).await;
        }
        if verb == "IDENTIFY" && is_identify_subcommand(sub) {
            return self.identify(tag, &words, sub).await;
        }
        if verb == "SHORTMESSAGE" && is_shortmessage_subcommand(sub) {
            return self.shortmessage(tag, &cmd.body, &words, sub).await;
        }
        if verb == "EREPORT" && sub == "MESSAGE" {
            return self.ereport(tag, &words).await;
        }
        if matches!(verb, "ACCESSCONTROL" | "ACCESS_CONTROL") && matches!(sub, "CLOSE" | "LOCK") {
            return self.access_control(tag, &words, sub).await;
        }
        if verb == "REPOSITORY" && sub == "LIST" {
            return self.repository_list(tag, &words);
        }
        if verb == "REPOSITORY" && sub == "USE" {
            return self.repository_use(tag, &words);
        }
        if verb == "PROJECT" && sub == "REPAIR" {
            return self.project_repair(tag, &words).await;
        }
        if verb == "TRANSFORM" {
            return self.transform(tag, &words).await;
        }
        if verb == "CMQTT" && sub == "MOVE-JOURNAL" {
            return self.move_journal_command(tag, &words).await;
        }
        if verb == "CMQTT" && sub == "LABELS" && words.len() == 3 {
            let address = words[2];
            // split_unit also matches attribute paths (//P/N/p/U/field), which
            // are not a network or unit scope, so require exactly four parts.
            let valid = self.bound_network(address)
                || (address.trim_start_matches('/').split('/').count() == 4
                    && Server::split_unit(address).is_some_and(|(project, network, _)| {
                        project == self.project && network == self.network
                    }));
            if !valid {
                return err(
                    tag,
                    400,
                    "400 CMQTT LABELS requires the configured network or unit",
                );
            }
            let labels = self.observed_labels.lock().await;
            return ok(
                tag,
                vec![serde_json::json!({
                    "format":"cmqttd-observed-dynamic-labels-v1",
                    "address":address,
                    "requested_address":address,
                    "project":self.project,
                    "network":self.network,
                    "source":"observed-sal-traffic",
                    "observation_scope":"network",
                    "recipient_verified":false,
                    "complete":false,
                    "device_readback":false,
                    "reset_on_reconnect":true,
                    "capacity":MAX_LABEL_OBSERVATIONS,
                    "observations":labels.observations,
                })
                .to_string()],
                "200 OK",
            );
        }
        if verb == "UNIT" && sub == "READMEM" {
            return self.read_memory(tag, &words).await;
        }
        if verb == "UNIT" && sub == "IDENTIFY" {
            if words.len() != 4 {
                return err(tag, 400, "400 UNIT IDENTIFY //PROJECT/NET/p/UNIT attribute");
            }
            let target = Server::split_unit(words[2])
                .filter(|(p, n, _)| *p == self.project && *n == self.network);
            let (Some((_, _, unit)), Ok(attribute)) = (target, words[3].parse::<u8>()) else {
                return err(tag, 400, "400 Invalid unit or attribute");
            };
            let pci = self.pci.read().await.clone();
            return match pci.identify(unit,attribute).await {
                Ok(bytes) => ok(tag,vec![serde_json::json!({"address":words[2],"attribute":attribute,"data_hex":hex::encode(bytes),"source":"physical"}).to_string()],"200 OK"),
                Err(e) => err(tag,502,&format!("502 Identify failed: {e}")),
            };
        }
        // PROGRAMMER and DEPLOY_QUEUE execution is intercepted before the
        // compatibility model. The model owns the native-shaped volatile
        // registry, while these methods execute each accepted instruction
        // through this service's real PP/DALI backends. The split prevents a
        // simulator success from standing in for bus I/O and also gives the
        // worker one place to enforce its no-automatic-replay rule.
        if verb == "PROGRAMMER" && sub == "TRIGGER" && upper.get(3).is_some_and(|v| v == "START") {
            return self.programmer_start(client, tag, &words).await;
        }
        if verb == "PROGRAMMER" && sub == "ADD_INSTRUCTION" {
            return self.programmer_add_instruction(client, line, &words).await;
        }
        if verb == "DEPLOY_QUEUE" && sub == "ADD" {
            return self.deploy_queue_add(client, tag, &words).await;
        }
        if verb == "DEPLOY_QUEUE" && sub == "RETRY" {
            return self.deploy_queue_retry(client, tag, &words).await;
        }
        let mut load_observation = PpLoadObservation::default();
        // A replacement attempt must never leave the preceding physical
        // identity available after an early validation or I/O failure.
        if verb == "PP" && matches!(sub, "LOAD" | "NEW" | "LOAD_FROM_FILE" | "SAVE") {
            if let Some(name) = words.get(2) {
                let mut model = self.model.lock().await;
                if let Some(session) = model.sessions.get_mut(*name) {
                    if !client.sessions.contains(name) {
                        return err(
                            tag,
                            420,
                            "420 Programming object belongs to another connection",
                        );
                    }
                    let physical_load = sub == "LOAD"
                        && words
                            .get(3)
                            .is_some_and(|source| !source.to_ascii_lowercase().starts_with("/db/"));
                    let replacement = matches!(sub, "LOAD" | "NEW" | "LOAD_FROM_FILE");
                    let source_change = sub == "SAVE"
                        && words
                            .get(3)
                            .is_some_and(|source| source.to_ascii_lowercase().starts_with("/db/"))
                        && matches!(&session.physical_load, PpPhysicalLoadState::Loaded(identity)
                            if words.get(3).is_some_and(|source| *source != identity.source));
                    if physical_load
                        || source_change
                        || (replacement
                            && session.physical_load != PpPhysicalLoadState::NotPhysical)
                    {
                        session.physical_load = PpPhysicalLoadState::Invalidated;
                        session.physical_load_attempt = self
                            .next_physical_pp_attempt
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    if physical_load {
                        load_observation.expected = Some(session.clone());
                    }
                }
            }
        }
        if verb == "PP" && sub == "INFO" {
            if let Some(response) = self.pp_info_loaded(client, line, tag, &words).await {
                return response;
            }
        }
        if verb == "PP" && sub == "PATCH_VERSION" {
            return self.pp_patch_version(tag, &words).await;
        }
        if verb == "PP" && sub == "WRITE_PATCH" {
            return self.pp_write_patch(tag, &words).await;
        }
        if verb == "PP"
            && sub == "LOAD"
            && words
                .get(3)
                .is_some_and(|source| !source.to_ascii_lowercase().starts_with("/db/"))
        {
            return self
                .pp_load_physical(client, line, tag, &words, &mut load_observation)
                .await;
        }
        if verb == "PP"
            && sub == "SAVE"
            && words
                .get(3)
                .is_some_and(|source| !source.to_ascii_lowercase().starts_with("/db/"))
        {
            return self.pp_save_physical(client, tag, &words).await;
        }
        if verb == "PP" && sub == "SAVE_TO_SOURCE" {
            let physical = {
                let model = self.model.lock().await;
                words
                    .get(2)
                    .and_then(|name| model.sessions.get(*name))
                    .and_then(|session| session.source.as_deref())
                    .is_some_and(|source| !source.to_ascii_lowercase().starts_with("/db/"))
            };
            if physical {
                return self.pp_save_physical(client, tag, &words).await;
            }
        }
        if verb == "CMQTT" && sub == "UNIT" && words.len() == 3 {
            let model = self.model.lock().await;
            let unit = Server::split_unit(words[2])
                .filter(|(p, n, _)| *p == self.project && *n == self.network)
                .and_then(|(p, n, u)| model.projects.get(&p)?.networks.get(&n)?.units.get(&u));
            return match unit {
                Some(u) => ok(tag, vec![serde_json::json!({"address":words[2],"unit_type":u.unit_type,"firmware":u.firmware,"serial":u.serial,"name":u.fields.get("TagName"),"source":"database"}).to_string()], "200 OK"),
                None => err(tag,404,"404 Unit is not in the configured project"),
            };
        }
        if matches!(verb, "LIGHTING" | "TRIGGER" | "ENABLE")
            && matches!(sub, "LABEL" | "UNICODELABEL")
        {
            return self.label(client, line, tag, &words, &upper).await;
        }
        if verb == "LABEL" && sub == "CLEAR" {
            return self.clear_dynamic_label_cache(tag, &words).await;
        }
        if verb == "LABEL" && matches!(sub, "KFIGET" | "KFISET") {
            return self.label_kfi(tag, &words, &upper).await;
        }
        if verb == "LABEL" && sub == "CLEAREDLT" {
            return self.clear_edlt_labels(client, line, tag, &words).await;
        }
        if verb == "TRIGGER" && matches!(sub, "EVENT" | "INDICATORKILL") {
            return self.trigger(client, line, tag, &words).await;
        }
        if verb == "ENABLE" && matches!(sub, "SET" | "REMOVE") {
            return self.enable(client, line, tag, &words).await;
        }
        if verb == "CLOCK" && matches!(sub, "DATE" | "TIME" | "REQUEST_REFRESH") {
            return self.clock(client, line, tag, &words).await;
        }
        if verb == "TEMPERATURE" && sub == "BROADCAST" {
            return self.temperature(client, line, tag, &words).await;
        }
        if verb == "NET" && sub == "PINGU" {
            return self.net_pingu(client, line, tag, &words).await;
        }
        if verb == "NET" && sub == "STATE_INTERVAL" {
            return err(
                tag,
                400,
                "400 Syntax Error: This command is obsolete.  Please use 'set projects NetStateInterval X' instead.",
            );
        }
        if verb == "NET"
            && matches!(
                sub,
                "CREATE"
                    | "DELETE"
                    | "FLUSH"
                    | "LEARN"
                    | "LIST"
                    | "LOAD"
                    | "OPEN"
                    | "CLOSE"
                    | "RENAME"
                    | "SAVE"
            )
        {
            return self.net_lifecycle(client, tag, &words, &upper).await;
        }
        if verb == "PROJECT" && matches!(sub, "START" | "STOP") {
            let response = self.project_start_stop(client, tag, &words).await;
            if response.status == 200 {
                if let Some(projects) = &self.startup_projects {
                    let name = words
                        .get(2)
                        .filter(|name| !name.starts_with('@') && !name.starts_with("//@"))
                        .map(|name| (*name).to_string())
                        .or_else(|| client.current.clone())
                        .unwrap_or_else(|| self.project.clone());
                    projects.lock().await.insert(name, sub == "START");
                }
            }
            return response;
        }
        if verb == "TOPOLOGY" && sub == "EXPLORE" {
            return self.topology_explore(tag, &words).await;
        }
        if verb == "NETWORK" && sub == "LOCATE" {
            return self.network_locate(client, tag, &words).await;
        }
        if verb == "NET" && sub == "PROJECT_IDENTIFY" {
            return self.net_project_identify(tag, &words).await;
        }
        if verb == "NET" && sub == "SET_PROJECT_IDENTIFY" {
            return self
                .net_set_project_identify(client, line, tag, &words)
                .await;
        }
        if verb == "NET" && sub == "SYNCNEW" {
            return self.net_syncnew(client, line, tag, &words).await;
        }
        if verb == "NET" && sub == "SYNC" {
            return self.net_sync(client, line, tag, &words).await;
        }
        if verb == "NET" && sub == "CHECKUNIT" {
            return self.net_checkunit(client, line, tag, &words).await;
        }
        if verb == "NET" && matches!(sub, "UNRAVEL" | "UNRAVELUNIT") {
            return self.net_unravel(client, line, tag, &words).await;
        }
        let mut database_epoch = None;
        if matches!(verb, "DBCREATE" | "DBUPDATE" | "DBVERIFY") {
            // These legacy commands are physical inventory operations, not
            // aliases for their local SAFE relatives.  Refresh every target
            // through the same generation-guarded NET SYNC path used by
            // Toolkit before the model compares or replaces durable state.
            let selected = client.current.as_deref().unwrap_or(&self.project);
            if selected != self.project {
                return err(
                    tag,
                    408,
                    "408 Operation failed: Selected project is not connected to the configured physical interface",
                );
            }
            if verb == "DBUPDATE" && words.len() < 2 {
                return err(tag, 400, "400 Syntax Error.");
            }
            let targets = if verb == "DBUPDATE" {
                let target = {
                    let model = self.model.lock().await;
                    database_refresh_target(words[1], &self.project, &model)
                };
                match target {
                    Some(target) => vec![target],
                    None => {
                        // Let the model retain native database-address error
                        // precedence without touching the PCI.
                        Vec::new()
                    }
                }
            } else {
                let model = self.model.lock().await;
                model
                    .projects
                    .get(&self.project)
                    .map(|project| {
                        let mut targets = project.networks.keys().copied().collect::<Vec<_>>();
                        targets.sort_unstable();
                        targets
                    })
                    .unwrap_or_default()
            };
            if !targets.is_empty() {
                database_epoch = Some(self.current_pci_epoch().await);
            }
            for network in targets {
                let sync_line = format!(
                    "[{tag}-db-sync-{network}] NET SYNC //{}/{network}",
                    self.project
                );
                let sync_words = [
                    "NET",
                    "SYNC",
                    sync_line
                        .split_whitespace()
                        .last()
                        .expect("sync line has a target"),
                ];
                let response = self.net_sync(client, &sync_line, tag, &sync_words).await;
                if response.status >= 400 {
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Operation failed: physical inventory refresh for network {network} failed: {}",
                            response.final_text
                        ),
                    );
                }
            }
        }
        let _database_commit_guard = if let Some((generation, pci)) = database_epoch.as_ref() {
            let Some(guard) = self.pci_commit_guard(*generation, pci).await else {
                return err(
                    tag,
                    408,
                    "408 Operation failed: PCI connection generation changed",
                );
            };
            Some(guard)
        } else {
            None
        };
        // Native C-Gate declares CHECK_UNRAVEL obsolete and returns 400
        // without running it. Answer likewise: no physical I/O exists.
        if verb == "NET" && sub == "CHECK_UNRAVEL" {
            return err(tag, 400, "400 NET CHECK_UNRAVEL is obsolete");
        }
        if verb == "SET"
            && words
                .get(2)
                .is_some_and(|field| field.eq_ignore_ascii_case("Address"))
        {
            return self.readdress_unit(tag, &words).await;
        }
        if verb == "SCENE" {
            return self.scene(client, line, tag, &words).await;
        }
        if verb == "DO" {
            return self.do_method(client, tag, &words).await;
        }
        if verb == "NET" && sub == "CLOCKS" {
            return self.net_clocks(tag, &words).await;
        }
        if matches!(verb, "ON" | "OFF" | "RAMP" | "TERMINATERAMP")
            || (verb == "LIGHTING"
                && matches!(sub, "ON" | "OFF" | "RAMP" | "STOP" | "TERMINATERAMP"))
        {
            return self.lighting(client, line, tag).await;
        }
        // Other names select native Schneider archive containers in the
        // controlled FILE namespace (`crate::native_archive`).
        if verb == "PROJECT"
            && matches!(sub, "ARCHIVE" | "RESTORE")
            && words.len() == 4
            && words[3].starts_with("cmqttd:")
            && !valid_internal_archive_key(words[3])
        {
            return err(tag, 408, "408 Invalid cmqttd: archive key");
        }
        // The selected project names the network bound to the shared PCI and
        // MQTT gateway for this Service instance. Renaming it would leave the
        // immutable hardware binding pointing at a project that no longer
        // exists. Other durable projects can be renamed locally.
        if verb == "PROJECT" && sub == "RENAME" && words.len() == 4 && words[2] == self.project {
            return err(
                tag,
                408,
                "408 The configured hardware project cannot be renamed while the service is running",
            );
        }
        if verb == "PROJECT" && sub == "DELETE" && words.len() == 3 && words[2] == self.project {
            return err(
                tag,
                408,
                "408 The configured hardware project cannot be deleted while the service is running",
            );
        }
        // A database-network address is part of this Service instance's
        // immutable PCI/MQTT binding. Legacy DBRENAMENET remains available
        // for secondary projects, but moving any network in the configured
        // project could detach physical cache and route state from that
        // binding, so refuse before the model mutates.
        if matches!(verb, "DBRENAMENET" | "DBRENAMENETSAFE")
            && client.current.as_deref().unwrap_or(&self.project) == self.project
        {
            return err(
                tag,
                408,
                "408 The configured hardware project's network addresses cannot be changed while the service is running",
            );
        }
        if verb == "GET" && words.len() == 3 {
            if let Some(response) = self.measurement_get(tag, words[1], words[2]).await {
                return response;
            }
            if let Some(response) = self.unit_get_parameter(tag, words[1], words[2]).await {
                return response;
            }
        }
        let mut model = self.model.lock().await;
        model.current = client
            .current
            .clone()
            .or_else(|| Some(self.project.clone()));
        if matches!(verb, "GET" | "GETSTATE")
            && words
                .last()
                .is_some_and(|x| x.eq_ignore_ascii_case("level"))
        {
            let Some(address) = words.get(1).and_then(|a| model.qualify_group(a)) else {
                return err(tag, 400, "400 Invalid group");
            };
            let Some((a, g)) = self.bound_group(&address) else {
                return err(tag, 404, "404 Network is not connected to this service");
            };
            // Durable groups and non-lighting application objects have
            // application-specific GET schemas in Server::get.  Delegate
            // those reads so Trigger rejects Level while Enable exposes it,
            // exactly as the native SHOW/GET matrix records.  This fast path
            // remains only for an otherwise unknown live Lighting group,
            // where the service must distinguish an observed level from no
            // bus evidence.
            if model.durable_group_level(&address).is_none() && (48..=95).contains(&a) {
                let value = model
                    .projects
                    .get(&self.project)
                    .and_then(|p| p.networks.get(&self.network))
                    .and_then(|n| n.levels.get(&(a, g)));
                return match value {
                    Some(v) => Server::property(tag, &address, "level", &v.to_string()),
                    None => err(tag, 408, "408 No live level has been observed"),
                };
            }
        }
        // Never allow a simulator-only success to stand in for physical I/O.
        if !local_command(&words, &upper, &model) {
            return err(
                tag,
                502,
                "502 Command requires a physical backend that is not implemented",
            );
        }
        if verb == "PP" {
            let name = if sub == "DEBUG" {
                words.get(3).copied().unwrap_or("")
            } else {
                words.get(2).copied().unwrap_or("")
            };
            if model.sessions.contains_key(name) && !client.sessions.contains(name)
                || model.locks.contains_key(name) && !client.locks.contains(name)
            {
                return err(
                    tag,
                    420,
                    "420 Programming object belongs to another connection",
                );
            }
            if sub == "START"
                && words
                    .get(3)
                    .is_some_and(|lock| !client.locks.contains(lock))
            {
                return err(tag, 420, "420 Lock belongs to another connection");
            }
            if sub == "RESET_TO_DEFAULTS" && words.len() == 3 {
                // The mock has a deterministic identity-only fallback when no
                // catalogue exists. The real service must never erase staged
                // parameters under that approximation: only an exact parsed
                // specification can define the native defaults.
                if let Some(session) = model.sessions.get(name) {
                    let Some(unit_type) = session.unit_type.clone() else {
                        return err(
                            tag,
                            408,
                            "408 RESET_TO_DEFAULTS requires a loaded unit specification",
                        );
                    };
                    if model.spec_for(&unit_type).is_none() {
                        return err(
                            tag,
                            408,
                            "408 RESET_TO_DEFAULTS requires a loaded unit specification",
                        );
                    }
                }
            }
        }
        // The audited DBGET/DBGETXML dispatch only reads the database graph.
        // Do not clone every active and saved project, compare two durable
        // projections or touch the repository file for an ordinary read.
        // Keep this after the same authorization/physical/ownership gates;
        // all mutation and PP paths retain the transactional rollback lane.
        if matches!(verb, "DBGET" | "DBGETXML") {
            model.set_command_session(client.command_session);
            let response = model.handle(line);
            model.set_command_session(None);
            client.current = model.current.clone();
            for event in model.drain_events() {
                let _ = self.events.send(self.event_with_startup_precision(event));
            }
            return response;
        }
        let before = model.clone();
        let before_db = Database::from_server(&model);
        model.set_command_session(client.command_session);
        let response = model.handle(line);
        model.set_command_session(None);
        // PROJECT CLOSE restores the last saved tree. For the configured
        // project, that tree must still hold the hardware Network with the
        // same address and interface binding as the running service.
        if verb == "PROJECT" && matches!(sub, "CLOSE" | "LOAD") && response.status < 400 {
            let binding = |server: &Server| {
                server
                    .projects
                    .get(&self.project)
                    .and_then(|project| project.networks.get(&self.network))
                    .map(|network| {
                        (
                            network.iface_type.to_ascii_uppercase(),
                            network.iface_addr.clone(),
                        )
                    })
            };
            if binding(&model) != binding(&before) {
                *model = before;
                return err(
                    tag,
                    408,
                    "408 Operation failed: saved project does not retain the configured network binding; PROJECT SAVE first",
                );
            }
        }
        if verb == "PROJECT" && matches!(sub, "CLOSE" | "LOAD") && response.status < 400 {
            if let Some(project) = words.get(2).copied().or(before.current.as_deref()) {
                if let Err(error) = net_lifecycle::reset_project_catalog(&mut model, project) {
                    *model = before;
                    return err(tag, 408, &format!("408 Operation failed: {error}"));
                }
            }
        }
        if verb == "PROJECT" && matches!(sub, "DELETE" | "NEW") && response.status < 400 {
            if let Some(project) = words.get(2) {
                net_lifecycle::retire_project_catalog(&mut model, project);
            }
        }
        let retained_application_creation = response.status == status::ABSENT
            && verb == "NEW"
            && matches!(sub, "GROUP" | "PHANTOM")
            && words
                .get(2)
                .and_then(|target| model.qualify_group(target))
                .and_then(|path| {
                    path.trim_start_matches('/')
                        .split('/')
                        .nth(2)
                        .and_then(|application| application.parse::<u8>().ok())
                })
                .is_some_and(|application| matches!(application, 192 | 223 | 224));
        if response.status >= 400 && !retained_application_creation {
            *model = before;
            return response;
        }
        if verb == "DBNEW"
            && client.current.as_deref().unwrap_or(&self.project) == self.project
            && !model
                .projects
                .get(&self.project)
                .is_some_and(|project| project.networks.contains_key(&self.network))
        {
            // Runtime connectivity is independent of the tag database in
            // native C-Gate.  The compact model normally stores both in one
            // Network record, so retain an explicitly non-durable shell for
            // the configured interface after DBNEW.  It has no OID, name or
            // database units and is filtered from Database::from_server;
            // DBCREATE can subsequently snapshot its live inventory.
            if let Some(mut runtime) = before
                .projects
                .get(&self.project)
                .and_then(|project| project.networks.get(&self.network))
                .cloned()
            {
                runtime.oid.clear();
                runtime.name.clear();
                runtime.units.clear();
                runtime.retries = 2;
                model
                    .projects
                    .entry(self.project.clone())
                    .or_insert_with(|| Project {
                        tag_networks: Default::default(),
                        name: self.project.clone(),
                        networks: HashMap::new(),
                    })
                    .networks
                    .insert(self.network, runtime);
            }
        }
        if verb == "PROJECT" && sub == "ARCHIVE" {
            if let Some(snapshot) = words
                .get(3)
                .and_then(|archive_key| model.database_files.get_mut(*archive_key))
            {
                clear_project_runtime(snapshot);
            }
        }
        if verb == "PROJECT" && sub == "COPY" {
            if let Some(copy) = words
                .get(3)
                .and_then(|project_name| model.projects.get_mut(*project_name))
            {
                clear_project_runtime(copy);
            }
        }
        // The in-memory compatibility model makes some database verbs affect
        // its synthetic physical layer. The hardware service must preserve
        // the independently observed bus inventory across every local command,
        // including read-only GETs, and must never let a database edit invent
        // physical presence.
        preserve_physical_state(&before, &mut model);
        let after_db = Database::from_server(&model);
        let mut persistence_error = None;
        if before_db != after_db {
            if let Err(error) = after_db.save(&self.state_path) {
                tracing::error!("C-Gate database commit failed: {error}");
                if repository_io::commit_applied(&error) {
                    persistence_error = Some(repository_uncertain(tag));
                } else {
                    *model = before;
                    return err(tag, 500, "500 Database commit failed; change rolled back");
                }
            }
        }
        if verb == "PP" {
            if let Some(name) = words.get(2) {
                match sub {
                    "LOCK" => {
                        client.locks.insert((*name).to_string());
                    }
                    "START" => {
                        client.sessions.insert((*name).to_string());
                    }
                    "UNLOCK" => {
                        client.locks.remove(name);
                    }
                    "END" => {
                        client.sessions.remove(name);
                    }
                    "CANCEL_LOCK" => {
                        client.locks.retain(|lock| model.locks.contains_key(lock));
                    }
                    _ => {}
                }
            }
        }
        client.current = model.current.clone();
        if verb == "PROJECT" && response.status < 400 {
            if let Some(projects) = &self.startup_projects {
                let mut projects = projects.lock().await;
                match sub {
                    "LOAD" => {
                        if let Some(name) = words.get(2) {
                            projects.entry((*name).to_string()).or_insert(false);
                        }
                    }
                    "NEW" => {
                        if let Some(name) = words.get(2) {
                            projects.insert((*name).to_string(), false);
                        }
                    }
                    "CLOSE" => {
                        if let Some(name) = words.get(2).copied().or(before.current.as_deref()) {
                            projects.remove(name);
                        }
                    }
                    "DELETE" => {
                        if let Some(name) = words.get(2) {
                            projects.remove(*name);
                        }
                    }
                    "RENAME" => {
                        if let (Some(from), Some(to)) = (words.get(2), words.get(3)) {
                            if let Some(started) = projects.remove(*from) {
                                projects.insert((*to).to_string(), started);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for event in model.drain_events() {
            let _ = self.events.send(self.event_with_startup_precision(event));
        }
        persistence_error.unwrap_or(response)
    }

    /// Gate a C-Gate here-document after the connection has bounded and
    /// collected it. FILE UPLOAD consumes base64 into the durable virtual
    /// root, CGL IMPORT validates and atomically applies the bounded CGL 1.1
    /// database-label graph, and DBSETXML atomically stores either one scalar
    /// document or one evidenced complete typed-object replacement without
    /// bus I/O.
    pub async fn handle_document(
        &self,
        client: &mut ClientState,
        line: &str,
        document: &str,
    ) -> Response {
        client.pending_exit = None;
        let cmd = match parse_command(line) {
            Ok(command) => command,
            Err(error) => return err("", 400, &format!("400 {error}")),
        };
        let words: Vec<&str> = cmd.body.split_whitespace().collect();
        let upper: Vec<String> = words.iter().map(|word| word.to_ascii_uppercase()).collect();
        let tag = &cmd.tag;
        let verb = upper.first().map(String::as_str).unwrap_or("");
        let sub = upper.get(1).map(String::as_str).unwrap_or("");

        if client.recovery_only {
            return err(tag, 420, "420 LOGIN required");
        }

        if self.auth_token_hash.get().is_some()
            && !client.authenticated
            && requires_programming_auth(verb, sub, &upper)
        {
            return err(tag, 420, "420 LOGIN required");
        }
        if let Some(minimum) = command_minimum_for(&upper) {
            if self.ensure_access_level(client).await < minimum {
                return err(tag, 420, "420 Access denied.");
            }
        }
        if verb == "FILE" {
            return self.file(tag, &cmd.body, Some(document)).await;
        }
        if verb == "DBSETXML" {
            let mut model = self.model.lock().await;
            model.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            let target = words.get(1).copied().unwrap_or_default();
            let configured_network = model
                .projects
                .get(&self.project)
                .and_then(|project| project.networks.get(&self.network))
                .cloned();
            // A numeric-looking key can be independently owned after DBNEW;
            // only the explicit association identifies the configured owner.
            let configured_tag = model
                .projects
                .get(&self.project)
                .and_then(|project| {
                    project
                        .tag_networks
                        .values()
                        .find(|record| record.database_network == Some(self.network))
                })
                .cloned();
            let configured_path = format!("//{}/{}", self.project, self.network);
            let configured_target = if let Some(oid) = target
                .strip_prefix('!')
                .and_then(|value| value.split('/').next())
            {
                model.current.as_deref() == Some(self.project.as_str())
                    && configured_network
                        .as_ref()
                        .is_some_and(|network| network.oid == oid)
            } else {
                let normalized_target = if target.starts_with("//") {
                    target.trim_end_matches('/').to_string()
                } else {
                    format!(
                        "//{}/{}",
                        model.current.as_deref().unwrap_or_default(),
                        target.trim_matches('/')
                    )
                };
                normalized_target == configured_path
            };
            let before = model.clone();
            let before_db = Database::from_server(&model);
            let mut response = model.handle_document(line, document);
            if response.status >= 400 {
                *model = before;
                return response;
            }
            {
                if let Some(original_tag) = &configured_tag {
                    let replacement_tag = model.projects.get(&self.project).and_then(|project| {
                        project
                            .tag_networks
                            .values()
                            .find(|record| record.database_network == Some(self.network))
                    });
                    let unchanged = replacement_tag.is_some_and(|replacement| {
                        replacement.root.field("Address") == original_tag.root.field("Address")
                            && replacement.root.field("NetworkNumber")
                                == original_tag.root.field("NetworkNumber")
                            && replacement
                                .optional_interface()
                                .zip(original_tag.optional_interface())
                                .is_some_and(|(replacement, original)| {
                                    replacement.field("InterfaceType")
                                        == original.field("InterfaceType")
                                        && replacement.field("InterfaceAddress")
                                            == original.field("InterfaceAddress")
                                })
                    });
                    if !unchanged {
                        *model = before;
                        return err(tag,408,"408 Operation failed: configured database interface binding is immutable; use NET SAVE DB for runtime metadata");
                    }
                }
            }
            if configured_target {
                let Some(replacement) = model
                    .projects
                    .get(&self.project)
                    .and_then(|project| project.networks.get(&self.network))
                else {
                    *model = before;
                    return err(
                        tag,
                        408,
                        "408 Operation failed: configured network address is immutable",
                    );
                };
                let original = configured_network
                    .as_ref()
                    .expect("configured target has an existing network");
                if !replacement
                    .iface_type
                    .eq_ignore_ascii_case(&original.iface_type)
                    || replacement.iface_addr != original.iface_addr
                {
                    *model = before;
                    return err(
                        tag,
                        408,
                        "408 Operation failed: configured physical interface binding is immutable",
                    );
                }
            }
            // A local document replacement never changes observed hardware,
            // even though the compact mock mirrors scalar writes for its own
            // deterministic single-process workflows.
            preserve_physical_state(&before, &mut model);
            let after_db = Database::from_server(&model);
            if before_db != after_db {
                if let Err(error) = after_db.save(&self.state_path) {
                    tracing::error!("C-Gate DBSETXML commit failed: {error}");
                    if repository_io::commit_applied(&error) {
                        response = repository_uncertain(tag);
                    } else {
                        *model = before;
                        return err(tag, 500, "500 Database commit failed; change rolled back");
                    }
                }
            }
            client.current = model.current.clone();
            return response;
        }
        if verb == "CGL" && sub == "IMPORT" {
            let mut model = self.model.lock().await;
            model.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            let before = model.clone();
            let before_db = Database::from_server(&model);
            let mut response = cgl::import(&mut model, tag, &words, document);
            // Native keeps changes made before a 408 import failure; every
            // other refusal leaves the model untouched.
            if response.status >= 400 && response.status != 408 {
                *model = before;
                return response;
            }
            let after_db = Database::from_server(&model);
            if before_db != after_db {
                if let Err(error) = after_db.save(&self.state_path) {
                    tracing::error!("C-Gate CGL import commit failed: {error}");
                    if repository_io::commit_applied(&error) {
                        response = repository_uncertain(tag);
                    } else {
                        *model = before;
                        return err(tag, 500, "500 Database commit failed; change rolled back");
                    }
                }
            }
            for event in model.drain_events() {
                let _ = self.events.send(self.event_with_startup_precision(event));
            }
            return response;
        }
        err(
            tag,
            502,
            "502 Document command semantics are not implemented",
        )
    }

    /// Native-shaped CONFIG catalogue and scoped value workflow backed by
    /// cmqttd's atomic JSON repository. Evidenced restart keys, including
    /// `project.default` and `project.start`, are sampled when the service starts; mutations
    /// cannot change the running listener's selection. Other values remain
    /// command data. LOAD/SAVE snapshots stay inside the repository and
    /// cannot be used as an arbitrary host-file interface.
    async fn config(
        &self,
        client: &ClientState,
        tag: &str,
        body: &str,
        words: &[&str],
        upper: &[String],
    ) -> Response {
        let mut model = self.model.lock().await;
        let current = client
            .current
            .clone()
            .or_else(|| Some(self.project.clone()));
        model.current = current.clone();
        let before = model.clone();
        let before_db = Database::from_server(&model);
        let response = config_command(&mut model, tag, body, words, upper, current.as_deref());
        let after_db = Database::from_server(&model);
        if before_db != after_db {
            if let Err(error) = after_db.save(&self.state_path) {
                tracing::error!("C-Gate CONFIG commit failed: {error}");
                if repository_io::commit_applied(&error) {
                    return repository_uncertain(tag);
                }
                *model = before;
                return err(tag, 500, "500 Database commit failed; change rolled back");
            }
        }
        response
    }

    /// Sandboxed native-shaped FILE workflow. Contents and modification
    /// metadata live in the same atomic JSON repository as the local C-Gate
    /// database; no command path resolves against the host filesystem.
    async fn file(&self, tag: &str, body: &str, document: Option<&str>) -> Response {
        let mut model = self.model.lock().await;
        let before = model.clone();
        let before_db = Database::from_server(&model);
        let response = crate::file::command(&mut model, tag, body, document);
        let after_db = Database::from_server(&model);
        if before_db != after_db {
            if let Err(error) = after_db.save(&self.state_path) {
                tracing::error!("C-Gate FILE commit failed: {error}");
                if repository_io::commit_applied(&error) {
                    return repository_uncertain(tag);
                }
                *model = before;
                return err(tag, 500, "500 Database commit failed; change rolled back");
            }
        }
        response
    }

    /// Native-shaped ACCESS administration backed by the atomic cmqttd JSON
    /// repository. SAVE/LOAD names select repository snapshots, never host
    /// paths. User rows retain only a digest and LIST always redacts the
    /// password field.
    async fn access(
        &self,
        client: &mut ClientState,
        tag: &str,
        words: &[&str],
        upper: &[String],
    ) -> Response {
        let level = self.ensure_access_level(client).await;
        if !level.can_manage_access() {
            return err(tag, 420, "420 Access denied.");
        }

        let help_topic = upper.first().is_some_and(|word| word == "HELP");
        if help_topic {
            if let Some(response) = crate::manual::topic_help(tag, &upper[1..]) {
                return response;
            }
            if words.len() == 2 {
                return command_help(tag, ACCESS_HELP);
            }
            if words.len() != 3 {
                return err(tag, 400, "400 HELP takes one optional topic");
            }
            return match upper[2].as_str() {
                "ADD" => command_help(tag, ACCESS_ADD_HELP),
                "DELETE" => command_help(tag, ACCESS_DELETE_HELP),
                "LIST" => command_help(tag, ACCESS_LIST_HELP),
                "LOAD" => command_help(tag, ACCESS_LOAD_HELP),
                "SAVE" => command_help(tag, ACCESS_SAVE_HELP),
                _ => err(tag, 404, "404 Help topic not found"),
            };
        }

        if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
            return command_help(tag, ACCESS_HELP);
        }
        let sub = upper.get(1).map(String::as_str).unwrap_or("");
        match sub {
            "LIST" => {
                let model = self.model.lock().await;
                let mut rows = model
                    .access_entries
                    .iter()
                    .filter(|entry| entry.level() <= level)
                    .enumerate()
                    .map(|(index, entry)| format!("line={} entry={}", index + 1, entry.list_text()))
                    .collect::<Vec<_>>();
                let Some(last) = rows.pop() else {
                    return err(tag, 408, "408 Operation failed: No access control entries");
                };
                Response {
                    tag: tag.to_string(),
                    lines: rows,
                    final_text: format!("135 {last}"),
                    status: 135,
                }
            }
            "ADD" => self.access_add(tag, words).await,
            "DELETE" => self.access_delete(tag, words, level).await,
            "SAVE" => self.access_save(tag, words).await,
            "LOAD" => self.access_load(tag, words).await,
            _ => err(tag, 400, "400 Syntax Error."),
        }
    }

    async fn access_add(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() == 2 {
            return err(
                tag,
                408,
                "408 Operation failed: Add failed: No access control information given",
            );
        }
        if words.len() < 5 {
            return err(
                tag,
                408,
                "408 Operation failed: Add failed: More information needed on access control line",
            );
        }
        let kind = words[2].to_ascii_lowercase();
        let entry = match kind.as_str() {
            "user" => {
                if words.len() < 6 {
                    return err(
                        tag,
                        408,
                        "408 Operation failed: Add failed: Insufficient arguments. user requires username, password and level",
                    );
                }
                AccessEntry::User {
                    username: words[3].to_string(),
                    credential_digest: credential_digest_for(words[3], words[4]),
                    level: CgateAccessLevel::parse(words[5]),
                }
            }
            "interface" | "remote" => {
                let resolved = match resolve_access_address(words[3]).await {
                    Ok(addresses) => addresses,
                    Err(()) => {
                        return err(
                            tag,
                            408,
                            &format!(
                                "408 Operation failed: Add failed: Can not resolve address '{}'.",
                                words[3]
                            ),
                        )
                    }
                };
                let level = CgateAccessLevel::parse(words[4]);
                if kind == "interface" {
                    AccessEntry::Interface {
                        address: words[3].to_string(),
                        resolved,
                        level,
                    }
                } else {
                    AccessEntry::Remote {
                        address: words[3].to_string(),
                        resolved,
                        level,
                    }
                }
            }
            _ => {
                return err(
                    tag,
                    408,
                    &format!(
                        "408 Operation failed: Add failed: Unknown access control type: {}",
                        words[2]
                    ),
                )
            }
        };
        let installs_address_policy = matches!(
            &entry,
            AccessEntry::Interface { .. } | AccessEntry::Remote { .. }
        );
        let mut model = self.model.lock().await;
        let before = model.clone();
        model.access_entries.push(entry);
        if installs_address_policy {
            model.access_admission_enforced = true;
        }
        if let Err(error) = Database::from_server(&model).save(&self.state_path) {
            tracing::error!("C-Gate ACCESS ADD commit failed: {error}");
            if repository_io::commit_applied(&error) {
                return repository_uncertain(tag);
            }
            *model = before;
            return err(tag, 500, "500 Database commit failed; change rolled back");
        }
        ok(tag, vec![], "200 OK.")
    }

    async fn access_delete(&self, tag: &str, words: &[&str], level: CgateAccessLevel) -> Response {
        let Some(line) = words.get(2).and_then(|value| value.parse::<usize>().ok()) else {
            return err(tag, 408, "408 Operation failed: Invalid line number");
        };
        if line == 0 {
            return err(tag, 408, "408 Operation failed: Invalid line number");
        }
        let mut model = self.model.lock().await;
        let Some(index) = model
            .access_entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.level() <= level)
            .nth(line - 1)
            .map(|(index, _)| index)
        else {
            return err(tag, 408, "408 Operation failed: Invalid line number");
        };
        let before = model.clone();
        let removed = model.access_entries.remove(index);
        if matches!(
            removed,
            AccessEntry::Interface { .. } | AccessEntry::Remote { .. }
        ) {
            model.access_admission_enforced = true;
        }
        if let Err(error) = Database::from_server(&model).save(&self.state_path) {
            tracing::error!("C-Gate ACCESS DELETE commit failed: {error}");
            if repository_io::commit_applied(&error) {
                return repository_uncertain(tag);
            }
            *model = before;
            return err(tag, 500, "500 Database commit failed; change rolled back");
        }
        ok(tag, vec![], "200 OK.")
    }

    async fn access_save(&self, tag: &str, words: &[&str]) -> Response {
        let mut model = self.model.lock().await;
        let name = access_snapshot_name(&model, words);
        if !valid_access_snapshot_name(&name) {
            return err(
                tag,
                408,
                &format!("408 Operation failed: Access save failed: Illegal path: {name}"),
            );
        }
        let before = model.clone();
        let previous_admission = model.access_snapshot_admission.get(&name).copied();
        if let Some(previous) = model.access_snapshots.get(&name).cloned() {
            model.access_snapshots.insert(format!("{name}.0"), previous);
            if let Some(enforced) = previous_admission {
                model
                    .access_snapshot_admission
                    .insert(format!("{name}.0"), enforced);
            } else {
                model.access_snapshot_admission.remove(&format!("{name}.0"));
            }
        }
        let entries = model.access_entries.clone();
        model.access_snapshots.insert(name.clone(), entries);
        let enforced = model.access_admission_enforced;
        model.access_snapshot_admission.insert(name, enforced);
        if let Err(error) = Database::from_server(&model).save(&self.state_path) {
            tracing::error!("C-Gate ACCESS SAVE commit failed: {error}");
            if repository_io::commit_applied(&error) {
                return repository_uncertain(tag);
            }
            *model = before;
            return err(tag, 500, "500 Database commit failed; change rolled back");
        }
        ok(tag, vec![], "200 OK.")
    }

    async fn access_load(&self, tag: &str, words: &[&str]) -> Response {
        let mut model = self.model.lock().await;
        let name = access_snapshot_name(&model, words);
        if !valid_access_snapshot_name(&name) {
            return err(
                tag,
                408,
                &format!("408 Operation failed: Access load failed: Illegal path: {name}"),
            );
        }
        let Some(entries) = model.access_snapshots.get(&name).cloned() else {
            // Native C-Gate silently creates a replacement access.txt when a
            // load target is missing. That can discard the active policy and
            // lock operators out, so cmqttd leaves the active list unchanged.
            return err(
                tag,
                408,
                "408 Operation failed: Access load failed: Access control snapshot not found",
            );
        };
        let enforced = model
            .access_snapshot_admission
            .get(&name)
            .copied()
            .unwrap_or(false);
        let before = model.clone();
        model.access_entries = entries;
        model.access_admission_enforced = enforced;
        if let Err(error) = Database::from_server(&model).save(&self.state_path) {
            tracing::error!("C-Gate ACCESS LOAD commit failed: {error}");
            if repository_io::commit_applied(&error) {
                return repository_uncertain(tag);
            }
            *model = before;
            return err(tag, 500, "500 Database commit failed; change rolled back");
        }
        ok(tag, vec![], "200 OK.")
    }

    async fn ensure_access_level(&self, client: &mut ClientState) -> CgateAccessLevel {
        if let Some(level) = client.access_level {
            return level;
        }
        let model = self.model.lock().await;
        let level = connection_access_level(&model, client);
        client.access_level = Some(level);
        level
    }

    /// Read-only native repository-list envelope for cmqttd's one durable
    /// JSON state repository. The type token is intentionally cmqttd-specific;
    /// this is not presented as a Schneider SQLite/XML repository.
    fn repository_list(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(tag, 400, "400 REPOSITORY LIST takes no arguments");
        }
        let Some(path) = self.state_path.to_str() else {
            return err(tag, 500, "500 Repository path cannot be represented");
        };
        if path.chars().any(|character| character.is_control()) {
            return err(tag, 500, "500 Repository path cannot be represented");
        }
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("123 index=1 type=cmqttd-json path={path} current=yes"),
            status: 123,
        }
    }

    fn repository_use(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(tag, 400, "400 Syntax Error.");
        }
        match words[2].parse::<u16>() {
            Ok(1) => ok(tag, vec![], "200 OK."),
            Ok(_) => err(tag, 408, "408 Operation failed: Repository not found"),
            Err(_) => err(tag, 400, "400 Syntax Error."),
        }
    }

    async fn project_repair(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 3 {
            return err(tag, 400, "400 PROJECT REPAIR requires a name");
        }
        let mut model = self.model.lock().await;
        if !model.projects.contains_key(words[2]) {
            return err(tag, 404, "404 Project not found");
        }
        let before = model.clone();
        let database = Database::from_server(&model);
        let bytes = match serde_json::to_vec(&database) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::error!("C-Gate PROJECT REPAIR validation failed: {error}");
                return err(tag, 500, "500 Project repair validation failed");
            }
        };
        let verified = match serde_json::from_slice::<Database>(&bytes) {
            Ok(database) => database,
            Err(error) => {
                tracing::error!("C-Gate PROJECT REPAIR round-trip failed: {error}");
                return err(tag, 500, "500 Project repair validation failed");
            }
        };
        let mut repaired = model.clone();
        if let Err(error) = verified.restore(&mut repaired) {
            tracing::error!("C-Gate PROJECT REPAIR restore failed: {error}");
            return err(tag, 500, "500 Project repair validation failed");
        }
        preserve_physical_state(&before, &mut repaired);
        if !repaired.projects.contains_key(words[2]) {
            return err(tag, 500, "500 Project repair lost the target project");
        }
        if let Err(error) = Database::from_server(&repaired).save(&self.state_path) {
            tracing::error!("C-Gate PROJECT REPAIR commit failed: {error}");
            if repository_io::commit_applied(&error) {
                *model = repaired;
                return repository_uncertain(tag);
            }
            return err(
                tag,
                500,
                "500 Project repair commit failed; change rolled back",
            );
        }
        *model = repaired;
        ok(tag, vec!["repaired=1".to_string()], "200 OK.")
    }

    /// Execute the repository transformation family against cmqttd's
    /// controlled FILE namespace. The converter uses a real SQLite container
    /// with an explicitly versioned cmqttd schema; no command path can resolve
    /// a host filename. A failed conversion leaves both the in-memory and
    /// durable repositories unchanged.
    async fn transform(&self, tag: &str, words: &[&str]) -> Response {
        // The default PROJECT transform is the cmqttd-json repair transaction.
        // Native C-Gate dispatches this operation through its current
        // repository backend; our backend is the atomic JSON repository.
        if words
            .get(1)
            .is_some_and(|word| word.eq_ignore_ascii_case("PROJECT"))
        {
            let mut index = 2;
            if words
                .get(index)
                .is_some_and(|word| word.eq_ignore_ascii_case("--test"))
            {
                index += 1;
            }
            if words.len() == index + 1 {
                let Some(project) = words.get(index) else {
                    return err(tag, 400, "400 Syntax Error: missing project name");
                };
                let exists = self.model.lock().await.projects.contains_key(*project);
                if !exists {
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Operation failed: Src filename does not exist: {project}.xml"
                        ),
                    );
                }
                if words.len() == index + 1
                    && words
                        .get(index - 1)
                        .is_some_and(|word| word.eq_ignore_ascii_case("--test"))
                {
                    return Response {
                        tag: tag.to_string(),
                        lines: vec!["199-DBVersions match".to_string()],
                        final_text: "200 OK.".to_string(),
                        status: 200,
                    };
                }
                let repaired = self
                    .project_repair(tag, &["PROJECT", "REPAIR", project])
                    .await;
                if repaired.status >= 400 {
                    return repaired;
                }
                return Response {
                    tag: tag.to_string(),
                    lines: vec!["199-DBVersions match".to_string()],
                    final_text: "200 OK.".to_string(),
                    status: 200,
                };
            }
        }

        let mut model = self.model.lock().await;
        let before = model.clone();
        let before_db = Database::from_server(&model);
        let response = transform::command(&mut model, tag, words);
        if response.status >= 400 {
            *model = before;
            return response;
        }
        let after_db = Database::from_server(&model);
        if before_db != after_db {
            if let Err(error) = after_db.save(&self.state_path) {
                tracing::error!("C-Gate TRANSFORM commit failed: {error}");
                if repository_io::commit_applied(&error) {
                    return repository_uncertain(tag);
                }
                *model = before;
                return err(tag, 500, "500 Database commit failed; change rolled back");
            }
        }
        response
    }

    async fn run_macro(
        self: &Arc<Self>,
        client: &mut ClientState,
        tag: &str,
        body: &str,
    ) -> Response {
        let args = crate::file::tokens(body);
        if !(2..=3).contains(&args.len())
            || args
                .get(2)
                .is_some_and(|argument| !argument.eq_ignore_ascii_case("QUIET"))
        {
            return err(tag, 400, "400 RUN requires a filename and optional QUIET");
        }
        if client.macro_active {
            return err(tag, 412, "412 Macro loop detected");
        }
        let source = {
            let model = self.model.lock().await;
            match crate::file::read_bytes(&model, &args[1]) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(source) => source,
                    Err(_) => return err(tag, 413, "413 Macro file is not valid UTF-8"),
                },
                Err(_) => return err(tag, 413, &format!("413 {}", args[1])),
            }
        };
        let quiet = args.len() == 3;
        let mut output = if quiet {
            Vec::new()
        } else {
            vec![format!("110-{}", args[1])]
        };
        client.macro_active = true;
        for (index, source_line) in source.lines().enumerate() {
            let command = source_line.trim();
            if command.is_empty() || command.starts_with('#') || command.starts_with("//") {
                continue;
            }
            if command
                .split_whitespace()
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("RUN"))
            {
                client.macro_active = false;
                return err(tag, 412, "412 Macro loop detected");
            }
            if !quiet {
                output.push(format!("112-{command}"));
            }
            let response =
                Box::pin(self.handle(client, &format!("[macro-{}] {command}", index + 1))).await;
            if response.status >= 400 {
                client.macro_active = false;
                return err(
                    tag,
                    410,
                    &format!(
                        "410 line number {} (command: {} response: {})",
                        index + 1,
                        command,
                        response.final_text
                    ),
                );
            }
        }
        client.macro_active = false;
        if !quiet {
            output.push(format!("111-{}", args[1]));
        }
        ok(tag, output, "200 OK.")
    }

    async fn stop_background(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(tag, 400, "400 STOP requires a command id");
        }
        let Ok(id) = words[1].parse::<u64>() else {
            return err(tag, 400, "400 Invalid command id");
        };
        let sessions = self.spam_sessions.lock().await;
        let Some(session) = sessions.sessions.get(&id) else {
            return err(tag, 408, "408 Command not found");
        };
        let _ = session.cancel.send(true);
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: "207 Stopped.".to_string(),
            status: 207,
        }
    }

    async fn test_spam(&self, tag: &str, words: &[&str], upper: &[String]) -> Response {
        let sub = upper.get(1).map(String::as_str).unwrap_or("");
        match sub {
            "LIST" if words.len() == 2 => {
                let sessions = self.spam_sessions.lock().await;
                if sessions.sessions.is_empty() {
                    return Response {
                        tag: tag.to_string(),
                        lines: Vec::new(),
                        final_text: "350 no active spam sessions.".to_string(),
                        status: 350,
                    };
                }
                let mut rows = sessions
                    .sessions
                    .iter()
                    .map(|(id, session)| {
                        format!(
                            "id={id} type={} network=//{}/{} started={} interval={} max={} current={}",
                            session.kind,
                            self.project,
                            session.network,
                            session.started,
                            session.interval_ms,
                            session.maximum.unwrap_or(0),
                            session.current.load(Ordering::Relaxed)
                        )
                    })
                    .collect::<Vec<_>>();
                let final_text = format!("300 {}", rows.pop().expect("nonempty sessions"));
                Response {
                    tag: tag.to_string(),
                    lines: rows.into_iter().map(|row| format!("300-{row}")).collect(),
                    final_text,
                    status: 300,
                }
            }
            "STOP" if (2..=3).contains(&words.len()) => {
                let requested = match words.get(2) {
                    Some(value) => match value.parse::<u64>() {
                        Ok(value) => Some(value),
                        Err(_) => return err(tag, 400, "400 Invalid session id"),
                    },
                    None => None,
                };
                let sessions = self.spam_sessions.lock().await;
                let selected = sessions
                    .sessions
                    .iter()
                    .filter(|(id, _)| requested.is_none_or(|requested| requested == **id))
                    .map(|(id, session)| (*id, session.cancel.clone()))
                    .collect::<Vec<_>>();
                if selected.is_empty() {
                    return err(
                        tag,
                        408,
                        if requested.is_some() {
                            "408 session not found."
                        } else {
                            "408 no active sessions."
                        },
                    );
                }
                let mut rows = Vec::new();
                for (id, cancel) in selected {
                    let _ = cancel.send(true);
                    rows.push(format!("207-stopped session {id}"));
                }
                ok(tag, rows, "200 OK.")
            }
            "LIGHTING" | "EREPORT" if (4..=5).contains(&words.len()) => {
                if !self.bound_network(words[2]) {
                    return err(tag, 401, "401 Network not found");
                }
                let interval_ms = match words[3].parse::<u64>() {
                    Ok(value) if value > 0 => value,
                    _ => return err(tag, 405, "405 interval must be greater than zero"),
                };
                let maximum = match words.get(4) {
                    Some(value) => match value.parse::<u64>() {
                        Ok(value) if value > 0 => Some(value),
                        _ => return err(tag, 405, "405 max must be greater than zero"),
                    },
                    None => None,
                };
                let kind = if sub == "LIGHTING" {
                    "lighting"
                } else {
                    "ereport"
                };
                let (id, mut cancelled, current, sessions) = {
                    let mut sessions = self.spam_sessions.lock().await;
                    sessions.next_id = sessions.next_id.wrapping_add(1).max(1);
                    let id = sessions.next_id;
                    let (cancel, cancelled) = tokio::sync::watch::channel(false);
                    let current = Arc::new(AtomicU64::new(0));
                    sessions.sessions.insert(
                        id,
                        SpamSession {
                            kind,
                            network: self.network,
                            interval_ms,
                            maximum,
                            current: current.clone(),
                            started: Local::now().format("%Y%m%d-%H%M%S").to_string(),
                            cancel,
                        },
                    );
                    (id, cancelled, current, self.spam_sessions.clone())
                };
                let pci = self.pci.read().await.clone();
                tokio::spawn(async move {
                    let mut sequence = 0u64;
                    loop {
                        if *cancelled.borrow() {
                            break;
                        }
                        sequence = sequence.wrapping_add(1);
                        let pseudo = sequence
                            .wrapping_mul(6_364_136_223_846_793_005)
                            .wrapping_add(id);
                        let sal = if kind == "lighting" {
                            Sal::LightingRamp {
                                application: 56,
                                group_address: pseudo as u8,
                                duration: 0,
                                level: (pseudo >> 8) as u8,
                            }
                        } else {
                            Sal::ErrorReport(ErrorReportMessage {
                                message_type: 21,
                                category: (pseudo & 0x03ff) as u16,
                                most_recent: true,
                                acknowledged: false,
                                most_severe: true,
                                severity: ((pseudo >> 10) & 7) as u8,
                                unit: (pseudo >> 16) as u8,
                                data1: (pseudo >> 24) as u8,
                                data2: (pseudo >> 32) as u8,
                            })
                        };
                        let packet = Packet::PointToMultipoint {
                            meta: Meta::new(true, 0),
                            application: sal.application(),
                            sals: vec![sal],
                        };
                        if pci.send_confirmed_once(&packet).await.is_err() {
                            break;
                        }
                        let sent = current.fetch_add(1, Ordering::Relaxed) + 1;
                        if maximum.is_some_and(|maximum| sent >= maximum) {
                            break;
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(interval_ms)) => {}
                            changed = cancelled.changed() => {
                                if changed.is_err() || *cancelled.borrow() {
                                    break;
                                }
                            }
                        }
                    }
                    sessions.lock().await.sessions.remove(&id);
                });
                ok(tag, vec![format!("301-id={id}")], "200 OK.")
            }
            _ => err(tag, 400, "400 Syntax Error."),
        }
    }

    async fn log_extract(&self, tag: &str, body: &str) -> Response {
        let args = crate::file::tokens(body);
        if args.len() != 4 {
            return err(
                tag,
                400,
                "400 LOG EXTRACT requires days and destination path",
            );
        }
        let days = match args[2].parse::<u32>() {
            Ok(days) => days,
            Err(_) => return err(tag, 400, "400 Invalid number of days"),
        };
        let cutoff = chrono::Utc::now().timestamp() - i64::from(days).saturating_mul(86_400);
        let bytes = {
            let audit = self.audit_log.lock().await;
            audit
                .iter()
                .filter(|record| record.timestamp >= cutoff)
                .map(|record| format!("{} {}\n", record.timestamp, record.command))
                .collect::<String>()
                .into_bytes()
        };
        let mut model = self.model.lock().await;
        let before = model.clone();
        if let Err(error) = crate::file::write_bytes(&mut model, &args[3], bytes) {
            return err(tag, 408, &format!("408 Operation failed: {error}"));
        }
        if let Err(error) = Database::from_server(&model).save(&self.state_path) {
            tracing::error!("C-Gate LOG EXTRACT commit failed: {error}");
            if repository_io::commit_applied(&error) {
                return repository_uncertain(tag);
            }
            *model = before;
            return err(
                tag,
                500,
                "500 Log extract commit failed; change rolled back",
            );
        }
        ok(tag, vec![], "200 OK.")
    }

    /// Native `PROJECT DIRFULL` over cmqttd's atomic repository. Unlike the
    /// vendor daemon there is no loaded-versus-on-disk split: every project
    /// in this model is already durable, so every row is available and loaded.
    async fn project_dirfull(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 2 {
            return err(tag, 400, "400 Syntax Error.");
        }
        let model = self.model.lock().await;
        let mut projects = model.projects.keys().cloned().collect::<Vec<_>>();
        projects.sort();
        let mut rows = projects
            .into_iter()
            .map(|name| format!("project=\"{name}\" desc=\"{name}\""))
            .collect::<Vec<_>>();
        let Some(last) = rows.pop() else {
            return Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: "124 no projects found".to_string(),
                status: 124,
            };
        };
        Response {
            tag: tag.to_string(),
            lines: rows,
            final_text: format!("123 {last}"),
            status: 123,
        }
    }

    /// Read the three NAC JSON projections retained by C-Gate 3.4. cmqttd's
    /// project importer does not yet retain NACObjectList definitions, so the
    /// object and routing projections are exactly empty. NAC_TAGMAP is built
    /// from the durable network/application/group/level tag database.
    async fn dbgetjson(
        &self,
        client: &ClientState,
        tag: &str,
        words: &[&str],
        upper: &[String],
    ) -> Response {
        let sub = upper.get(1).map(String::as_str).unwrap_or("");
        let valid_arity = match sub {
            "NAC_OBJECTS_LIST" => matches!(words.len(), 3 | 4),
            "NAC_ROUTING_TABLE" | "NAC_TAGMAP" => words.len() == 3,
            _ => false,
        };
        if !valid_arity {
            return err(tag, 400, "400 Syntax Error.");
        }
        let model = self.model.lock().await;
        let (project_name, network_address, _) =
            match resolve_database_unit(&model, client.current.as_deref(), words[2]) {
                Ok(unit) => unit,
                Err(reason) => return err(tag, reason.0, &reason.1),
            };
        match sub {
            "NAC_OBJECTS_LIST" => Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: "346 []".to_string(),
                status: 346,
            },
            "NAC_ROUTING_TABLE" => json_document(tag, "[]".to_string()),
            "NAC_TAGMAP" => {
                let Some(project) = model.projects.get(&project_name) else {
                    return err(tag, 500, "500 Unable to get the project information.");
                };
                let Some(network) = project.networks.get(&network_address) else {
                    return err(
                        tag,
                        401,
                        "401 Error occurred when getting the local network information.",
                    );
                };
                let rows = nac_tagmap_rows(&model, &project_name, network_address, &network.name);
                match serde_json::to_string(&rows) {
                    Ok(json) => json_document(tag, json),
                    Err(error) => {
                        tracing::error!("NAC tag-map JSON serialization failed: {error}");
                        err(tag, 500, "500 Error occurred when generating JSON message.")
                    }
                }
            }
            _ => unreachable!("validated DBGETJSON subcommand"),
        }
    }

    /// Fixed native deploy-queue event-channel catalogue and per-connection
    /// subscription state. Queue operations may publish these channels; this
    /// endpoint never invents notifications for unsupported operations.
    fn event_channel(
        &self,
        client: &mut ClientState,
        tag: &str,
        words: &[&str],
        upper: &[String],
    ) -> Response {
        if words.len() == 1 || (words.len() == 2 && words[1] == "?") {
            return command_help(tag, EVENT_CHANNEL_HELP);
        }
        let sub = upper.get(1).map(String::as_str).unwrap_or("");
        if sub == "LIST" && words.len() == 2 {
            let lines = EVENT_CHANNELS
                .iter()
                .map(|(name, description)| {
                    format!(
                        "130-{}",
                        serde_json::to_string(&EventChannelDescriptor { name, description })
                            .expect("static event-channel strings serialize")
                    )
                })
                .collect();
            return Response {
                tag: tag.to_string(),
                lines,
                final_text: "200 OK.".to_string(),
                status: 200,
            };
        }
        if !matches!(sub, "SUB" | "UNSUB") || words.len() != 3 {
            return err(tag, 400, "400 Syntax Error.");
        }
        let channel = words[2];
        if !EVENT_CHANNELS.iter().any(|(name, _)| *name == channel) {
            return Response {
                tag: tag.to_string(),
                lines: vec!["451-channel does not exist.".to_string()],
                final_text: format!(
                    "400 Syntax Error: Invalid parameter for <channel-type>: {channel}"
                ),
                status: 400,
            };
        }
        if sub == "SUB" {
            if client.event_channels.insert(channel.to_string()) {
                ok(tag, vec![], "200 OK: added")
            } else {
                Response {
                    tag: tag.to_string(),
                    lines: Vec::new(),
                    final_text: "201 Service ready: already subscribed".to_string(),
                    status: 201,
                }
            }
        } else if client.event_channels.remove(channel) {
            ok(tag, vec![], "200 OK: removed")
        } else {
            Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: "201 Service ready: already unsubscribed".to_string(),
                status: 201,
            }
        }
    }

    async fn advisory_lock(
        &self,
        client: &mut ClientState,
        tag: &str,
        words: &[&str],
        lock: bool,
    ) -> Response {
        if words.len() != 2 {
            return err(tag, 400, "400 Syntax Error.");
        }
        let canonical = {
            let model = self.model.lock().await;
            match resolve_advisory_object(&model, client.current.as_deref(), words[1]) {
                Ok(canonical) => canonical,
                Err((status, text)) => return err(tag, status, &text),
            }
        };
        let owner = *client.advisory_identity.get_or_insert_with(|| {
            client.command_session.unwrap_or_else(|| {
                u64::MAX - self.next_advisory_identity.fetch_add(1, Ordering::Relaxed)
            })
        });
        let mut locks = self.advisory_locks.lock().await;
        if lock {
            if let Some(existing) = locks.get(&canonical) {
                return Response {
                    tag: tag.to_string(),
                    lines: Vec::new(),
                    final_text: format!(
                        "425 {canonical}: Already locked by:{}",
                        advisory_owner_name(*existing)
                    ),
                    status: 425,
                };
            }
            locks.insert(canonical.clone(), owner);
            client.advisory_locks.insert(canonical.clone());
            Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("225 {canonical}: Locked."),
                status: 225,
            }
        } else if locks.get(&canonical) == Some(&owner) {
            locks.remove(&canonical);
            client.advisory_locks.remove(&canonical);
            Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("226 {canonical}: Unlocked."),
                status: 226,
            }
        } else {
            Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("426 {canonical}: Unlock failed."),
                status: 426,
            }
        }
    }

    async fn release_advisory_locks(&self, client: &mut ClientState) {
        let Some(owner) = client.advisory_identity else {
            client.advisory_locks.clear();
            return;
        };
        let mut locks = self.advisory_locks.lock().await;
        for object in client.advisory_locks.drain() {
            if locks.get(&object) == Some(&owner) {
                locks.remove(&object);
            }
        }
    }

    /// Native C-Gate command-session inspection. The registry is populated
    /// only by real TCP/TLS connections, remains independent of project and
    /// PCI state, and is discarded when the connection ends.
    async fn session_id(
        &self,
        client: &ClientState,
        response_tag: &str,
        words: &[&str],
        upper: &[String],
    ) -> Response {
        let Some(id) = client.command_session else {
            return err(response_tag, 500, "500 no session found");
        };
        match upper.get(1).map(String::as_str) {
            None if words.len() == 1 => Response {
                tag: response_tag.to_string(),
                lines: Vec::new(),
                final_text: format!("300 sessionID=cmd{id}"),
                status: 300,
            },
            Some("ALL") => {
                // C-Gate 3.4 ignores words after ALL. Preserve that observed
                // behavior even though the public syntax documents no tail.
                let sessions = self.command_sessions.lock().await;
                let mut rows = sessions
                    .sessions
                    .iter()
                    .map(|(session_id, session)| {
                        let tag = session
                            .tag
                            .as_ref()
                            .map_or_else(String::new, |value| format!(" tag={value}"));
                        format!(
                            "sessionID=cmd{session_id} origin={} from={}{}",
                            session.origin, session.connected_at, tag
                        )
                    })
                    .collect::<Vec<_>>();
                let Some(last) = rows.pop() else {
                    return err(response_tag, 500, "500 no session found");
                };
                Response {
                    tag: response_tag.to_string(),
                    lines: rows.into_iter().map(|row| format!("300-{row}")).collect(),
                    final_text: format!("300 {last}"),
                    status: 300,
                }
            }
            Some("TAG") if words.len() >= 3 => {
                let mut sessions = self.command_sessions.lock().await;
                let Some(session) = sessions.sessions.get_mut(&id) else {
                    return err(response_tag, 500, "500 no session found");
                };
                if session.tag.is_some() {
                    return err(
                        response_tag,
                        408,
                        "408 Operation failed: tag name has already been set",
                    );
                }
                // Native C-Gate collapses command whitespace, retains quote
                // characters literally, and publishes the joined tail.
                session.tag = Some(words[2..].join(" "));
                ok(response_tag, vec![], "200 OK.")
            }
            Some("TAG") => err(response_tag, 400, "400 Syntax Error: tag name not supplied"),
            _ => err(response_tag, 400, "400 Syntax Error."),
        }
    }

    /// Native LOGIN query/user authentication plus the established optional
    /// one-token cmqttd recovery credential. Candidate secrets never enter
    /// logs, events, replies, LIST output or persisted plaintext.
    async fn session_auth(&self, client: &mut ClientState, tag: &str, words: &[&str]) -> Response {
        if words[0].eq_ignore_ascii_case("LOGOUT") {
            self.release_advisory_locks(client).await;
            client.authenticated = false;
            let model = self.model.lock().await;
            let level = connection_access_level(&model, client);
            client.access_level = Some(level);
            client.recovery_only =
                level == CgateAccessLevel::None && self.auth_token_hash.get().is_some();
            return if self.auth_token_hash.get().is_some() {
                // Preserve the established cmqttd recovery-token contract.
                ok(tag, vec![], "200 OK")
            } else {
                Response {
                    tag: tag.to_string(),
                    lines: Vec::new(),
                    final_text: format!("211 Access level set to: {}", level.name()),
                    status: 211,
                }
            };
        }
        let current = self.ensure_access_level(client).await;
        if words.len() == 1 {
            return Response {
                tag: tag.to_string(),
                lines: Vec::new(),
                final_text: format!("210 Access level: {}", current.name()),
                status: 210,
            };
        }

        if words.len() == 2 {
            let Some(expected) = self.auth_token_hash.get() else {
                // Native LOGIN with a username but no password is a parser
                // error, not a failed credential check.
                return err(tag, 400, "400 Syntax Error.");
            };
            let candidate = auth::sha256(words[1].as_bytes());
            if auth::constant_time_eq(&candidate, expected) {
                self.release_advisory_locks(client).await;
                client.authenticated = true;
                client.access_level = Some(CgateAccessLevel::Max);
                client.recovery_only = false;
                client.login_attempts = 0;
                return ok(tag, vec![], "200 OK");
            }
            client.authenticated = false;
            client.login_attempts = client.login_attempts.saturating_add(1);
            return err(tag, 420, "420 LOGIN failed");
        }

        // Address admission precedes native user authentication. An unmatched
        // peer gets only the independent recovery-token path, so an ACCESS
        // username cannot silently bypass an explicitly installed address
        // policy.
        if client.recovery_only {
            client.authenticated = false;
            client.login_attempts = client.login_attempts.saturating_add(1);
            return err(tag, 422, "422 Username and Password do not match.");
        }

        let matched = {
            let model = self.model.lock().await;
            model
                .access_entries
                .iter()
                .find(|entry| entry.authenticates(words[1], words[2]))
                .map(AccessEntry::level)
        };
        let Some(level) = matched else {
            if self.auth_token_hash.get().is_some() {
                client.authenticated = false;
            }
            client.login_attempts = client.login_attempts.saturating_add(1);
            return err(tag, 422, "422 Username and Password do not match.");
        };
        self.release_advisory_locks(client).await;
        client.access_level = Some(level);
        client.recovery_only = false;
        client.authenticated = level.can_manage_access();
        client.login_attempts = 0;
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!("211 Access level set to: {}", level.name()),
            status: 211,
        }
    }

    fn addressed_application(&self, address: &str) -> Option<(u8, u8)> {
        let parts: Vec<_> = address
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let (project, network, application) = match parts.as_slice() {
            [network, application] => (self.project.as_str(), *network, *application),
            [project, network, application] => (*project, *network, *application),
            _ => return None,
        };
        let network = network.parse::<u8>().ok()?;
        let application = parse_application(application)?;
        (project == self.project).then_some((network, application))
    }

    fn group_path(&self, address: &str) -> Option<(u8, u8, u8)> {
        if address.starts_with('!') {
            return None;
        }
        let parts = address
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        let (project, network, application, group) = match parts.as_slice() {
            [network, application, group] => {
                (self.project.as_str(), *network, *application, *group)
            }
            [project, network, application, group] => (*project, *network, *application, *group),
            _ => return None,
        };
        let network = network.parse::<u8>().ok()?;
        let application = parse_application(application)?;
        let group = group.parse::<u8>().ok()?;
        (project == self.project).then_some((network, application, group))
    }

    /// Toolkit's recovered `GET <unit> <parameter>` family. Model-backed
    /// values win; known unit parameters without a current cached value answer
    /// their bounded empty/zero representation instead of the generic 402.
    async fn unit_get_parameter(
        &self,
        tag: &str,
        address: &str,
        attribute: &str,
    ) -> Option<Response> {
        const PARAMETERS: &[&str] = &[
            "DCPVersion",
            "DSIChannelStatus",
            "DSIUnitStatus",
            "Current",
            "OpStats",
            "ChannelMode",
            "ControlMode",
            "ErrorState",
            "DCPPanic1InputActive",
            "DCPPanic2InputActive",
            "DCPPanic3InputActive",
            "DCPBackupGenActive",
            "DCPHalogenCleanupActive",
            "RawValue",
            "UnitTemperature",
            "UnitSupplyVoltage",
            "BackgroundSignalPower",
            "LastPacketReceivedPower",
        ];
        if !PARAMETERS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(attribute))
        {
            return None;
        }
        let path = if address.starts_with("//") {
            address.to_string()
        } else {
            format!("//{}/{}", self.project, address.trim_matches('/'))
        };
        let (project, network, unit) = Server::split_unit(&path)?;
        if project != self.project || network != self.network {
            return Some(err(
                tag,
                404,
                "404 Network is not connected to this service",
            ));
        }
        let value = {
            let model = self.model.lock().await;
            let Some(network) = model
                .projects
                .get(&project)
                .and_then(|project| project.networks.get(&network))
            else {
                return Some(err(tag, 404, "404 Network not found"));
            };
            let Some(unit_record) = network
                .physical
                .get(&unit)
                .or_else(|| network.units.get(&unit))
            else {
                return Some(err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {address} (Unit not found)"),
                ));
            };
            unit_record
                .fields
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(attribute))
                .map(|(_, value)| value.clone())
                .unwrap_or_else(|| {
                    if attribute.eq_ignore_ascii_case("OpStats") {
                        "{}".to_string()
                    } else if attribute.eq_ignore_ascii_case("DCPVersion") {
                        "0".to_string()
                    } else if attribute.eq_ignore_ascii_case("ErrorState")
                        || attribute.eq_ignore_ascii_case("DSIChannelStatus")
                        || attribute.eq_ignore_ascii_case("DSIUnitStatus")
                    {
                        "unknown".to_string()
                    } else if attribute.ends_with("InputActive")
                        || attribute == "DCPBackupGenActive"
                        || attribute == "DCPHalogenCleanupActive"
                    {
                        "no".to_string()
                    } else {
                        "0".to_string()
                    }
                })
        };
        let name = if attribute.eq_ignore_ascii_case("DCPVersion") {
            "dcpversion"
        } else {
            attribute
        };
        Some(Server::property(tag, address, name, &value))
    }

    async fn measurement_get(&self, tag: &str, address: &str, attribute: &str) -> Option<Response> {
        let path = measurement_object_path(address, &self.project)?;
        let (project, network) = path.project_network();
        if project != self.project || network != self.network {
            return Some(err(
                tag,
                404,
                "404 Network is not connected to this service",
            ));
        }
        let state = self.measurement_state.lock().await;
        let exists = match path {
            MeasurementObjectPath::Application { .. } => !state.is_empty(),
            MeasurementObjectPath::Device { device, .. } => {
                state.keys().any(|(candidate, _)| *candidate == device)
            }
            MeasurementObjectPath::Channel {
                device, channel, ..
            } => state.contains_key(&(device, channel)),
        };
        let canonical = path.canonical();
        if !exists {
            return Some(err(
                tag,
                401,
                &format!("401 Bad object or device ID: {canonical} (Object not found)"),
            ));
        }
        let value = if attribute.eq_ignore_ascii_case("State") {
            Some("ok".to_string())
        } else {
            match path {
                MeasurementObjectPath::Application { .. }
                    if attribute.eq_ignore_ascii_case("Devices") =>
                {
                    let mut devices = state.keys().map(|(device, _)| *device).collect::<Vec<_>>();
                    devices.sort_unstable();
                    devices.dedup();
                    Some(
                        devices
                            .into_iter()
                            .map(|device| device.to_string())
                            .collect::<Vec<_>>()
                            .join(","),
                    )
                }
                MeasurementObjectPath::Device { device, .. }
                    if attribute.eq_ignore_ascii_case("Channels") =>
                {
                    let mut channels = state
                        .keys()
                        .filter_map(|(candidate, channel)| {
                            (*candidate == device).then_some(*channel)
                        })
                        .collect::<Vec<_>>();
                    channels.sort_unstable();
                    Some(
                        channels
                            .into_iter()
                            .map(|channel| channel.to_string())
                            .collect::<Vec<_>>()
                            .join(","),
                    )
                }
                MeasurementObjectPath::Channel {
                    device, channel, ..
                } if attribute.eq_ignore_ascii_case("Data") => {
                    match state.get(&(device, channel)).copied().flatten() {
                        Some(observation) => {
                            let data = observation.data;
                            Some(format!(
                                "{},{},{},{}",
                                data.value,
                                data.multiplier,
                                data.units,
                                observation.observed_at.elapsed().as_millis()
                            ))
                        }
                        None => Some("0,0,0,-1".to_string()),
                    }
                }
                _ => None,
            }
        };
        Some(match value {
            Some(value) => Server::property(tag, &canonical, attribute, &value),
            None => err(
                tag,
                402,
                &format!(
                    "402 Operation not supported by: {canonical} (Parameter {} not found)",
                    attribute.to_ascii_lowercase()
                ),
            ),
        })
    }

    fn mediatransport_application(&self, tag: &str, address: &str) -> Result<(u8, u8), Response> {
        let parts = address
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        let network_not_found = || {
            err(
                tag,
                401,
                &format!("401 Bad object or device ID: {address} (Network not found)"),
            )
        };
        let object_not_found = || {
            err(
                tag,
                401,
                &format!("401 Bad object or device ID: {address} (Object not found)"),
            )
        };
        let (network, application) = match parts.as_slice() {
            [network, application] => {
                let network = network.parse::<u8>().map_err(|_| network_not_found())?;
                (
                    network,
                    parse_application(application).ok_or_else(object_not_found)?,
                )
            }
            [project, network, application] => {
                let network = network.parse::<u8>().map_err(|_| object_not_found())?;
                if *project != self.project {
                    return Err(object_not_found());
                }
                (
                    network,
                    parse_application(application).ok_or_else(object_not_found)?,
                )
            }
            [_] => return Err(network_not_found()),
            _ => return Err(object_not_found()),
        };
        if application != APP_MEDIA_TRANSPORT {
            return Err(err(
                tag,
                402,
                &format!("402 Operation not supported by: {address}"),
            ));
        }
        Ok((network, application))
    }

    async fn net_pingu(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        if words.len() != 3 || self.addressed_network(words[2]).is_none() {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            return staged.handle(line);
        }
        let validation = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if validation.status >= 400 {
            return validation;
        }
        let target = self
            .addressed_network(words[2])
            .expect("validated network address");
        let route = match self.route_to_network(target).await {
            Ok(route) => route,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical network route unavailable: {error}"),
                )
            }
        };
        let (pci_generation, pci) = self.current_pci_epoch().await;
        let states = match if route.is_empty() {
            pci.install_mmi().await
        } else {
            pci.install_mmi_routed(&route).await
        } {
            Ok(states) => states,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical installation MMI failed: {error}"),
                )
            }
        };
        let addresses: Vec<u8> = states
            .iter()
            .enumerate()
            .filter_map(|(address, state)| (*state != 0).then_some(address as u8))
            .collect();
        let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
            return err(
                tag,
                408,
                "408 Physical installation MMI invalidated by PCI reconnect",
            );
        };
        if let Some(network) = self
            .model
            .lock()
            .await
            .projects
            .get_mut(&self.project)
            .and_then(|project| project.networks.get_mut(&target))
        {
            let previous = std::mem::take(&mut network.physical);
            network.physical = addresses
                .iter()
                .map(|address| {
                    let unit = previous
                        .get(address)
                        .cloned()
                        .unwrap_or_else(|| Unit::blank(*address, ""));
                    (*address, unit)
                })
                .collect();
        }
        let list = addresses
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        ok(tag, vec![format!("302-Units={list}")], "200 OK.")
    }

    async fn net_sync(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        if words.len() < 3 || self.addressed_network(words[2]).is_none() {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            return staged.handle(line);
        }
        let mut validation = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if validation.status >= 400 {
            return validation;
        }
        let target = self
            .addressed_network(words[2])
            .expect("validated network address");
        let route = match self.route_to_network(target).await {
            Ok(route) => route,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical network route unavailable: {error}"),
                )
            }
        };
        self.set_network_state(target, NetworkState::Syncing).await;
        let (pci_generation, pci) = self.current_pci_epoch().await;
        let (interface_units, configured_keygl5) = {
            let model = self.model.lock().await;
            let project = &model.projects[&self.project];
            let interface_units = project.networks[&self.network]
                .units
                .values()
                .filter(|unit| {
                    let unit_type = unit.unit_type.to_ascii_uppercase();
                    unit_type.starts_with("PC_CNI") || unit_type.starts_with("PC_PCI")
                })
                .map(|unit| unit.address)
                .collect::<Vec<_>>();
            let configured_keygl5 = project.networks[&target]
                .units
                .values()
                .filter(|unit| crate::dlt_profiles::is_edlt_class(&unit.unit_type))
                .map(|unit| unit.address)
                .collect::<HashSet<_>>();
            (interface_units, configured_keygl5)
        };
        let local = match interface_units.as_slice() {
            [address] => pci.set_local_unit_hint(*address).map(|()| *address),
            [] => pci.discover_local_unit().await,
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "configured network has multiple local-interface units",
            )),
        };
        if let Err(error) = local {
            self.set_network_state(target, NetworkState::Open).await;
            return err(
                tag,
                408,
                &format!("408 Physical interface discovery failed: {error}"),
            );
        }
        let states = match if route.is_empty() {
            pci.install_mmi().await
        } else {
            pci.install_mmi_routed(&route).await
        } {
            Ok(states) => states,
            Err(error) => {
                self.set_network_state(target, NetworkState::Open).await;
                return err(
                    tag,
                    408,
                    &format!("408 Physical network synchronization failed: {error}"),
                );
            }
        };
        let addresses: Vec<u8> = states
            .iter()
            .enumerate()
            .filter_map(|(address, state)| (*state != 0).then_some(address as u8))
            .collect();
        struct SyncedIdentity {
            address: u8,
            mmi_state: u8,
            unit_type: String,
            identify_version: String,
            serial: String,
            serial_alternates: Vec<String>,
            has_exactly_one_known_serial_reply: bool,
            extended_firmware: Option<String>,
            applications: Option<[u8; 2]>,
            widget_groups: Option<String>,
            net_voltage: Option<String>,
        }

        let mut identities = Vec::with_capacity(addresses.len());
        let mut duplicate_events = Vec::new();
        for address in addresses {
            let unit_type = match if route.is_empty() {
                pci.identify_first(address, 1).await
            } else {
                pci.identify_first_routed(&route, address, 1).await
            } {
                Ok(Some(data)) => match identity_text(&data, "unit type") {
                    Ok(value) => value,
                    Err(error) => {
                        self.set_network_state(target, NetworkState::Open).await;
                        return err(
                            tag,
                            408,
                            &format!(
                                "408 Physical identity synchronization failed at address {address}: {error}"
                            ),
                        );
                    }
                },
                Ok(None) => String::new(),
                Err(error) => {
                    self.set_network_state(target, NetworkState::Open).await;
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Physical identity synchronization failed at address {address}: {error}"
                        ),
                    );
                }
            };
            let firmware = match if route.is_empty() {
                pci.identify_first(address, 2).await
            } else {
                pci.identify_first_routed(&route, address, 2).await
            } {
                Ok(Some(data)) => match identity_text(&data, "firmware version") {
                    Ok(value) => value,
                    Err(error) => {
                        self.set_network_state(target, NetworkState::Open).await;
                        return err(
                            tag,
                            408,
                            &format!(
                                "408 Physical identity synchronization failed at address {address}: {error}"
                            ),
                        );
                    }
                },
                Ok(None) => String::new(),
                Err(error) => {
                    self.set_network_state(target, NetworkState::Open).await;
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Physical identity synchronization failed at address {address}: {error}"
                        ),
                    );
                }
            };
            let serial_replies = match if route.is_empty() {
                pci.identify_all(address, 4).await
            } else {
                pci.identify_all_routed(&route, address, 4).await
            } {
                Ok(replies) => replies,
                Err(error) => {
                    self.set_network_state(target, NetworkState::Open).await;
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Physical serial synchronization failed at address {address}: {error}"
                        ),
                    );
                }
            };
            let serials = match known_serials(&serial_replies) {
                Ok(serials) => serials,
                Err(error) => {
                    self.set_network_state(target, NetworkState::Open).await;
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Physical serial synchronization failed at address {address}: {error}"
                        ),
                    );
                }
            };
            let has_exactly_one_known_serial_reply =
                serial_replies.len() == 1 && serials.len() == 1;
            let net_voltage = match serial_replies.as_slice() {
                [reply] => net_voltage_text(reply),
                _ => None,
            };
            // P3d: surface duplicate-address conflicts on the event channel
            // and retain the observed set in the volatile snapshot. The scalar
            // `serial` keeps "" on conflict (SerialNumber getter/SET
            // semantics unchanged); the sorted `serial_alternates` carry
            // the evidence. The event names the address and every observed
            // serial, sorted for deterministic output:
            // `#e# net {network} sync duplicate {address} {serial...}`.
            // Single observations store the serial with empty alternates;
            // zero observations store "" with empty alternates as before.
            let (serial, serial_alternates) = if serials.len() == 1 {
                (serials.into_iter().next().unwrap(), Vec::new())
            } else if serials.len() > 1 {
                let mut duplicates: Vec<_> = serials.into_iter().collect();
                duplicates.sort();
                duplicate_events.push(format!(
                    "#e# net {} sync duplicate {address} {}",
                    target,
                    duplicates.join(" ")
                ));
                (String::new(), duplicates)
            } else {
                (String::new(), Vec::new())
            };
            identities.push(SyncedIdentity {
                address,
                mmi_state: states[usize::from(address)],
                unit_type,
                identify_version: firmware,
                serial,
                serial_alternates,
                has_exactly_one_known_serial_reply,
                extended_firmware: None,
                applications: None,
                widget_groups: None,
                net_voltage,
            });
        }

        // Complete every required identity transaction before the optional
        // KEYGL5 reads. Retained C-Gate classfile bytecode proves this order:
        // CBusOEMUnit.o() dispatches CBusEdlt.t() (OEM-routed 0xFB/9), then
        // CBusEdlt.n() reads OEM memory address 16/2 before invoking the
        // ignored-result OEM-routed 0xFA/44 WidgetGroups helper. The reads
        // remain optional for overall identity SYNC. An incomplete read
        // faults the programming lane, so later optional calls fail closed
        // without replay; every unavailable
        // value remains None and is invalidated at commit. These addressed
        // replies carry no serial identity, so only a non-error present MMI
        // state (one or two) with exactly one raw IDENTIFY4 reply carrying a
        // known serial is eligible. Live direct networks legitimately report
        // unique units in both states, and the bounded IDENTIFY4 collection
        // supplies the independent uniqueness guard. State three and zero or
        // multiple raw replies (including repeated known replies or mixed
        // known/unknown replies) remain ambiguous and must not be queried or
        // exposed as one device's metadata.
        let mut metadata_warnings = Vec::new();
        'metadata: for identity in &mut identities {
            if crate::dlt_profiles::is_edlt_class(&identity.unit_type)
                && configured_keygl5.contains(&identity.address)
                && mmi_state_is_present_non_error(identity.mmi_state)
                && identity.has_exactly_one_known_serial_reply
            {
                identity.extended_firmware = match if route.is_empty() {
                    pci.read_edlt_extended_firmware(identity.address).await
                } else {
                    pci.read_edlt_extended_firmware_routed(&route, identity.address)
                        .await
                } {
                    Ok(value) => Some(value),
                    Err(error) => {
                        metadata_warnings.push((
                            identity.address,
                            "FirmwareVersion",
                            error.to_string(),
                        ));
                        break 'metadata;
                    }
                };
                identity.applications = match if route.is_empty() {
                    pci.read_edlt_applications(identity.address).await
                } else {
                    pci.read_edlt_applications_routed(&route, identity.address)
                        .await
                } {
                    Ok(value) => Some(value),
                    Err(error) => {
                        metadata_warnings.push((
                            identity.address,
                            "Application/Application2",
                            error.to_string(),
                        ));
                        break 'metadata;
                    }
                };
                identity.widget_groups = match if route.is_empty() {
                    pci.read_edlt_widget_groups(identity.address).await
                } else {
                    pci.read_edlt_widget_groups_routed(&route, identity.address)
                        .await
                } {
                    Ok(value) => Some(value),
                    Err(error) => {
                        metadata_warnings.push((
                            identity.address,
                            "WidgetGroups",
                            error.to_string(),
                        ));
                        break 'metadata;
                    }
                };
            }
        }

        let metadata_failure_detail = metadata_warnings
            .first()
            .map(|(address, field, error)| format!("unit {address} {field}: {error}"));

        // A reconnect or transport loss invalidates everything collected by
        // this command. Serialize the check with set_pci so a stale task can
        // neither repopulate the cleared cache nor emit a false sync-ok after
        // replacement starts.
        let _generation_gate = self.pci_generation_gate.lock().await;
        let current_pci = self.pci.read().await;
        if self.pci_generation.load(Ordering::Acquire) != pci_generation
            || !Arc::ptr_eq(&current_pci, &pci)
        {
            if let Some(detail) = metadata_failure_detail.as_deref() {
                return err(
                    tag,
                    408,
                    &format!(
                        "408 Physical metadata synchronization failed at {detail}; invalidated by PCI reconnect"
                    ),
                );
            }
            return err(
                tag,
                408,
                "408 Physical network synchronization invalidated by PCI reconnect",
            );
        }
        if !pci.is_connected() {
            drop(current_pci);
            if let Some(network) = self
                .model
                .lock()
                .await
                .projects
                .get_mut(&self.project)
                .and_then(|project| project.networks.get_mut(&target))
            {
                network.physical.clear();
                network.state = NetworkState::Closed;
            }
            if let Some(detail) = metadata_failure_detail.as_deref() {
                return err(
                    tag,
                    408,
                    &format!(
                        "408 Physical metadata synchronization failed at {detail}; PCI generation retired"
                    ),
                );
            }
            return err(
                tag,
                408,
                "408 Physical network synchronization lost the PCI connection",
            );
        }
        let (new_units, network_oid) = {
            let mut model = self.model.lock().await;
            let mut new_units = Vec::new();
            let mut network_oid = String::new();
            if let Some(network) = model
                .projects
                .get_mut(&self.project)
                .and_then(|project| project.networks.get_mut(&target))
            {
                network_oid = network.oid.clone();
                let previous = std::mem::take(&mut network.physical);
                let newly_seen: std::collections::HashSet<u8> = identities
                    .iter()
                    .map(|identity| identity.address)
                    .filter(|address| !previous.contains_key(address))
                    .collect();
                network.physical = identities
                    .into_iter()
                    .map(|identity| {
                        let mut unit = previous
                            .get(&identity.address)
                            .cloned()
                            .unwrap_or_else(|| Unit::blank(identity.address, ""));
                        unit.unit_type = identity.unit_type;
                        // Version remains the ordinary IDENTIFY2 value. The
                        // separate native 0xFB result is a volatile field override
                        // for FirmwareVersion only; database records are untouched.
                        unit.firmware = identity.identify_version;
                        unit.serial = identity.serial;
                        unit.serial_alternates = identity.serial_alternates;
                        for field in [
                            "Version",
                            "FirmwareVersion",
                            "Application",
                            "Application2",
                            "WidgetGroups",
                            "NetVoltage",
                        ] {
                            unit.fields.remove(field);
                        }
                        if let Some(voltage) = identity.net_voltage {
                            unit.fields.insert("NetVoltage".into(), voltage);
                        }
                        if let Some(firmware) = identity.extended_firmware {
                            unit.fields.insert("FirmwareVersion".into(), firmware);
                        }
                        if let Some([primary, secondary]) = identity.applications {
                            unit.fields
                                .insert("Application".into(), primary.to_string());
                            unit.fields
                                .insert("Application2".into(), secondary.to_string());
                        }
                        if let Some(widget_groups) = identity.widget_groups {
                            unit.fields.insert("WidgetGroups".into(), widget_groups);
                        }
                        (identity.address, unit)
                    })
                    .collect();
                network.state = NetworkState::Ok;
                for address in newly_seen {
                    if let Some(unit) = network.physical.get(&address) {
                        new_units.push((
                            address,
                            unit.unit_type.clone(),
                            unit.firmware.clone(),
                            unit.oid.clone(),
                        ));
                    }
                }
            }
            (new_units, network_oid)
        };
        for (address, field, error) in metadata_warnings {
            let detail = format!("unit {address} {field}: {error}");
            validation
                .lines
                .push(format!("300-MetadataWarning={detail}"));
            let _ = self.events.send(format!(
                "#e# net {target} sync metadata failed {address} {field} {error}"
            ));
        }
        for event in duplicate_events {
            let _ = self.events.send(event);
        }
        let _ = self.events.send(format!("#e# net {target} sync ok"));
        let network_path = format!("//{}/{}", self.project, target);
        for (address, unit_type, firmware, unit_oid) in new_units {
            self.publish_new_unit_events(
                &network_path,
                &network_oid,
                address,
                &unit_type,
                &firmware,
            );
            self.publish_config_new_unit(&network_oid, address, &unit_type, &firmware, &unit_oid);
        }
        validation
    }

    async fn net_syncnew(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let validation = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if validation.status >= 400 || !(3..=4).contains(&words.len()) {
            return validation;
        }
        let Some(target) = self.addressed_network(words[2]) else {
            return err(
                tag,
                502,
                "502 Command requires a physical backend that is not implemented",
            );
        };
        let route = match self.route_to_network(target).await {
            Ok(route) => route,
            Err(error) => {
                return syncnew_response(
                    tag,
                    vec![(408, format!("Physical network route unavailable:{error}"))],
                );
            }
        };
        let selected = words.get(3).map(|unit| {
            unit.parse::<u8>()
                .expect("the staged C-Gate model validated the unit address")
        });

        if let Some(address) = selected {
            let already_modeled = {
                let model = self.model.lock().await;
                let network = &model.projects[&self.project].networks[&target];
                network.units.contains_key(&address) || network.physical.contains_key(&address)
            };
            if already_modeled {
                return syncnew_response(tag, vec![(408, "Unit already in model".to_string())]);
            }
        }

        let (pci_generation, pci) = self.current_pci_epoch().await;
        let interface_units = {
            let model = self.model.lock().await;
            model.projects[&self.project].networks[&self.network]
                .units
                .values()
                .filter(|unit| {
                    let unit_type = unit.unit_type.to_ascii_uppercase();
                    unit_type.starts_with("PC_CNI") || unit_type.starts_with("PC_PCI")
                })
                .map(|unit| unit.address)
                .collect::<Vec<_>>()
        };
        let local = match interface_units.as_slice() {
            [address] => pci.set_local_unit_hint(*address).map(|()| *address),
            [] => pci.discover_local_unit().await,
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "configured network has multiple local-interface units",
            )),
        };
        if let Err(error) = local {
            return syncnew_response(
                tag,
                vec![(408, format!("Interface discovery failed:{error}"))],
            );
        }

        let mut statuses = Vec::new();
        let mut merged = vec![0u8; 256];
        for pass in 1..=5 {
            let states = match if route.is_empty() {
                pci.install_mmi().await
            } else {
                pci.install_mmi_routed(&route).await
            } {
                Ok(states) => states,
                Err(error) => {
                    statuses.push((408, format!("Installation MMI failure:{error}")));
                    return syncnew_response(tag, statuses);
                }
            };
            if states.len() != merged.len() {
                statuses.push((
                    408,
                    "Installation MMI failure:incomplete address coverage".to_string(),
                ));
                return syncnew_response(tag, statuses);
            }
            for (combined, observed) in merged.iter_mut().zip(states) {
                if *combined != 3 && observed != 0 {
                    *combined = observed;
                }
            }
            statuses.push((120, format!("completed MMI {pass} of 5.")));
        }

        if let Some(address) = selected {
            if merged[address as usize] == 0 {
                statuses.push((408, "Unit at given address not found".to_string()));
                return syncnew_response(tag, statuses);
            }
            statuses.push((120, "unit found".to_string()));
            for attempt in 0..3 {
                statuses.push((120, format!("duplicate test {}/3", attempt + 1)));
                let count = match if route.is_empty() {
                    pci.duplicate_address_probe(address, attempt).await
                } else {
                    pci.duplicate_address_probe_routed(&route, address, attempt)
                        .await
                } {
                    Ok(count) => count,
                    Err(error) => {
                        statuses.push((408, format!("Duplicate test failed:{error}")));
                        return syncnew_response(tag, statuses);
                    }
                };
                if count > 1 {
                    if let Err(error) = self
                        .commit_syncnew_changes(
                            target,
                            pci_generation,
                            &pci,
                            &[address],
                            Vec::new(),
                            vec![format!("#e# net {target} syncnew duplicate {address}")],
                        )
                        .await
                    {
                        statuses.push((408, error));
                        return syncnew_response(tag, statuses);
                    }
                    statuses.push((408, format!("Duplicate units at address {address}")));
                    return syncnew_response(tag, statuses);
                }
            }
            statuses.push((120, "no duplicate found".to_string()));
            statuses.push((120, "identifying unit".to_string()));
            let identity = if route.is_empty() {
                syncnew_identity(&pci, address).await
            } else {
                syncnew_identity_routed(&pci, &route, address).await
            };
            match identity {
                Ok(unit) => {
                    let detail = syncnew_unit_detail(&unit);
                    match self
                        .commit_syncnew_changes(
                            target,
                            pci_generation,
                            &pci,
                            &[],
                            vec![unit],
                            vec![format!("#e# net {target} syncnew unit {address}")],
                        )
                        .await
                    {
                        Ok(()) => statuses.push((303, detail)),
                        Err(error) => statuses.push((408, error)),
                    }
                }
                Err(error) => {
                    if let Err(invalidated) = self
                        .commit_syncnew_changes(
                            target,
                            pci_generation,
                            &pci,
                            &[],
                            Vec::new(),
                            Vec::new(),
                        )
                        .await
                    {
                        statuses.push((408, invalidated));
                    } else {
                        statuses.push((
                            408,
                            format!("Identify failed for unit at address {address}: {error}"),
                        ));
                    }
                }
            }
            return syncnew_response(tag, statuses);
        }

        let modeled_identity = {
            let model = self.model.lock().await;
            let network = &model.projects[&self.project].networks[&target];
            (0u16..=255)
                .map(|address| {
                    let address = address as u8;
                    let modeled = network.units.contains_key(&address)
                        || network.physical.contains_key(&address);
                    let identified = network
                        .physical
                        .get(&address)
                        .or_else(|| network.units.get(&address))
                        .is_some_and(|unit| !unit.serial.is_empty());
                    (modeled, identified)
                })
                .collect::<Vec<_>>()
        };
        let mut found = false;
        let mut removals = Vec::new();
        let mut units = Vec::new();
        let mut events = Vec::new();
        for (address, state) in merged.into_iter().enumerate() {
            let address = address as u8;
            if state == 3 {
                removals.push(address);
                events.push(format!("#e# net {target} syncnew duplicate {address}"));
                statuses.push((303, format!("Duplicate Units Found: address={address}")));
                found = true;
                continue;
            }
            if state == 0
                || (modeled_identity[address as usize].0 && modeled_identity[address as usize].1)
            {
                continue;
            }
            match syncnew_identity_routed(&pci, &route, address).await {
                Ok(unit) => {
                    let detail = syncnew_unit_detail(&unit);
                    units.push(unit);
                    events.push(format!("#e# net {target} syncnew unit {address}"));
                    statuses.push((303, detail));
                }
                Err(_) => statuses.push((
                    408,
                    format!("Identify failed for unit at address {address}"),
                )),
            }
            found = true;
        }
        if !found {
            statuses.push((408, "No new units found".to_string()));
        }
        if let Err(error) = self
            .commit_syncnew_changes(target, pci_generation, &pci, &removals, units, events)
            .await
        {
            statuses.push((408, error));
        }
        syncnew_response(tag, statuses)
    }

    /// Publish a SYNCNEW discovery batch only while it still belongs to the
    /// active shared PCI generation. Holding the generation gate makes the
    /// transport check, cache update and event publication indivisible with
    /// respect to `set_pci`; a stale routed scan cannot repopulate either the
    /// direct or bridged cache after reconnect invalidation.
    async fn commit_syncnew_changes(
        &self,
        target: u8,
        generation: u64,
        pci: &Arc<PciClient>,
        removals: &[u8],
        units: Vec<Unit>,
        events: Vec<String>,
    ) -> Result<(), String> {
        let Some(_commit_guard) = self.pci_commit_guard(generation, pci).await else {
            return Err("Discovery invalidated by PCI reconnect".to_string());
        };

        let mut discovered = Vec::new();
        let mut network_oid = String::new();
        if let Some(network) = self
            .model
            .lock()
            .await
            .projects
            .get_mut(&self.project)
            .and_then(|project| project.networks.get_mut(&target))
        {
            network_oid = network.oid.clone();
            for address in removals {
                network.physical.remove(address);
            }
            for unit in units {
                if !network.physical.contains_key(&unit.address)
                    && !network.units.contains_key(&unit.address)
                {
                    discovered.push((
                        unit.address,
                        unit.unit_type.clone(),
                        unit.firmware.clone(),
                        unit.oid.clone(),
                    ));
                }
                network.physical.insert(unit.address, unit);
            }
        }
        for event in events {
            let _ = self.events.send(event);
        }
        let network_path = format!("//{}/{}", self.project, target);
        for (address, unit_type, firmware, unit_oid) in discovered {
            let oid = if network_oid.is_empty() {
                "-"
            } else {
                network_oid.as_str()
            };
            let timestamp = self.event_timestamp();
            let _ = self.events.send(format!(
                "#e# {timestamp} 733 {network_path} {oid} address: {address} unit type: {unit_type} version: {firmware}"
            ));
            if self.startup_background.report_new_objects {
                let _ = self.events.send(format!(
                    "#e# {timestamp} 829 {network_path} {oid} new cbus unit: address={address} type={unit_type} version={firmware} not defined for this network."
                ));
            }
            self.publish_config_new_unit(&network_oid, address, &unit_type, &firmware, &unit_oid);
        }
        Ok(())
    }

    /// Identify the project attached to the service's one shared physical
    /// interface. Native C-Gate creates a temporary network for the supplied
    /// interface, runs one installation MMI, counts every non-zero address,
    /// then reads parameter 35 from the first identifiable non-zero unit.
    ///
    /// cmqttd deliberately owns one PCI/CNI connection for MQTT and C-Gate.
    /// Consequently only the imported interface that backs that connection
    /// is admitted; another otherwise-valid interface remains fail-closed
    /// instead of opening a second transport behind MQTT's back.
    async fn net_project_identify(&self, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        let Some(interface) = words.get(2) else {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <interface>",
            );
        };
        if words.len() > 3 {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }
        let Some((interface_type, interface_address)) = parse_interface_spec(interface) else {
            return Response {
                tag: tag.to_string(),
                lines: vec![format!(
                    "470-Bad interface specification for NET0 {interface}"
                )],
                final_text:
                    "408 Operation failed: Can not open network (bad interface specification"
                        .to_string(),
                status: 408,
            };
        };

        let matches_shared_interface = {
            let model = self.model.lock().await;
            let network = &model.projects[&self.project].networks[&self.network];
            network.iface_type.eq_ignore_ascii_case(interface_type)
                && network.iface_addr == interface_address
        };
        if !matches_shared_interface {
            return err(
                tag,
                502,
                "502 Command requires the configured shared physical interface",
            );
        }

        let (generation, pci) = self.current_pci_epoch().await;
        let states = match pci.install_mmi().await {
            Ok(states) if states.len() == 256 => states,
            Ok(_) => {
                return err(
                    tag,
                    408,
                    "408 Operation failed: Installation MMI returned incomplete address coverage",
                );
            }
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Operation failed: Installation MMI failed: {error}"),
                );
            }
        };
        let unit_count = states.iter().filter(|state| **state != 0).count();
        let mut project = None;
        for address in 1u16..=255 {
            let address = address as u8;
            if states[address as usize] == 0 {
                continue;
            }
            // Native creates a level-zero unit before asking it for
            // ProjectName: IDENTIFY1, then IDENTIFY2 plus parameter 33. Keep
            // those prerequisites so a stray parameter-35 reply from an
            // address that cannot be identified cannot become the result.
            if project_identify_candidate(&pci, address).await.is_err() {
                continue;
            }
            let Ok(encoded) = pci.recall_parameter(address, 35, 6).await else {
                continue;
            };
            let Ok(decoded) = cbus_protocol::project_identity::decode_project_identity(&encoded)
            else {
                continue;
            };
            project = Some(decoded.trim().to_string());
            break;
        }

        let Some(_commit_guard) = self.pci_commit_guard(generation, &pci).await else {
            return err(
                tag,
                408,
                "408 Operation failed: PCI reconnected during project discovery",
            );
        };
        Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: format!(
                "305 Project={} UnitCount={unit_count}",
                project.as_deref().unwrap_or("null")
            ),
            status: 305,
        }
    }

    async fn net_set_project_identify(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let validation = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if validation.status >= 400 {
            return validation;
        }
        let Some(address) = words.get(2) else {
            return err(tag, 400, "400 NET SET_PROJECT_IDENTIFY requires a network");
        };
        let Some(target) = self.addressed_network(address) else {
            return err(tag, 400, "400 NET SET_PROJECT_IDENTIFY requires a network");
        };
        let route = match self.route_to_network(target).await {
            Ok(route) => route,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical network route unavailable: {error}"),
                );
            }
        };
        let identity = match parse_command(line)
            .ok()
            .and_then(|command| project_identity_argument(&command.body).ok())
        {
            Some(identity) => identity,
            None => {
                return err(
                    tag,
                    400,
                    "400 NET SET_PROJECT_IDENTIFY requires a project identity",
                );
            }
        };
        let encoded = match cbus_protocol::project_identity::encode_project_identity(&identity) {
            Ok(encoded) => encoded,
            Err(error) => {
                return err(tag, 408, &format!("408 Operation failed: {error}"));
            }
        };

        let (pci_generation, pci) = self.current_pci_epoch().await;
        let interface_units = {
            let model = self.model.lock().await;
            model.projects[&self.project].networks[&self.network]
                .units
                .values()
                .filter(|unit| {
                    let unit_type = unit.unit_type.to_ascii_uppercase();
                    unit_type.starts_with("PC_CNI") || unit_type.starts_with("PC_PCI")
                })
                .map(|unit| unit.address)
                .collect::<Vec<_>>()
        };
        let local = match interface_units.as_slice() {
            [address] => pci.set_local_unit_hint(*address).map(|()| *address),
            [] => pci.discover_local_unit().await,
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "configured network has multiple local-interface units",
            )),
        };
        if let Err(error) = local {
            return err(
                tag,
                408,
                &format!("408 Physical interface discovery failed: {error}"),
            );
        }
        let states = match if route.is_empty() {
            pci.install_mmi().await
        } else {
            pci.install_mmi_routed(&route).await
        } {
            Ok(states) => states,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical installation MMI failed: {error}"),
                );
            }
        };

        let mut selected = None;
        for (address, state) in states.iter().enumerate().skip(1) {
            // Native C-Gate chooses the first present nonzero unit. Admit both
            // non-error present states, then require exactly one valid serial
            // reply in a complete quiet-bounded IDENTIFY4 observation. Neither
            // MMI state is a uniqueness proof: the fresh serial window is.
            if !mmi_state_is_present_non_error(*state) {
                continue;
            }
            let address = address as u8;
            let unit_type = if route.is_empty() {
                pci.identify_first(address, 1).await
            } else {
                pci.identify_first_routed(&route, address, 1).await
            };
            match unit_type {
                Ok(Some(unit_type)) => match identity_text(&unit_type, "unit type") {
                    Ok(unit_type) => {
                        let serial_replies = match if route.is_empty() {
                            pci.identify_all(address, 4).await
                        } else {
                            pci.identify_all_routed(&route, address, 4).await
                        } {
                            Ok(replies) => replies,
                            Err(error) => {
                                return err(
                                    tag,
                                    408,
                                    &format!(
                                        "408 Project identify serial selection failed: {error}"
                                    ),
                                );
                            }
                        };
                        if let [reply] = serial_replies.as_slice() {
                            if serial_number(reply).is_ok_and(|serial| serial.is_some()) {
                                selected = Some((address, unit_type));
                                break;
                            }
                        }
                    }
                    Err(_) => continue,
                },
                Ok(None) => continue,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Project identify unit selection failed: {error}"),
                    );
                }
            }
        }
        let Some((address, unit_type)) = selected else {
            return err(
                tag,
                408,
                "408 Operation failed: Can't find unit to set project name in",
            );
        };
        let stored = if route.is_empty() {
            pci.set_project_identity_verified(address, &encoded).await
        } else {
            pci.set_project_identity_verified_routed(&route, address, &encoded)
                .await
        };
        if let Err(error) = stored {
            // Once STORE has been admitted, a transport failure or mismatched
            // readback makes any previous cached value unsafe to serve. A
            // definitive NAK is also cleared conservatively; a later SYNC or
            // successful write may repopulate the volatile field.
            // A self-retired client is still the captured generation until
            // set_pci installs its replacement. Invalidate under that weaker
            // epoch guard, but never clear data that a newer generation may
            // already have observed. set_pci itself clears the old cache when
            // it wins this race.
            if let Some(_invalidation_guard) =
                self.pci_invalidation_guard(pci_generation, &pci).await
            {
                self.clear_physical_project_name(target, address).await;
            }
            let detail = if error
                .to_string()
                .contains("unit rejected programming selector")
            {
                "project name save failed - Negative Acknowledge response from unit"
            } else if error.kind() == io::ErrorKind::TimedOut {
                "project name save failed - no response from unit"
            } else {
                "project name save failed - store to unit failed"
            };
            return err(tag, 408, &format!("408 Operation failed: {detail}"));
        }

        // Bind the verified readback and volatile-cache update to one shared
        // PCI generation. Holding this gate through the model mutation keeps
        // reconnect invalidation from being followed by an old result.
        let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
            return err(
                tag,
                408,
                "408 Operation failed: PCI reconnected during project identity update",
            );
        };
        if let Some(network) = self
            .model
            .lock()
            .await
            .projects
            .get_mut(&self.project)
            .and_then(|project| project.networks.get_mut(&target))
        {
            let unit = network
                .physical
                .entry(address)
                .or_insert_with(|| Unit::blank(address, ""));
            unit.unit_type = unit_type;
            unit.fields.insert(
                "ProjectName".to_string(),
                cbus_protocol::project_identity::decode_project_identity(&encoded)
                    .expect("a six-byte project identity always decodes"),
            );
        }
        validation
    }

    async fn clear_physical_project_name(&self, network: u8, address: u8) {
        if let Some(unit) = self
            .model
            .lock()
            .await
            .projects
            .get_mut(&self.project)
            .and_then(|project| project.networks.get_mut(&network))
            .and_then(|network| network.physical.get_mut(&address))
        {
            unit.fields.remove("ProjectName");
        }
    }

    async fn net_checkunit(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        if words.len() != 4 || self.addressed_network(words[2]).is_none() {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            return staged.handle(line);
        }
        let validation = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if validation.status >= 400 {
            return validation;
        }
        let target = self
            .addressed_network(words[2])
            .expect("validated network address");
        let route = match self.route_to_network(target).await {
            Ok(route) => route,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical network route unavailable: {error}"),
                )
            }
        };
        let (pci_generation, pci) = self.current_pci_epoch().await;
        let selected = if words[3] == "*" {
            let states = match if route.is_empty() {
                pci.install_mmi().await
            } else {
                pci.install_mmi_routed(&route).await
            } {
                Ok(states) => states,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical unit discovery failed: {error}"),
                    )
                }
            };
            states
                .iter()
                .enumerate()
                .filter_map(|(address, state)| (*state != 0).then_some(address as u8))
                .collect::<Vec<_>>()
        } else {
            words[3]
                .split(',')
                .map(|part| part.parse::<u8>().expect("model validated unit selection"))
                .collect::<Vec<_>>()
        };
        let mut lines = Vec::with_capacity(selected.len());
        for address in selected {
            let replies = match if route.is_empty() {
                pci.identify_all(address, 4).await
            } else {
                pci.identify_all_routed(&route, address, 4).await
            } {
                Ok(replies) => replies,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical unit check failed at address {address}: {error}"),
                    )
                }
            };
            let serials = match known_serials(&replies) {
                Ok(serials) => serials,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical unit check failed at address {address}: {error}"),
                    )
                }
            };
            let unknown = replies.len()
                - replies
                    .iter()
                    .filter(|reply| serial_number(reply).ok().flatten().is_some())
                    .count();
            let status = match (serials.len(), unknown) {
                (0, 0) => "No units detected",
                (1, 0) => "Single unit detected",
                (n, 0) if n > 1 => "Duplicate units detected",
                (0, 1) => "Single unit with error detected",
                _ => "One or more units with error detected",
            };
            lines.push(format!("120-{status} at address: {address}"));
        }
        let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
            return err(
                tag,
                408,
                "408 Physical unit check invalidated by PCI reconnect",
            );
        };
        let _ = self
            .events
            .send(format!("#e# net {target} checkunit {}", words[3]));
        ok(tag, lines, "200 ok")
    }

    async fn net_unravel(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let validation = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if validation.status >= 400 {
            return validation;
        }
        self.net_unravel_general(tag, words).await
    }

    /// Safe general direct or routed-network unravelling. The complete physical
    /// inventory and every destination are proved before the first write.
    /// Healthy singletons stay put; every unit at 255 and every duplicate
    /// beyond one deterministic keeper receives a unique empty destination.
    /// MATCHDB prefers a unique serial-matched database address, then uses the
    /// lowest free address. Selected-serial writes are exact-once and every
    /// move plus the final whole-network inventory is verified.
    async fn net_unravel_general(&self, tag: &str, words: &[&str]) -> Response {
        let Some(target) = self.addressed_network(words[2]) else {
            return err(tag, 404, "404 Network is not connected to this service");
        };
        let unit_form = words[1].eq_ignore_ascii_case("UNRAVELUNIT");
        let (selection, match_database) = if unit_form {
            let Some(units) = words.get(3) else {
                return err(tag, 400, "400 NET UNRAVELUNIT requires units");
            };
            let selection = units
                .split(',')
                .map(str::parse::<u8>)
                .collect::<Result<HashSet<_>, _>>();
            let Ok(selection) = selection else {
                return err(tag, 400, "400 Invalid unit selection");
            };
            let match_database = words
                .get(4)
                .is_some_and(|flag| flag.eq_ignore_ascii_case("MATCHDB"));
            (Some(selection), match_database)
        } else {
            let match_database = words
                .get(3)
                .is_some_and(|flag| flag.eq_ignore_ascii_case("MATCHDB"));
            (None, match_database)
        };
        // An incomplete move journal for this network means an earlier move
        // may have happened. Refuse before any PCI I/O; recovery is the
        // read-only CMQTT MOVE-JOURNAL VERIFY, never a replay.
        if let Some(refusal) = self.move_journal_refusal(target) {
            return err(tag, 409, &refusal);
        }

        // Resolve the complete source route before acquiring a PCI generation
        // or attempting discovery. `network_path` admits only an evidenced
        // one-to-six bridge topology and rejects incomplete or ambiguous data.
        let route = match self.route_to_network(target).await {
            Ok(route) => route,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical route unavailable: {error}"),
                )
            }
        };
        let direct = route.is_empty();
        let (database_units, interface_units) = {
            let model = self.model.lock().await;
            let project = &model.projects[&self.project];
            let units = project.networks[&target]
                .units
                .values()
                .cloned()
                .collect::<Vec<_>>();
            let interfaces = project.networks[&self.network]
                .units
                .values()
                .filter(|unit| {
                    let kind = unit.unit_type.to_ascii_uppercase();
                    kind.starts_with("PC_CNI") || kind.starts_with("PC_PCI")
                })
                .cloned()
                .collect::<Vec<_>>();
            (units, interfaces)
        };
        let (generation, pci) = self.current_pci_epoch().await;
        let local = match interface_units.as_slice() {
            [unit] => pci.set_local_unit_hint(unit.address).map(|()| unit.address),
            [] => pci.discover_local_unit().await,
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "configured network has multiple local-interface units",
            )),
        };
        let local = match local {
            Ok(address @ 0..=254) => address,
            Ok(_) => return err(tag, 409, "409 Local PCI cannot use address 255"),
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical interface discovery failed: {error}"),
                )
            }
        };
        let states = match install_mmi_for_route(&pci, &route).await {
            Ok(states) => states,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Initial unravel inventory failed: {error}"),
                )
            }
        };
        let before = match physical_serial_inventory(&pci, &states, &route).await {
            Ok(inventory) => inventory,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Initial unravel identity inventory failed: {error}"),
                )
            }
        };

        let mut selected = before
            .keys()
            .copied()
            .filter(|address| {
                selection
                    .as_ref()
                    .is_none_or(|selection| selection.contains(address))
            })
            .collect::<Vec<_>>();
        selected.sort_unstable();
        let local_serial = interface_units
            .iter()
            .find(|unit| unit.address == local)
            .and_then(|unit| parse_native_serial(&unit.serial).ok())
            .filter(|serial| serial.known)
            .map(|serial| serial.canonical);
        if direct
            && before.get(&local).is_some_and(|serials| serials.len() > 1)
            && local_serial
                .as_ref()
                .is_none_or(|serial| !before[&local].contains(serial))
        {
            return err(
                tag,
                409,
                "409 Duplicate local PCI address has no independently known local serial",
            );
        }

        let database = database_units
            .iter()
            .map(|unit| (unit.address, unit.serial.clone()))
            .collect::<Vec<_>>();
        let unravel = match unravel_plan::plan_unravel(&unravel_plan::UnravelInputs {
            before: &before,
            database: &database,
            selection: selection.as_ref(),
            match_database,
            local,
            direct,
            local_serial: local_serial.as_deref(),
        }) {
            Ok(unravel) => unravel,
            Err(refusal) => return err(tag, 409, &refusal),
        };
        let plan = &unravel.moves;

        if !plan.is_empty() {
            match pci.recall_parameter(local, 66, 1).await {
                Ok(options) if options == [5] => {}
                Ok(_) => {
                    return err(
                        tag,
                        409,
                        "409 Physical unravel requires local PCI parameter 66 to equal 05",
                    )
                }
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Local PCI option check failed: {error}"),
                    )
                }
            }
        }
        // Every destination is empty, except a database target whose single
        // planned occupant a preceding displacement move removes.
        for planned in plan {
            let (serial, destination) = (&planned.serial, planned.destination);
            match identify_all_for_route(&pci, &route, destination, 4).await {
                Ok(replies)
                    if match &planned.displaced {
                        None => replies.is_empty(),
                        Some(occupant) => {
                            replies.len() == 1
                                && serial_number(&replies[0]).ok().flatten().as_ref()
                                    == Some(occupant)
                        }
                    } => {}
                Ok(_) => {
                    return err(
                        tag,
                        409,
                        &format!("409 Destination {destination} for serial {serial} is occupied"),
                    )
                }
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Destination {destination} check failed: {error}"),
                    )
                }
            }
        }

        // Durable intent before the first address write. The record is
        // conservative from creation: a crash after this point may follow a
        // STORE, so a restart refuses new moves on this network.
        let mut journal = if plan.is_empty() {
            None
        } else {
            let planned_moves = plan
                .iter()
                .map(|planned| move_journal::PlannedMove {
                    source: planned.source,
                    serial: planned.serial.clone(),
                    destination: planned.destination,
                })
                .collect::<Vec<_>>();
            let mut expected_after = before.clone();
            for move_journal::PlannedMove {
                source,
                serial,
                destination,
            } in &planned_moves
            {
                if let Some(serials) = expected_after.get_mut(source) {
                    serials.retain(|candidate| candidate != serial);
                    if serials.is_empty() {
                        expected_after.remove(source);
                    }
                }
                expected_after.insert(*destination, vec![serial.clone()]);
            }
            match move_journal::ActiveMoveJournal::create(
                &self.move_journal_dir,
                move_journal::MovePlanIdentity {
                    operation: if unit_form {
                        "net_unravelunit"
                    } else {
                        "net_unravel"
                    },
                    command: words.join(" "),
                    project: &self.project,
                    network: target,
                    route: &route,
                    pci_generation: generation,
                    verification_scope: "full_inventory",
                    scope_addresses: Vec::new(),
                    moves: planned_moves,
                    before: before.clone(),
                    expected_after,
                },
            ) {
                Ok(journal) => Some(journal),
                Err(error) => return move_journal::journal_refused(tag, &error),
            }
        };
        // Every stop after journal creation leaves the record incomplete.
        let uncertain = |journal: &mut Option<move_journal::ActiveMoveJournal>,
                         response: Response| {
            if let Some(journal) = journal.as_mut() {
                journal.uncertain(&response.final_text);
            }
            response
        };

        let mut expected_states = states.clone();
        let mut expected = before.clone();
        let mut completed = 0usize;
        let mut move_events = Vec::new();
        let mut readdressed = Vec::new();
        for planned in plan {
            let (source, serial, destination) =
                (&planned.source, &planned.serial, &planned.destination);
            let source_state = expected_states[usize::from(*source)];
            // A displaced database target must be proved empty again before
            // its new unit is sent there; nothing already sent is repeated.
            if planned.displaced.is_some()
                && !identify_all_for_route(&pci, &route, *destination, 4)
                    .await
                    .is_ok_and(|replies| replies.is_empty())
            {
                return uncertain(
                    &mut journal,
                    err(
                        tag,
                        408,
                        &format!(
                            "408 Displaced destination {destination} was not proved empty after {completed} of {} verified movement(s)",
                            plan.len()
                        ),
                    ),
                );
            }
            let sent = if direct {
                pci.address_selected_serial(serial, *destination).await
            } else {
                pci.address_selected_serial_routed(&route, serial, *destination)
                    .await
            };
            if let Err(error) = sent {
                return uncertain(
                    &mut journal,
                    err(
                        tag,
                        408,
                        &format!(
                            "408 Unravel outcome uncertain after {completed} of {} verified movement(s): {error}",
                            plan.len()
                        ),
                    ),
                );
            }
            let verified = identify_all_for_route(&pci, &route, *destination, 4)
                .await
                .ok()
                .is_some_and(|replies| {
                    replies.len() == 1
                        && serial_number(&replies[0])
                            .ok()
                            .flatten()
                            .is_some_and(|observed| observed == *serial)
                });
            if !verified {
                return uncertain(
                    &mut journal,
                    err(
                        tag,
                        408,
                        &format!(
                            "408 Unravel verification failed after {completed} of {} verified movement(s)",
                            plan.len()
                        ),
                    ),
                );
            }
            completed += 1;
            if let Some(Err(error)) = journal
                .as_mut()
                .map(|journal| journal.confirm_move("moving"))
            {
                // The record still says incomplete; stop before another write.
                return err(
                    tag,
                    408,
                    &format!(
                        "408 Move journal update failed after {completed} of {} verified movement(s): {error}; no further address request sent",
                        plan.len()
                    ),
                );
            }
            let remaining = expected
                .get_mut(source)
                .expect("planned source is inventoried");
            remaining.retain(|candidate| candidate != serial);
            if remaining.is_empty() {
                expected.remove(source);
                expected_states[usize::from(*source)] = 0;
            }
            expected.insert(*destination, vec![serial.clone()]);
            expected_states[usize::from(*destination)] = source_state;
            readdressed.push((planned.group, format!(
                "120-Unravel: Readdressed unit with serial number {serial} from address {source} (0x{source:02X}) to address {destination} (0x{destination:02X})."
            )));
            move_events.push(format!(
                "#e# unit moved serial={serial} {source} {destination}"
            ));
        }

        let final_states = match install_mmi_for_route(&pci, &route).await {
            Ok(states) => states,
            Err(error) => {
                return uncertain(
                    &mut journal,
                    err(
                        tag,
                        408,
                        &format!(
                            "408 Final unravel inventory failed after {completed} move(s): {error}"
                        ),
                    ),
                )
            }
        };
        let final_inventory = match physical_serial_inventory(&pci, &final_states, &route).await {
            Ok(inventory) => inventory,
            Err(error) => {
                return uncertain(
                    &mut journal,
                    err(
                        tag,
                        408,
                        &format!(
                            "408 Final unravel identity inventory failed after {completed} move(s): {error}"
                        ),
                    ),
                )
            }
        };
        if final_states != expected_states || final_inventory != expected {
            return uncertain(
                &mut journal,
                err(
                    tag,
                    408,
                    "408 Final unravel inventory differs from the exact planned change",
                ),
            );
        }
        // The fresh whole-network inventory now proves the physical outcome.
        // Later option-check or cache-commit failures do not reopen it.
        if let Some(journal) = journal.as_mut() {
            if let Err(error) = journal.final_verified() {
                tracing::warn!(journal = %journal.id(), "move journal final update failed: {error}");
            }
        }
        let finish = |journal: &mut Option<move_journal::ActiveMoveJournal>, note: Option<&str>| {
            if let Some(journal) = journal.as_mut() {
                match journal.complete("final_inventory", note) {
                    Ok(()) => move_journal::prune_finished(&self.move_journal_dir, target),
                    Err(error) => tracing::warn!(
                        journal = %journal.id(),
                        "move journal completion update failed: {error}"
                    ),
                }
            }
        };
        if !plan.is_empty() {
            match pci.recall_parameter(local, 66, 1).await {
                Ok(options) if options == [5] => {}
                _ => {
                    let response = err(tag, 408, "408 Final local PCI option check failed");
                    finish(&mut journal, Some(&response.final_text));
                    return response;
                }
            }
        }

        let Some(_guard) = self.pci_commit_guard(generation, &pci).await else {
            let response = err(
                tag,
                408,
                &format!("408 Unravel invalidated by PCI reconnect after {completed} move(s)"),
            );
            finish(&mut journal, Some(&response.final_text));
            return response;
        };
        finish(&mut journal, None);
        if let Some(network) = self
            .model
            .lock()
            .await
            .projects
            .get_mut(&self.project)
            .and_then(|project| project.networks.get_mut(&target))
        {
            let previous = std::mem::take(&mut network.physical);
            network.physical = final_inventory
                .iter()
                .map(|(address, serials)| {
                    let mut unit = serials
                        .iter()
                        .find_map(|serial| {
                            database_units.iter().find(|unit| {
                                parse_native_serial(&unit.serial)
                                    .ok()
                                    .is_some_and(|parsed| {
                                        parsed.known && parsed.canonical == *serial
                                    })
                            })
                        })
                        .cloned()
                        .or_else(|| previous.get(address).cloned())
                        .unwrap_or_else(|| Unit::blank(*address, ""));
                    unit.address = *address;
                    if serials.len() == 1 {
                        unit.serial = serials[0].clone();
                        unit.serial_alternates.clear();
                    } else {
                        unit.serial.clear();
                        unit.serial_alternates = serials.clone();
                    }
                    (*address, unit)
                })
                .collect();
            network.state = NetworkState::Ok;
        }
        for event in move_events {
            let _ = self.events.send(event);
        }
        let _ = self.events.send(format!("#e# net {target} unravel ok"));
        // Native progress order: unit and address counts over every present
        // address, then per scanned address its moves and any kept unit.
        let mut progress = vec![
            "120-completed MMI 1 of 1.".to_string(),
            format!("120-Unravel: Unit count: {}", before.len()),
            format!(
                "120-Unravel: Units at: {}",
                before
                    .keys()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ];
        for (index, group) in selected.iter().enumerate() {
            progress.push(format!(
                "120-Unravel: Scanning unit {} of {} at address {group} (0x{group:02X}).",
                index + 1,
                before.len(),
            ));
            progress.extend(
                readdressed
                    .iter()
                    .filter(|(moved_group, _)| moved_group == group)
                    .map(|(_, line)| line.clone()),
            );
            if let Some((_, serial)) = unravel.kept.iter().find(|(kept, _)| kept == group) {
                progress.push(format!(
                    "120-Unravel: Unit at address {group} (0x{group:02X}) with serial number {serial} left in place."
                ));
            }
        }
        progress.push("120-completed MMI 1 of 1.".to_string());
        progress.push("120-Unravel: Complete.".to_string());
        ok(tag, progress, "200 OK.")
    }

    async fn readdress_unit(&self, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        if words.len() != 4 || !words[2].eq_ignore_ascii_case("Address") {
            return err(
                tag,
                400,
                "400 SET requires a source path and Address destination",
            );
        }
        let Some((project, network, source)) = Server::split_unit(words[1]) else {
            return err(tag, 400, "400 Invalid source path");
        };
        if project != self.project {
            return err(tag, 404, "404 Network is not connected to this service");
        }
        let Ok(destination) = words[3].parse::<u8>() else {
            return err(tag, 400, "400 Invalid destination address");
        };
        if source == 0 || !(1..=254).contains(&destination) || source == destination {
            return err(tag, 400, "400 Invalid destination address");
        }
        if let Some(refusal) = self.move_journal_refusal(network) {
            return err(tag, 409, &refusal);
        }

        // Resolve every bridge before the first read. An absent, ambiguous or
        // over-depth topology therefore cannot lead to a protected write on a
        // guessed network.
        let route = match self.route_to_network(network).await {
            Ok(route) => route,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical network route unavailable: {error}"),
                )
            }
        };
        let (generation, pci) = self.current_pci_epoch().await;
        let source_replies = match if route.is_empty() {
            pci.identify_all(source, 4).await
        } else {
            pci.identify_all_routed(&route, source, 4).await
        } {
            Ok(replies) => replies,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Source address check failed: {error}"),
                )
            }
        };
        match source_replies.len() {
            0 => return err(tag, 401, "401 Unit not found"),
            1 => {}
            _ => return err(tag, 409, "409 Source address contains multiple units"),
        }
        let destination_replies = match if route.is_empty() {
            pci.identify_all(destination, 4).await
        } else {
            pci.identify_all_routed(&route, destination, 4).await
        } {
            Ok(replies) => replies,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Destination address check failed: {error}"),
                )
            }
        };
        if !destination_replies.is_empty() {
            return err(tag, 409, "409 Destination occupied");
        }
        // Durable intent before the unlock/STORE exchange. Address-scoped
        // recovery observes only the source and destination.
        let serial = serial_number(&source_replies[0])
            .ok()
            .flatten()
            .unwrap_or_else(|| move_journal::UNKNOWN_SERIAL.to_string());
        let mut journal = match move_journal::ActiveMoveJournal::create(
            &self.move_journal_dir,
            move_journal::MovePlanIdentity {
                operation: "set_address",
                command: words.join(" "),
                project: &self.project,
                network,
                route: &route,
                pci_generation: generation,
                verification_scope: "addresses",
                scope_addresses: vec![source, destination],
                moves: vec![move_journal::PlannedMove {
                    source,
                    serial: serial.clone(),
                    destination,
                }],
                before: BTreeMap::from([(source, vec![serial.clone()])]),
                expected_after: BTreeMap::from([(destination, vec![serial])]),
            },
        ) {
            Ok(journal) => journal,
            Err(error) => return move_journal::journal_refused(tag, &error),
        };
        let result = if route.is_empty() {
            pci.readdress_unit(source, destination).await
        } else {
            pci.readdress_unit_routed(&route, source, destination).await
        };
        if let Err(error) = result {
            let code = if error.to_string().contains("unit rejected") {
                409
            } else {
                408
            };
            let response = err(tag, code, &format!("{code} Readdress failed: {error}"));
            journal.uncertain(&response.final_text);
            return response;
        }
        // The unit's address-store ACK is this command's physical receipt.
        let completion = journal
            .confirm_move("store_confirmed")
            .and_then(|()| journal.complete("unit_store_ack", None));
        match completion {
            Ok(()) => move_journal::prune_finished(&self.move_journal_dir, network),
            Err(error) => {
                tracing::warn!(journal = %journal.id(), "move journal completion update failed: {error}")
            }
        }

        let Some(_commit_guard) = self.pci_commit_guard(generation, &pci).await else {
            return err(tag, 408, "408 Readdress invalidated by PCI reconnect");
        };
        let destination_path = format!("//{project}/{network}/p/{destination}");
        let mut model = self.model.lock().await;
        if let Some(physical) = model
            .projects
            .get_mut(&project)
            .and_then(|project| project.networks.get_mut(&network))
            .map(|network| &mut network.physical)
        {
            if let Some(mut unit) = physical.remove(&source) {
                unit.address = destination;
                physical.insert(destination, unit);
            }
        }
        drop(model);
        let _ = self
            .events
            .send(format!("#e# unit moved {source} {destination}"));
        ok(tag, vec![], &format!("200 OK: {destination_path}"))
    }

    async fn set_network_state(&self, network_address: u8, state: NetworkState) {
        let changed = {
            let mut model = self.model.lock().await;
            model
                .projects
                .get_mut(&self.project)
                .and_then(|project| project.networks.get_mut(&network_address))
                .and_then(|network| {
                    if network.state == state {
                        None
                    } else {
                        let previous = network.state;
                        network.state = state;
                        Some((previous, network.oid.clone()))
                    }
                })
        };
        if let Some((previous, oid)) = changed {
            let path = format!("//{}/{}", self.project, network_address);
            let oid = (!oid.is_empty()).then_some(oid.as_str());
            self.publish_config_state(&path, oid, network_state_label(state));
            let interface_changed = matches!(
                (previous, state),
                (NetworkState::Closed, _)
                    | (_, NetworkState::Closed)
                    | (NetworkState::Open, NetworkState::Ok)
                    | (NetworkState::Ok, NetworkState::Open)
            );
            if interface_changed {
                self.publish_config_interface_state(&path, oid, network_state_label(state));
            }
        }
    }

    async fn measurement(&self, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        let Some(target) = words.get(2) else {
            return err(tag, 400, "400 Syntax Error: Missing parameter : <channel>");
        };
        let (network, device, channel) = match self.parse_measurement_address(tag, target) {
            Ok(address) => address,
            Err(response) => return response,
        };
        // Native C-Gate resolves (and therefore creates) the dynamic
        // device/channel object before parsing DATA's scalar arguments.
        if network == self.network {
            self.measurement_state
                .lock()
                .await
                .entry((device, channel))
                .or_insert(None);
        }
        let Some(value) = words.get(3) else {
            return err(tag, 400, "400 Syntax Error: Missing parameter : <value>");
        };
        let Some(multiplier) = words.get(4) else {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <multiplier>",
            );
        };
        let Some(units) = words.get(5) else {
            return err(tag, 400, "400 Syntax Error: Missing parameter : <units>");
        };
        if words.len() > 6 {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }
        let value = match parse_measurement_integer(
            tag,
            value,
            "value",
            i32::from(i16::MIN),
            i32::from(i16::MAX),
        ) {
            Ok(value) => value as i16,
            Err(response) => return response,
        };
        let multiplier = match parse_measurement_integer(
            tag,
            multiplier,
            "multiplier",
            i8::MIN.into(),
            i8::MAX.into(),
        ) {
            Ok(value) => value as i8,
            Err(response) => return response,
        };
        let units = match parse_measurement_integer(tag, units, "units", 0, u8::MAX.into()) {
            Ok(value) => value as u8,
            Err(response) => return response,
        };
        self.send_application_to_network(
            network,
            tag,
            Sal::MeasurementData(MeasurementData {
                device,
                channel,
                value,
                multiplier,
                units,
            }),
            (
                ok(tag, vec![], "200 OK."),
                err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ),
            ),
            "Measurement data delivery",
            false,
        )
        .await
    }

    fn parse_measurement_address(&self, tag: &str, target: &str) -> Result<(u8, u8, u8), Response> {
        let parts: Vec<_> = target
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let (project, network, application, device, channel) = match parts.as_slice() {
            [network, application, device, channel] => (
                self.project.as_str(),
                *network,
                *application,
                *device,
                *channel,
            ),
            [project, network, application, device, channel] => {
                (*project, *network, *application, *device, *channel)
            }
            _ => {
                return Err(err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ));
            }
        };
        let Some(network) = network.parse::<u8>().ok() else {
            return Err(err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} (Network not found)"),
            ));
        };
        if project != self.project {
            return Err(err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} (Network not found)"),
            ));
        }
        if parse_application(application) != Some(228) {
            return Err(err(
                tag,
                401,
                &format!(
                    "401 Bad object or device ID: {target} (Address not supported by application)"
                ),
            ));
        }
        let device = device
            .parse::<i32>()
            .ok()
            .and_then(|value| u8::try_from(value).ok());
        let Some(device) = device else {
            return Err(err(
                tag,
                401,
                &format!(
                    "401 Bad object or device ID: {target} (Invalid temperature group address)"
                ),
            ));
        };
        let channel = channel
            .parse::<i32>()
            .ok()
            .and_then(|value| u8::try_from(value).ok());
        let Some(channel) = channel else {
            return Err(err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} (channel value out of range)"),
            ));
        };
        Ok((network, device, channel))
    }

    async fn aircon(&self, tag: &str, words: &[&str], sub: &str) -> Response {
        let parameters: &[&str] = match sub {
            "REFRESH" | "SET_WARD_OFF" | "SET_WARD_ON" => &["application", "ward"],
            "SET_ZONE_HVAC_MODE" | "SET_ZONE_HUMIDITY_MODE" => &[
                "application",
                "ward",
                "zone-list",
                "mode",
                "rawlevel",
                "setbackenabled",
                "guardenabled",
                "useauxlevel",
                "type",
                "level",
                "auxlevel",
            ],
            "SET_HVAC_UPPER_GUARD_LIMIT"
            | "SET_HVAC_LOWER_GUARD_LIMIT"
            | "SET_HVAC_SETBACK_LIMIT"
            | "SET_HUMIDITY_UPPER_GUARD_LIMIT"
            | "SET_HUMIDITY_LOWER_GUARD_LIMIT"
            | "SET_HUMIDITY_SETBACK_LIMIT" => &[
                "application",
                "ward",
                "zone-list",
                "limit",
                "mode",
                "rawlevel",
            ],
            _ => return err(tag, 400, "400 Syntax Error."),
        };
        let supplied = words.len().saturating_sub(2);
        if supplied < parameters.len() {
            return err(
                tag,
                400,
                &format!(
                    "400 Syntax Error: Missing parameter : <{}>",
                    parameters[supplied]
                ),
            );
        }
        if supplied > parameters.len() {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }

        let target = words[2];
        let Some((network, application)) = self.addressed_application(target) else {
            return err(tag, 404, "404 Network is not connected to this service");
        };
        if application != 172 {
            return err(
                tag,
                402,
                &format!("402 Operation not supported by: {target}"),
            );
        }
        let ward = match parse_aircon_ward(tag, target, words[3]) {
            Ok(value) => value,
            Err(response) => return response,
        };

        let command = match sub {
            "REFRESH" => AirconCommand::Refresh { ward },
            "SET_WARD_OFF" => AirconCommand::WardOff { ward },
            "SET_WARD_ON" => AirconCommand::WardOn { ward },
            "SET_ZONE_HVAC_MODE" | "SET_ZONE_HUMIDITY_MODE" => {
                let zones = match parse_aircon_zones(tag, target, words[4]) {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let mode = match parse_aircon_integer(tag, words[5], "mode", None) {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let humidity = sub == "SET_ZONE_HUMIDITY_MODE";
                let maximum = if humidity { 3 } else { 4 };
                if !(0..=maximum).contains(&mode) {
                    let family = if humidity { "Humidity" } else { "HVAC" };
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Operation failed: {target} ({family} Plant Mode is out of range: {mode})"
                        ),
                    );
                }
                let raw_level = match parse_aircon_boolean(tag, words[6], "rawlevel") {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let setback_enabled = match parse_aircon_boolean(tag, words[7], "setbackenabled") {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let guard_enabled = match parse_aircon_boolean(tag, words[8], "guardenabled") {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let use_aux_level = match parse_aircon_boolean(tag, words[9], "useauxlevel") {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let plant_type = match parse_aircon_integer(tag, words[10], "type", None) {
                    Ok(value) if value >= 0 => value.min(i32::from(u8::MAX)) as u8,
                    Ok(value) => {
                        let family = if humidity { "Humidity" } else { "HVAC" };
                        return err(
                            tag,
                            408,
                            &format!(
                                "408 Operation failed: {target} ({family} Plant Type is out of range: {value})"
                            ),
                        );
                    }
                    Err(response) => return response,
                };
                let level = match parse_aircon_integer(tag, words[11], "level", Some((0, 65535))) {
                    Ok(value) => value as u16,
                    Err(response) => return response,
                };
                let aux_level =
                    match parse_aircon_integer(tag, words[12], "auxlevel", Some((0, 255))) {
                        Ok(value) => value as u8,
                        Err(response) => return response,
                    };
                if humidity {
                    AirconCommand::ZoneHumidityMode {
                        ward,
                        zones,
                        mode: mode as u8,
                        raw_level,
                        setback_enabled,
                        guard_enabled,
                        use_aux_level,
                        plant_type,
                        level,
                        aux_level,
                    }
                } else {
                    AirconCommand::ZoneHvacMode {
                        ward,
                        zones,
                        mode: mode as u8,
                        raw_level,
                        setback_enabled,
                        guard_enabled,
                        use_aux_level,
                        plant_type,
                        level,
                        aux_level,
                    }
                }
            }
            _ => {
                let zones = match parse_aircon_zones(tag, target, words[4]) {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let limit = match parse_aircon_integer(tag, words[5], "limit", Some((0, 65535))) {
                    Ok(value) => value as u16,
                    Err(response) => return response,
                };
                let mode = match parse_aircon_integer(tag, words[6], "mode", Some((0, 7))) {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                let humidity = sub.starts_with("SET_HUMIDITY_");
                let maximum = if humidity { 3 } else { 4 };
                if mode > maximum {
                    let family = if humidity { "Humidity" } else { "HVAC" };
                    return err(
                        tag,
                        408,
                        &format!(
                            "408 Operation failed: {target} ({family} Plant Mode is out of range: {mode})"
                        ),
                    );
                }
                let raw_level = match parse_aircon_boolean(tag, words[7], "rawlevel") {
                    Ok(value) => value,
                    Err(response) => return response,
                };
                match sub {
                    "SET_HVAC_UPPER_GUARD_LIMIT" => AirconCommand::HvacUpperGuardLimit {
                        ward,
                        zones,
                        limit,
                        mode: mode as u8,
                        raw_level,
                    },
                    "SET_HVAC_LOWER_GUARD_LIMIT" => AirconCommand::HvacLowerGuardLimit {
                        ward,
                        zones,
                        limit,
                        mode: mode as u8,
                        raw_level,
                    },
                    "SET_HVAC_SETBACK_LIMIT" => AirconCommand::HvacSetbackLimit {
                        ward,
                        zones,
                        limit,
                        mode: mode as u8,
                        raw_level,
                    },
                    "SET_HUMIDITY_UPPER_GUARD_LIMIT" => AirconCommand::HumidityUpperGuardLimit {
                        ward,
                        zones,
                        limit,
                        mode: mode as u8,
                        raw_level,
                    },
                    "SET_HUMIDITY_LOWER_GUARD_LIMIT" => AirconCommand::HumidityLowerGuardLimit {
                        ward,
                        zones,
                        limit,
                        mode: mode as u8,
                        raw_level,
                    },
                    "SET_HUMIDITY_SETBACK_LIMIT" => AirconCommand::HumiditySetbackLimit {
                        ward,
                        zones,
                        limit,
                        mode: mode as u8,
                        raw_level,
                    },
                    _ => unreachable!(),
                }
            }
        };

        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::Aircon(command),
            (
                ok(tag, vec![], "200 OK."),
                err(tag, 404, "404 Network is not connected to this service"),
            ),
            "Air-Conditioning delivery",
            false,
        )
        .await
    }

    async fn audio(&self, tag: &str, words: &[&str], sub: &str) -> Response {
        if words.len() < 3 {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <application>",
            );
        }
        let target = words[2];
        let Some((network, application)) = self.addressed_application(target) else {
            let reason = if target.starts_with("//") && target != "?" {
                "Object not found"
            } else {
                "Network not found"
            };
            return err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} ({reason})"),
            );
        };
        if application != 205 {
            return err(
                tag,
                402,
                &format!("402 Operation not supported by: {target}"),
            );
        }
        let z_form = words
            .get(3)
            .is_some_and(|value| value.eq_ignore_ascii_case("Z"));
        let expected = match sub {
            "CURRENT_FEED" | "SET_FEED" => {
                if z_form {
                    6
                } else {
                    7
                }
            }
            "DYNAMIC_1"
            | "DYNAMIC_2"
            | "NEXT_FEED"
            | "NEXT_LANGUAGE"
            | "PREVIOUS_FEED"
            | "REQUEST_CURRENT_FEED"
            | "ZONE_DESCRIPTOR_REQUEST"
            | "ZONE_FEED_LABEL_REQUEST" => 5,
            "HIGH_PRIORITY" => 6,
            "MUTE" => 6,
            "OFF" | "ON" | "TERMINATERAMP" | "OUTPUT_ERROR_CODE" => {
                if z_form && sub != "OUTPUT_ERROR_CODE" {
                    5
                } else {
                    6
                }
            }
            "OUTPUT_COMMON_CONTROL" | "OUTPUT_DEVICE_STATUS_REQUEST" => {
                if words.len() == 3 {
                    3
                } else {
                    4
                }
            }
            "RAMP" => {
                if z_form {
                    7
                } else {
                    8
                }
            }
            _ => return err(tag, 400, "400 Syntax Error."),
        };
        if words.len() < expected {
            // Native C-Gate validates a supplied multiplexer before reporting a
            // later missing argument (captured as `AUDIO ON 254/205 X 0`).
            // Keep this deliberately limited to the evidenced prefix rather
            // than guessing validation precedence for other partial forms.
            if words.len() > 3
                && !z_form
                && !matches!(
                    sub,
                    "OUTPUT_COMMON_CONTROL" | "OUTPUT_DEVICE_STATUS_REQUEST"
                )
            {
                if let Err(response) =
                    parse_audio_bounded(tag, words[3], "multiplexer", 0, 2, target)
                {
                    return response;
                }
            }
            return err(
                tag,
                400,
                &format!(
                    "400 Syntax Error: Missing parameter : <{}>",
                    audio_missing_parameter(sub, words)
                ),
            );
        }
        if words.len() > expected {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }
        if sub == "OUTPUT_ERROR_CODE" && z_form {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }

        let coded = matches!(
            sub,
            "CURRENT_FEED"
                | "OFF"
                | "ON"
                | "OUTPUT_ERROR_CODE"
                | "RAMP"
                | "SET_FEED"
                | "TERMINATERAMP"
        );
        let address = if matches!(
            sub,
            "HIGH_PRIORITY" | "OUTPUT_COMMON_CONTROL" | "OUTPUT_DEVICE_STATUS_REQUEST"
        ) {
            None
        } else {
            let code_parameter = match sub {
                "CURRENT_FEED" | "SET_FEED" => "feed",
                "OUTPUT_ERROR_CODE" => "error code",
                _ => "function code",
            };
            match parse_audio_address(tag, words, coded, code_parameter) {
                Ok(address) => Some(address),
                Err(response) => return response,
            }
        };
        let value_index =
            |zone_index: usize, z_index: usize| if z_form { z_index } else { zone_index };
        let mut native_warning = None;
        let command = match sub {
            "CURRENT_FEED" => AudioCommand::CurrentFeed {
                address: address.unwrap(),
                gain: match parse_audio_bounded(tag, words[value_index(6, 5)], "gain", 0, 4, target)
                {
                    Ok(value) => value,
                    Err(response) => return response,
                },
            },
            "DYNAMIC_1" => AudioCommand::Dynamic1 {
                address: address.unwrap(),
            },
            "DYNAMIC_2" => AudioCommand::Dynamic2 {
                address: address.unwrap(),
            },
            "HIGH_PRIORITY" => AudioCommand::HighPriority {
                multiplexer: match parse_audio_bounded(tag, words[3], "multiplexer", 0, 2, target) {
                    Ok(value) => value,
                    Err(response) => return response,
                },
                level: match parse_audio_bounded(tag, words[4], "level", 0, 255, target) {
                    Ok(value) => value,
                    Err(response) => return response,
                },
                feed: match parse_audio_bounded(tag, words[5], "feed", 0, 7, target) {
                    Ok(value) => value,
                    Err(response) => return response,
                },
            },
            "MUTE" => {
                let mode = match parse_audio_integer(tag, words[5], "mode") {
                    Ok(value) if (0..=7).contains(&value) || value == 255 => value as u8,
                    Ok(value @ 8..=254) => {
                        native_warning = Some(
                            "400-Syntax Error: Integer parameter is out of range : <mode>"
                                .to_string(),
                        );
                        value as u8
                    }
                    Ok(_) => {
                        return err(
                            tag,
                            400,
                            "400 Syntax Error: Integer parameter is out of range : <mode>",
                        )
                    }
                    Err(response) => return response,
                };
                AudioCommand::Mute {
                    address: address.unwrap(),
                    mode,
                }
            }
            "NEXT_FEED" => AudioCommand::NextFeed {
                address: address.unwrap(),
            },
            "NEXT_LANGUAGE" => AudioCommand::NextLanguage {
                address: address.unwrap(),
            },
            "OFF" => AudioCommand::Off {
                address: address.unwrap(),
            },
            "ON" => AudioCommand::On {
                address: address.unwrap(),
            },
            "OUTPUT_COMMON_CONTROL" => AudioCommand::OutputCommonControl {
                control: match parse_audio_sentinel(tag, words.get(3).copied(), "control code") {
                    Ok(value) => value,
                    Err(response) => return response,
                },
            },
            "OUTPUT_DEVICE_STATUS_REQUEST" => AudioCommand::OutputDeviceStatusRequest {
                parameter: match parse_audio_sentinel(tag, words.get(3).copied(), "parameter") {
                    Ok(value) => value,
                    Err(response) => return response,
                },
            },
            "OUTPUT_ERROR_CODE" => AudioCommand::OutputErrorCode {
                address: address.unwrap(),
            },
            "PREVIOUS_FEED" => AudioCommand::PreviousFeed {
                address: address.unwrap(),
            },
            "RAMP" => AudioCommand::Ramp {
                address: address.unwrap(),
                level: match parse_audio_bounded(
                    tag,
                    words[value_index(6, 5)],
                    "level",
                    0,
                    255,
                    target,
                ) {
                    Ok(value) => value,
                    Err(response) => return response,
                },
                rate: match parse_audio_bounded(
                    tag,
                    words[value_index(7, 6)],
                    "rate",
                    0,
                    15,
                    target,
                ) {
                    Ok(value) => value,
                    Err(response) => return response,
                },
            },
            "REQUEST_CURRENT_FEED" => AudioCommand::RequestCurrentFeed {
                address: address.unwrap(),
            },
            "SET_FEED" => AudioCommand::SetFeed {
                address: address.unwrap(),
                option: match parse_audio_bounded(
                    tag,
                    words[value_index(6, 5)],
                    "option",
                    0,
                    1,
                    target,
                ) {
                    Ok(value) => value,
                    Err(response) => return response,
                },
            },
            "TERMINATERAMP" => AudioCommand::TerminateRamp {
                address: address.unwrap(),
            },
            "ZONE_DESCRIPTOR_REQUEST" => AudioCommand::ZoneDescriptorRequest {
                address: address.unwrap(),
            },
            "ZONE_FEED_LABEL_REQUEST" => AudioCommand::ZoneFeedLabelRequest {
                address: address.unwrap(),
            },
            _ => unreachable!(),
        };
        let _commands = self.commands.lock().await;
        let response = if let Some(warning) = native_warning {
            Response {
                tag: tag.to_string(),
                lines: vec![warning],
                final_text: "200 OK.".to_string(),
                status: 200,
            }
        } else {
            ok(tag, vec![], "200 OK.")
        };
        self.send_application_to_network(
            network,
            tag,
            Sal::AudioCommand(command),
            (
                response,
                err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ),
            ),
            "Audio delivery",
            false,
        )
        .await
    }

    async fn mediatransport(&self, tag: &str, words: &[&str], sub: &str) -> Response {
        let parameters: &[&str] = match sub {
            "STOP" | "PLAY" | "STATUS_REQUEST" => &["application", "media-link-group"],
            "PAUSE" | "SHUFFLE" | "REPEAT" | "NEXT_CATEGORY" | "NEXT_SELECTION" | "NEXT_TRACK"
            | "FORWARD" | "REWIND" | "SOURCE_POWER" => {
                &["application", "media-link-group", "operation"]
            }
            "SET_CATEGORY" => &["application", "media-link-group", "category"],
            "SET_SELECTION" => &["application", "media-link-group", "selection"],
            "SET_TRACK" => &["application", "media-link-group", "track"],
            "TOTAL_TRACKS" => &["application", "media-link-group", "tracks"],
            "ENUMERATE" => &["application", "media-link-group", "type", "start"],
            "ENUMERATION_SIZE" => &["application", "media-link-group", "type", "start", "size"],
            "TRACK_NAME" | "SELECTION_NAME" | "CATEGORY_NAME" => &[
                "application",
                "media-link-group",
                "which-name-identification",
                "total-packets",
                "packet-index",
            ],
            _ => return err(tag, 400, "400 Syntax Error."),
        };
        let supplied = words.len().saturating_sub(2);
        let name_command = matches!(sub, "TRACK_NAME" | "SELECTION_NAME" | "CATEGORY_NAME");
        if supplied == 0 {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <application>",
            );
        }

        let target = words[2];
        let (network, _) = match self.mediatransport_application(tag, target) {
            Ok(address) => address,
            Err(response) => return response,
        };
        if supplied < parameters.len() {
            return err(
                tag,
                400,
                &format!(
                    "400 Syntax Error: Missing parameter : <{}>",
                    parameters[supplied]
                ),
            );
        }
        if !name_command && supplied > parameters.len() {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }
        let group = match parse_media_ranged(tag, words[3], "media-link-group", 0, 255) {
            Ok(value) => value as u8,
            Err(response) => return response,
        };

        let command = match sub {
            "STOP" => MediaTransportMessage::Stop { group },
            "PLAY" => MediaTransportMessage::Play { group },
            "STATUS_REQUEST" => MediaTransportMessage::StatusRequest { group },
            "PAUSE" | "SHUFFLE" => {
                let operation = match parse_media_integer(tag, words[4], "operation") {
                    Ok(value) if matches!(value, 0 | 255) => value as u8,
                    Ok(value) => return media_reserved(tag, "operation", value),
                    Err(response) => return response,
                };
                if sub == "PAUSE" {
                    MediaTransportMessage::Pause { group, operation }
                } else {
                    MediaTransportMessage::Shuffle { group, operation }
                }
            }
            "FORWARD" | "REWIND" => {
                let operation = match parse_media_integer(tag, words[4], "operation") {
                    Ok(value) if matches!(value, 0 | 2 | 4 | 6 | 8 | 10 | 12) => value as u8,
                    Ok(value) => return media_reserved(tag, "operation", value),
                    Err(response) => return response,
                };
                if sub == "FORWARD" {
                    MediaTransportMessage::Forward { group, operation }
                } else {
                    MediaTransportMessage::Rewind { group, operation }
                }
            }
            "REPEAT" | "NEXT_CATEGORY" | "NEXT_SELECTION" | "NEXT_TRACK" | "SOURCE_POWER" => {
                let operation = match parse_media_ranged(tag, words[4], "operation", 0, 255) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                match sub {
                    "REPEAT" => MediaTransportMessage::Repeat { group, operation },
                    "NEXT_CATEGORY" => MediaTransportMessage::NextCategory { group, operation },
                    "NEXT_SELECTION" => MediaTransportMessage::NextSelection { group, operation },
                    "NEXT_TRACK" => MediaTransportMessage::NextTrack { group, operation },
                    "SOURCE_POWER" => MediaTransportMessage::SourcePower { group, operation },
                    _ => unreachable!(),
                }
            }
            "SET_CATEGORY" => {
                let category = match parse_media_ranged(tag, words[4], "category", 0, 127) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                MediaTransportMessage::SetCategory { group, category }
            }
            "SET_SELECTION" => {
                let selection = match parse_media_ranged(tag, words[4], "selection", 0, 32767) {
                    Ok(value) => value as u16,
                    Err(response) => return response,
                };
                MediaTransportMessage::SetSelection { group, selection }
            }
            "SET_TRACK" | "TOTAL_TRACKS" => {
                let parameter = if sub == "SET_TRACK" {
                    "track"
                } else {
                    "tracks"
                };
                let value = match parse_media_ranged(tag, words[4], parameter, 0, i32::MAX) {
                    Ok(value) => value as u32,
                    Err(response) => return response,
                };
                if sub == "SET_TRACK" {
                    MediaTransportMessage::SetTrack {
                        group,
                        track: value,
                    }
                } else {
                    MediaTransportMessage::TotalTracks {
                        group,
                        tracks: value,
                    }
                }
            }
            "ENUMERATE" | "ENUMERATION_SIZE" => {
                let enumeration_type = match parse_media_ranged(tag, words[4], "type", 0, 2) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                let start = match parse_media_ranged(tag, words[5], "start", 0, 255) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                if sub == "ENUMERATE" {
                    MediaTransportMessage::Enumerate {
                        group,
                        enumeration_type,
                        start,
                    }
                } else {
                    let size = match parse_media_ranged(tag, words[6], "size", 0, 15) {
                        Ok(value) => value as u8,
                        Err(response) => return response,
                    };
                    MediaTransportMessage::EnumerationSize {
                        group,
                        enumeration_type,
                        start,
                        size,
                    }
                }
            }
            "TRACK_NAME" | "SELECTION_NAME" | "CATEGORY_NAME" => {
                let wni = match parse_media_integer(tag, words[4], "which-name-identification") {
                    Ok(value) if matches!(value, 0 | 1 | 2 | 5 | 6 | 7) => value as u8,
                    Ok(value) => return media_reserved(tag, "which-name-identification", value),
                    Err(response) => return response,
                };
                let total = match parse_media_ranged(tag, words[5], "total-packets", 0, 3) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                let index = match parse_media_ranged(tag, words[6], "packet-index", 0, 3) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                let text = media_text(&words[7..]);
                if text.len() > 11 {
                    return err(
                        tag,
                        400,
                        "400 Syntax Error: Text too long. A maximum of 11 bytes is supported.",
                    );
                }
                // Native C-Gate 3.4 passes signed Java UTF-8 bytes through an
                // integer hex helper; every non-ASCII byte consequently
                // becomes FF. Preserve that captured compatibility quirk at
                // the command boundary while the protocol model stays raw.
                let text = text
                    .as_bytes()
                    .iter()
                    .map(|byte| if *byte >= 0x80 { 0xff } else { *byte })
                    .collect();
                match sub {
                    "TRACK_NAME" => MediaTransportMessage::TrackName {
                        group,
                        wni,
                        total,
                        index,
                        text,
                    },
                    "SELECTION_NAME" => MediaTransportMessage::SelectionName {
                        group,
                        wni,
                        total,
                        index,
                        text,
                    },
                    "CATEGORY_NAME" => MediaTransportMessage::CategoryName {
                        group,
                        wni,
                        total,
                        index,
                        text,
                    },
                    _ => unreachable!(),
                }
            }
            _ => unreachable!(),
        };

        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::MediaTransport(command),
            (
                ok(tag, vec![], "200 OK."),
                err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ),
            ),
            "Media Transport delivery",
            true,
        )
        .await
    }

    async fn security(&self, tag: &str, words: &[&str], sub: &str) -> Response {
        let parameters: &[&str] = match sub {
            "RAISE_ALARM" => &["application"],
            "DISPLAY_MESSAGE" => &["application"],
            "ARM" => &["application", "arm-mode"],
            "TAMPER" => &["application", "tamper-mode"],
            "EMULATE_KEYPAD" => &["application", "key"],
            "STATUS_REQUEST" => &["application", "status-number"],
            "REQUEST_ZONE_NAME" => &["application", "zone"],
            _ => return err(tag, 400, "400 Syntax Error."),
        };
        let supplied = words.len().saturating_sub(2);
        let display_message = sub == "DISPLAY_MESSAGE";
        let maximum = parameters.len() + usize::from(display_message);
        if supplied < parameters.len() {
            return err(
                tag,
                400,
                &format!(
                    "400 Syntax Error: Missing parameter : <{}>",
                    parameters[supplied]
                ),
            );
        }
        if supplied > maximum {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }
        let target = words[2];
        let Some((network, application)) = self.addressed_application(target) else {
            return err(tag, 404, "404 Network is not connected to this service");
        };
        if application != 208 {
            return err(
                tag,
                402,
                &format!("402 Operation not supported by: {target}"),
            );
        }
        let command = match sub {
            "STATUS_REQUEST" => {
                let report = match parse_security_integer(tag, words[3], "status-number") {
                    Ok(1) => 1,
                    Ok(2) => 2,
                    Ok(_) => {
                        return err(
                            tag,
                            408,
                            &format!("408 Operation failed: {target} (bad status number)"),
                        )
                    }
                    Err(response) => return response,
                };
                SecurityCommand::StatusRequest { report }
            }
            "ARM" => {
                let mode = match words[3].to_ascii_lowercase().as_str() {
                    "away" => SecurityArmMode::Away,
                    "night" => SecurityArmMode::Night,
                    "day" => SecurityArmMode::Day,
                    "vacation" => SecurityArmMode::Vacation,
                    "highest" => SecurityArmMode::Highest,
                    _ => {
                        return err(
                            tag,
                            405,
                            &format!("405 Parameter out of range: {target} (bad arm mode)"),
                        )
                    }
                };
                SecurityCommand::Arm { mode }
            }
            "TAMPER" => {
                let raised = match words[3].to_ascii_lowercase().as_str() {
                    "raise" => true,
                    "drop" => false,
                    _ => {
                        return err(
                            tag,
                            405,
                            &format!("405 Parameter out of range: {target} (bad tamper mode)"),
                        )
                    }
                };
                SecurityCommand::Tamper { raised }
            }
            "RAISE_ALARM" => SecurityCommand::RaiseAlarm,
            "EMULATE_KEYPAD" => {
                let key = match parse_security_integer(tag, words[3], "key") {
                    Ok(value) if (0..=255).contains(&value) => value as u8,
                    Ok(_) => u8::MAX,
                    Err(response) => return response,
                };
                SecurityCommand::EmulateKeypad { key }
            }
            "DISPLAY_MESSAGE" => {
                let message = if words.len() == 3 {
                    Vec::new()
                } else {
                    match parse_security_message(words[3]) {
                        Ok(message) => message,
                        Err(message) => {
                            return err(
                                tag,
                                405,
                                &format!("405 Parameter out of range: {target} ({message})"),
                            )
                        }
                    }
                };
                if message.len() > 17 {
                    return err(
                        tag,
                        405,
                        &format!("405 Parameter out of range: {target} (Message too long)"),
                    );
                }
                SecurityCommand::DisplayMessage { message }
            }
            "REQUEST_ZONE_NAME" => {
                let zone = match parse_security_integer(tag, words[3], "zone") {
                    Ok(value) if (1..=127).contains(&value) => value as u8,
                    Ok(_) => {
                        return err(
                            tag,
                            405,
                            &format!("405 Parameter out of range: {target} (Invalid Zone)"),
                        )
                    }
                    Err(response) => return response,
                };
                SecurityCommand::RequestZoneName { zone }
            }
            _ => unreachable!(),
        };
        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::SecurityCommand(command),
            (
                ok(tag, vec![], "200 OK."),
                err(tag, 404, "404 Network is not connected to this service"),
            ),
            "Security delivery",
            false,
        )
        .await
    }

    /// Native role probes resolve five absent application targets before the
    /// later Program gate. Only the probed, complete forms are admitted here;
    /// an existing target still requires Program before any PCI I/O.
    async fn telephony_missing_target_before_access(
        &self,
        client: &ClientState,
        tag: &str,
        words: &[&str],
        sub: &str,
    ) -> Option<Response> {
        let complete = match sub {
            "CLEAR_DIVERSION" => words.len() == 3,
            "DIVERT" | "ISOLATE_SECONDARY_OUTLET" => words.len() == 4,
            "RECALL_LAST_NUMBER_REQUEST" => {
                words.len() == 4 && matches!(words[3].to_ascii_lowercase().as_str(), "in" | "out")
            }
            "REJECT_INCOMING_CALL" => words.len() == 3,
            _ => false,
        };
        if !complete {
            return None;
        }
        let target = words[2];
        let parts = target
            .trim_start_matches('/')
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        let (project, network, application) = match parts.as_slice() {
            [network, application] => (self.project.as_str(), *network, *application),
            [project, network, application] => (*project, *network, *application),
            _ => return None,
        };
        let network = network.parse::<u8>().ok()?;
        let application = parse_application(application)?;
        if application != 224 {
            return None;
        }
        let model = self.model.lock().await;
        if model
            .projects
            .get(project)
            .is_some_and(|project| project.networks.contains_key(&network))
        {
            return None;
        }
        let reason = if project == self.project
            && client.current.as_deref() == Some(self.project.as_str())
        {
            "Network not found"
        } else {
            "Object not found"
        };
        Some(err(
            tag,
            401,
            &format!("401 Bad object or device ID: {target} ({reason})"),
        ))
    }

    async fn telephony(&self, tag: &str, words: &[&str], sub: &str) -> Response {
        let Some(target) = words.get(2).copied() else {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <application>",
            );
        };
        let Some((network, application)) = self.addressed_application(target) else {
            let reason = if target.starts_with("//") && target != "?" {
                "Object not found"
            } else {
                "Network not found"
            };
            return err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} ({reason})"),
            );
        };
        let parameter = match sub {
            "DIVERT" => Some("number"),
            "ISOLATE_SECONDARY_OUTLET" => Some("mode"),
            "RECALL_LAST_NUMBER_REQUEST" => Some("direction"),
            "CLEAR_DIVERSION" | "REJECT_INCOMING_CALL" => None,
            _ => return err(tag, 400, "400 Syntax Error."),
        };
        let expected = 3 + usize::from(parameter.is_some());
        if words.len() < expected {
            return err(
                tag,
                400,
                &format!(
                    "400 Syntax Error: Missing parameter : <{}>",
                    parameter.expect("only commands with a tail can be short")
                ),
            );
        }
        if words.len() > expected {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }
        let command = match sub {
            "CLEAR_DIVERSION" => TelephonyCommand::ClearDiversion,
            "REJECT_INCOMING_CALL" => TelephonyCommand::RejectIncomingCall,
            "ISOLATE_SECONDARY_OUTLET" => {
                let isolated = match words[3].to_ascii_lowercase().as_str() {
                    "normal" => false,
                    "isolate" => true,
                    _ => return err(tag, 400, "400 Syntax Error: unknown <mode>"),
                };
                TelephonyCommand::IsolateSecondaryOutlet { isolated }
            }
            "RECALL_LAST_NUMBER_REQUEST" => {
                let direction = match words[3].to_ascii_lowercase().as_str() {
                    "out" => TelephonyDirection::Out,
                    "in" => TelephonyDirection::In,
                    _ => return err(tag, 400, "400 Syntax Error: unknown <direction>"),
                };
                TelephonyCommand::RecallLastNumberRequest { direction }
            }
            "DIVERT" => {
                let number = words[3];
                // Native argAsString counts Java UTF-16 code units. Its
                // subsequent byte encoder maps every signed UTF-8 byte to FF,
                // clips at sixteen bytes, but still declares the character
                // count in the SAL prefix. Retain that captured malformed
                // non-ASCII behavior for exact wire compatibility.
                let declared_length = number.encode_utf16().count();
                if declared_length > 16 {
                    return err(
                        tag,
                        400,
                        "400 Syntax Error: String parameter is too long : <number>",
                    );
                }
                let number = number
                    .as_bytes()
                    .iter()
                    .take(16)
                    .map(|byte| if *byte >= 0x80 { 0xff } else { *byte })
                    .collect();
                TelephonyCommand::Divert {
                    number,
                    declared_length: declared_length as u8,
                }
            }
            _ => unreachable!(),
        };
        if application != 224 {
            return err(
                tag,
                402,
                &format!("402 Operation not supported by: {target}"),
            );
        }
        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::TelephonyCommand(command),
            (
                ok(tag, vec![], "200 OK."),
                err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ),
            ),
            "Telephony delivery",
            false,
        )
        .await
    }

    async fn identify(&self, tag: &str, words: &[&str], sub: &str) -> Response {
        let Some(target) = words.get(2).copied() else {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <object-id>",
            );
        };
        let Some((network, application, group)) = self.group_path(target) else {
            return err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} (Network not found)"),
            );
        };
        let canonical = format!("//{}/{network}/{application}/{group}", self.project);
        if application != APP_IDENTIFY {
            // Native 3.4 reports 200 without emitting a packet when a generic
            // application dynamically accepts this lighting-shaped method.
            // Refuse that false physical success; only application 251 has an
            // evidenced Identify transport.
            return err(
                tag,
                402,
                &format!("402 Operation not supported by: {target}"),
            );
        }
        let command = match sub {
            "ON" | "OFF" | "TERMINATERAMP" => {
                if words.len() > 4
                    || words
                        .get(3)
                        .is_some_and(|force| !force.eq_ignore_ascii_case("FORCE"))
                {
                    return err(tag, 400, "400 Syntax Error: Invalid parameter : [force]");
                }
                match sub {
                    "ON" => IdentifyCommand::On { group },
                    "OFF" => IdentifyCommand::Off { group },
                    "TERMINATERAMP" => IdentifyCommand::TerminateRamp { group },
                    _ => unreachable!(),
                }
            }
            "RAMP" => {
                let Some(level) = words.get(3) else {
                    return err(tag, 400, "400 Syntax Error: Missing parameter : <level>");
                };
                let Some(level) = parse_identify_level(level) else {
                    return err(
                        tag,
                        405,
                        &format!("405 Parameter out of range: {canonical} (Bad parameter to Ramp)"),
                    );
                };
                let mut duration = 0;
                match words.get(4) {
                    None => {}
                    Some(force) if force.eq_ignore_ascii_case("FORCE") => {}
                    Some(value) => {
                        let Some(parsed) = parse_identify_duration(value) else {
                            return err(
                                tag,
                                405,
                                &format!(
                                    "405 Parameter out of range: {canonical} (Bad parameter to Ramp)"
                                ),
                            );
                        };
                        duration = parsed;
                        if words
                            .get(5)
                            .is_some_and(|force| !force.eq_ignore_ascii_case("FORCE"))
                        {
                            return err(tag, 400, "400 Syntax Error: Invalid parameter : [force]");
                        }
                    }
                }
                if words.len() > 6
                    || (words
                        .get(4)
                        .is_some_and(|force| force.eq_ignore_ascii_case("FORCE"))
                        && words.len() > 5)
                {
                    return err(tag, 400, "400 Syntax Error: Invalid parameter : [force]");
                }
                IdentifyCommand::Ramp {
                    group,
                    duration,
                    level,
                }
            }
            _ => return err(tag, 400, "400 Syntax Error."),
        };
        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::Identify(command),
            (
                ok(tag, vec![], &format!("200 OK: {canonical}")),
                err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ),
            ),
            "Identify delivery",
            true,
        )
        .await
    }

    async fn shortmessage(&self, tag: &str, body: &str, words: &[&str], sub: &str) -> Response {
        let Some(target) = words.get(2).copied() else {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <application>",
            );
        };
        let Some((network, application)) = self.addressed_application(target) else {
            return err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} (Network not found)"),
            );
        };
        if application != APP_SHORT_MESSAGE {
            return err(
                tag,
                402,
                &format!("402 Operation not supported by: {target}"),
            );
        }
        let command = match sub {
            "REFRESH" => {
                let Some(info_type) = words.get(3) else {
                    return err(
                        tag,
                        400,
                        "400 Syntax Error: Missing parameter : <info-type>",
                    );
                };
                if words.len() > 4 {
                    return err(tag, 400, "400 Syntax Error: Too many parameters");
                }
                let info_type = match parse_application_integer(tag, info_type, "info-type", 0, 63)
                {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                ShortMessageCommand::Refresh { info_type }
            }
            "SEND" => {
                let parameters = [
                    "application",
                    "total",
                    "sequence",
                    "info-type",
                    "number",
                    "symbol",
                    "text",
                ];
                let supplied = words.len().saturating_sub(2);
                if supplied < parameters.len() {
                    return err(
                        tag,
                        400,
                        &format!(
                            "400 Syntax Error: Missing parameter : <{}>",
                            parameters[supplied]
                        ),
                    );
                }
                let total = match parse_application_integer(tag, words[3], "total", 0, 7) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                let index = match parse_application_integer(tag, words[4], "sequence", 0, 7) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                let info_type = match parse_application_integer(tag, words[5], "info-type", 0, 63) {
                    Ok(value) => value as u8,
                    Err(response) => return response,
                };
                let number = if words[6] == "-" {
                    None
                } else {
                    match parse_application_integer(tag, words[6], "number", 0, 65535) {
                        Ok(value) => Some(value as u16),
                        Err(response) => return response,
                    }
                };
                let symbol = if words[7] == "-" {
                    None
                } else {
                    match parse_application_integer(tag, words[7], "symbol", 0, 255) {
                        Ok(value) => Some(value as u8),
                        Err(response) => return response,
                    }
                };
                let text = config_remaining_value(body, 8);
                if text.len() > 14 {
                    return err(
                        tag,
                        400,
                        "400 Syntax Error: Text too long. A maximum of 14 bytes is supported.",
                    );
                }
                ShortMessageCommand::Send {
                    total,
                    index,
                    info_type,
                    number,
                    symbol,
                    text: text.into_bytes(),
                }
            }
            _ => return err(tag, 400, "400 Syntax Error."),
        };
        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::ShortMessageCommand(command),
            (
                ok(tag, vec![], "200 OK."),
                err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ),
            ),
            "Short Message delivery",
            true,
        )
        .await
    }

    async fn ereport(&self, tag: &str, words: &[&str]) -> Response {
        let Some(target) = words.get(2).copied() else {
            return err(
                tag,
                400,
                "400 Syntax Error: Missing parameter : <application>",
            );
        };
        let Some((network, application)) = self.addressed_application(target) else {
            return err(
                tag,
                401,
                &format!("401 Bad object or device ID: {target} (Network not found)"),
            );
        };
        if application != APP_ERROR_REPORTING {
            return err(
                tag,
                402,
                &format!("402 Operation not supported by: {target}"),
            );
        }
        let parameters = [
            "application",
            "type-id",
            "category-id",
            "most-recent",
            "acknowledged",
            "most-severe",
            "severity-id",
            "unit-id",
        ];
        let supplied = words.len().saturating_sub(2);
        if supplied < parameters.len() {
            return err(
                tag,
                400,
                &format!(
                    "400 Syntax Error: Missing parameter : <{}>",
                    parameters[supplied]
                ),
            );
        }
        if words.len() > 12 {
            return err(tag, 400, "400 Syntax Error: Too many parameters");
        }
        let message_type = match words[3].to_ascii_uppercase().as_str() {
            "RECENT" => 5,
            "ERROR_REPORT" | "SEVERE" => 21,
            "ACK" => 37,
            "CLEAR" => 53,
            _ => match parse_application_integer(tag, words[3], "type-id", 0, 255) {
                Ok(value) => value as u8,
                Err(response) => return response,
            },
        };
        let category = match parse_application_integer(tag, words[4], "category-id", 0, 1023) {
            Ok(value) => value as u16,
            Err(response) => return response,
        };
        let most_recent = match parse_application_boolean(tag, words[5], "most-recent") {
            Ok(value) => value,
            Err(response) => return response,
        };
        let acknowledged = match parse_application_boolean(tag, words[6], "acknowledged") {
            Ok(value) => value,
            Err(response) => return response,
        };
        let most_severe = match parse_application_boolean(tag, words[7], "most-severe") {
            Ok(value) => value,
            Err(response) => return response,
        };
        let severity = match parse_application_integer(tag, words[8], "severity-id", 0, 7) {
            Ok(value) => value as u8,
            Err(response) => return response,
        };
        let unit = match parse_application_integer(tag, words[9], "unit-id", 0, 255) {
            Ok(value) => value as u8,
            Err(response) => return response,
        };
        let data1 = match words.get(10) {
            None => 255,
            Some(value) => match parse_application_integer(tag, value, "data-byte-1", 0, 255) {
                Ok(value) => value as u8,
                Err(response) => return response,
            },
        };
        let data2 = match words.get(11) {
            None => 255,
            Some(value) => match parse_application_integer(tag, value, "data-byte-2", 0, 255) {
                Ok(value) => value as u8,
                Err(response) => return response,
            },
        };
        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::ErrorReport(ErrorReportMessage {
                message_type,
                category,
                most_recent,
                acknowledged,
                most_severe,
                severity,
                unit,
                data1,
                data2,
            }),
            (
                ok(tag, vec![], "200 OK."),
                err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Network not found)"),
                ),
            ),
            "Error Reporting delivery",
            true,
        )
        .await
    }

    async fn access_control(&self, tag: &str, words: &[&str], sub: &str) -> Response {
        if words.len() != 5 {
            return err(
                tag,
                400,
                "400 Syntax Error: ACCESSCONTROL CLOSE|LOCK <application> <zone> <point>",
            );
        }
        let Some((network, application)) = self.addressed_application(words[2]) else {
            return err(tag, 401, "401 Access Control application not found");
        };
        if application != 213 {
            return err(tag, 402, "402 Object is not an Access Control application");
        }
        let zone = match parse_application_integer(tag, words[3], "zone", 0, 255) {
            Ok(value) => value as u8,
            Err(response) => return response,
        };
        let point = match parse_application_integer(tag, words[4], "point", 0, 255) {
            Ok(value) => value as u8,
            Err(response) => return response,
        };
        let message = if sub == "CLOSE" {
            AccessControlMessage::Close { zone, point }
        } else {
            AccessControlMessage::Lock { zone, point }
        };
        let _commands = self.commands.lock().await;
        self.send_application_to_network(
            network,
            tag,
            Sal::AccessControl(message),
            (
                ok(tag, vec![], "200 OK."),
                err(tag, 401, "401 Access Control application not found"),
            ),
            "Access Control delivery",
            true,
        )
        .await
    }

    async fn trigger(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let response = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if response.status >= 400 {
            return response;
        }
        let Some(address) = words.get(2) else {
            return err(tag, 400, "400 Invalid Trigger Control address");
        };
        let Some((network, application, group)) = self.addressed_group(address) else {
            return err(tag, 404, "404 Network is not connected to this service");
        };
        if application != 202 {
            return err(tag, 400, "400 Trigger Control application must be 202");
        }
        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical application route unavailable: {error}"),
                    )
                }
            }
        };
        let (sal, selector) = if words[1].eq_ignore_ascii_case("EVENT") {
            let selector = words[3].parse::<u8>().expect("model validated selector");
            (
                Sal::TriggerEvent {
                    group_address: group,
                    action_selector: selector,
                },
                Some(selector),
            )
        } else {
            (
                Sal::TriggerIndicatorKill {
                    group_address: group,
                },
                None,
            )
        };
        let (pci_generation, pci) = self.current_pci_epoch().await;
        let delivered = if route.is_empty() {
            pci.send_confirmed(&Packet::PointToMultipoint {
                meta: Meta::new(true, 0),
                application,
                sals: vec![sal],
            })
            .await
        } else {
            pci.send_routed_application_confirmed_once(&route, sal)
                .await
        };
        match delivered {
            Ok(()) => {
                let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                    return err(
                        tag,
                        408,
                        "408 Trigger delivery invalidated by PCI reconnect",
                    );
                };
                if let Some(selector) = selector {
                    if let Some(network) = self
                        .model
                        .lock()
                        .await
                        .projects
                        .get_mut(&self.project)
                        .and_then(|p| p.networks.get_mut(&network))
                    {
                        network.levels.insert((202, group), selector);
                    }
                    let _ = self.events.send(format!(
                        "#e# trigger {address} event action={selector} sourceUnit=0"
                    ));
                } else {
                    let _ = self.events.send(format!(
                        "#e# trigger {address} indicatorkill action=-1 sourceUnit=0"
                    ));
                }
                response
            }
            Err(error) => err(tag, 502, &format!("502 Trigger delivery failed: {error}")),
        }
    }

    async fn label(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
        upper: &[String],
    ) -> Response {
        use std::sync::atomic::{AtomicU8, Ordering};
        static UNICODE_SEQUENCE: AtomicU8 = AtomicU8::new(0);

        let _commands = self.commands.lock().await;
        let response = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if response.status >= 400 {
            return response;
        }
        if words.len() < 8 {
            return err(
                tag,
                400,
                "400 Label command requires application, language, group, action, variant and mode",
            );
        }
        let Some((network, application)) = self.addressed_application(words[2]) else {
            return err(tag, 404, "404 Label application is not on this network");
        };
        let expected = match upper[0].as_str() {
            "LIGHTING" if (48..=95).contains(&application) => true,
            "TRIGGER" if application == 202 => true,
            "ENABLE" if application == 203 => true,
            _ => false,
        };
        if !expected {
            return err(tag, 400, "400 Label family does not match the application");
        }
        if upper[0] == "ENABLE" && upper[1] == "UNICODELABEL" {
            return err(tag, 400, "400 ENABLE has no UNICODELABEL command");
        }
        let (Ok(language), Ok(group)) = (words[3].parse::<u8>(), words[4].parse::<u8>()) else {
            return err(tag, 400, "400 Invalid label language or group");
        };
        let action_selector = if words[5] == "-" {
            None
        } else {
            let Ok(action) = words[5].parse::<u8>() else {
                return err(tag, 400, "400 Invalid label action selector");
            };
            Some(action)
        };
        let Some(variant_text) = words[6]
            .strip_prefix('F')
            .or_else(|| words[6].strip_prefix('f'))
        else {
            return err(tag, 400, "400 Label variant must be F0..F3");
        };
        let Ok(variant) = variant_text.parse::<u8>() else {
            return err(tag, 400, "400 Label variant must be F0..F3");
        };
        if variant > 3 {
            return err(tag, 400, "400 Label variant must be F0..F3");
        }
        let decode_hex = |value: &str| {
            hex::decode(value).map_err(|_| "Label data must be contiguous hexadecimal bytes")
        };
        let encoded = if upper[1] == "UNICODELABEL" {
            if upper[7] != "RAW" || words.len() > 9 {
                return err(
                    tag,
                    400,
                    "400 UNICODELABEL requires RAW and optional hex data",
                );
            }
            let data = match words.get(8).map(|value| decode_hex(value)) {
                Some(Ok(data)) => data,
                Some(Err(error)) => return err(tag, 400, &format!("400 {error}")),
                None => Vec::new(),
            };
            let sequence = UNICODE_SEQUENCE.fetch_add(1, Ordering::Relaxed) & 15;
            match label::encode_unicode(
                application,
                group,
                language,
                &data,
                action_selector,
                variant,
                sequence,
            ) {
                Ok(encoded) => encoded,
                Err(error) => return err(tag, 400, &format!("400 {error}")),
            }
        } else {
            match upper[7].as_str() {
                "ICON" if words.len() == 9 => {
                    let Ok(icon) = words[8].parse::<u16>() else {
                        return err(tag, 400, "400 Invalid label icon selector");
                    };
                    let [high, low] = icon.to_be_bytes();
                    match label::encode_standard(
                        application,
                        group,
                        language,
                        2,
                        &[1, high, low],
                        action_selector,
                        variant,
                    ) {
                        Ok(payload) => vec![payload],
                        Err(error) => return err(tag, 400, &format!("400 {error}")),
                    }
                }
                "DYNAMIC" if words.len() == 13 => {
                    let (Ok(icon), Ok(width), Ok(height), Ok(vertical_offset)) = (
                        words[8].parse::<u16>(),
                        words[9].parse::<u8>(),
                        words[10].parse::<u8>(),
                        words[11].parse::<u8>(),
                    ) else {
                        return err(tag, 400, "400 Invalid dynamic icon metadata");
                    };
                    let data = match decode_hex(words[12]) {
                        Ok(data) => data,
                        Err(error) => return err(tag, 400, &format!("400 {error}")),
                    };
                    match label::encode_dynamic_icon(
                        application,
                        group,
                        language,
                        icon,
                        width,
                        height,
                        vertical_offset,
                        &data,
                        action_selector,
                        variant,
                    ) {
                        Ok(encoded) => encoded,
                        Err(error) => return err(tag, 400, &format!("400 {error}")),
                    }
                }
                "SET_LANGUAGE" if words.len() == 8 => {
                    match label::encode_standard(
                        application,
                        group,
                        language,
                        6,
                        &[],
                        action_selector,
                        variant,
                    ) {
                        Ok(payload) => vec![payload],
                        Err(error) => return err(tag, 400, &format!("400 {error}")),
                    }
                }
                _ if words.len() <= 9 => {
                    let Ok(options) = words[7].parse::<u8>() else {
                        return err(tag, 400, "400 Invalid label mode");
                    };
                    let data = match words.get(8).map(|value| decode_hex(value)) {
                        Some(Ok(data)) => data,
                        Some(Err(error)) => return err(tag, 400, &format!("400 {error}")),
                        None => Vec::new(),
                    };
                    match label::encode_standard(
                        application,
                        group,
                        language,
                        options,
                        &data,
                        action_selector,
                        variant,
                    ) {
                        Ok(payload) => vec![payload],
                        Err(error) => return err(tag, 400, &format!("400 {error}")),
                    }
                }
                _ => return err(tag, 400, "400 Invalid label command"),
            }
        };

        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical application route unavailable: {error}"),
                    )
                }
            }
        };
        let (pci_generation, pci) = self.current_pci_epoch().await;
        for payload in encoded {
            let sal = Sal::DynamicLabel {
                application,
                payload: payload.clone(),
            };
            let delivered = if route.is_empty() {
                pci.send_confirmed(&Packet::PointToMultipoint {
                    meta: Meta::new(true, 0),
                    application,
                    sals: vec![sal],
                })
                .await
            } else {
                pci.send_routed_application_confirmed_once(&route, sal)
                    .await
            };
            if let Err(error) = delivered {
                return err(tag, 502, &format!("502 Label delivery failed: {error}"));
            }
            let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                return err(tag, 408, "408 Label delivery invalidated by PCI reconnect");
            };
            // CMQTT LABELS is explicitly scoped to the configured direct
            // network.  A routed send is real delivery, but retaining it in
            // that cache would misattribute the target network.
            if route.is_empty() {
                self.record_label("sent-confirmed", None, application, &payload)
                    .await;
            }
        }
        response
    }

    async fn clear_edlt_labels(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let response = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if response.status >= 400 {
            return response;
        }
        let Some((project, network, unit)) = words
            .get(2)
            .and_then(|address| Server::split_unit(address))
            .filter(|(project, _network, unit)| {
                *project == self.project && (1..=254).contains(unit)
            })
        else {
            return err(tag, 404, "404 eDLT is not in this project");
        };
        let identity = self
            .model
            .lock()
            .await
            .projects
            .get(&project)
            .and_then(|project| project.networks.get(&network))
            .and_then(|network| network.units.get(&unit))
            .map(|record| (record.unit_type.clone(), record.field("FirmwareVersion")));
        let Some((unit_type, firmware)) = identity else {
            return err(tag, 401, "401 Unit not found");
        };
        if let Some(reason) = edlt_control_refusal(&unit_type, &firmware) {
            return err(
                tag,
                402,
                &format!("402 Target is not a supported eDLT: {reason}"),
            );
        }

        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(tag, 408, &format!("408 eDLT route unavailable: {error}"))
                }
            }
        };

        let (pci_generation, pci) = self.current_pci_epoch().await;
        let cleared = if route.is_empty() {
            pci.clear_edlt_dynamic_labels(unit).await
        } else {
            pci.clear_edlt_dynamic_labels_routed(&route, unit).await
        };
        match cleared {
            Ok(()) => {
                let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                    return err(
                        tag,
                        408,
                        "408 eDLT label clear invalidated by PCI reconnect",
                    );
                };
                // The clear operation is unit-specific while observed SAL is
                // network-wide. Discard the cache rather than return entries
                // that may now be stale for the requested display.
                if route.is_empty() {
                    self.observed_labels.lock().await.observations.clear();
                }
                let _ = self.events.send(format!("#e# labels cleared {}", words[2]));
                response
            }
            Err(error) => err(tag, 502, &format!("502 eDLT label clear failed: {error}")),
        }
    }

    /// Native `LABEL CLEAR <application> <unit-id> [<key-number>]`.
    ///
    /// This is the standard point-to-point label-cache command, distinct
    /// from both an empty dynamic-label SAL and the OEM eDLT `CLEAREDLT`
    /// operation. Native accepts units 0..255 and keys 1..8. Completion is
    /// based only on the correlated PCI confirmation; there is no unit ACK
    /// or device readback, so a successful response does not prove that the
    /// target erased or persisted anything.
    async fn clear_dynamic_label_cache(&self, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        if !matches!(words.len(), 4 | 5) {
            return err(
                tag,
                400,
                "400 LABEL CLEAR requires an application, unit-id and optional key-number",
            );
        }
        let Some((network, application)) = self.addressed_application(words[2]) else {
            return err(tag, 404, "404 Label application is not in this project");
        };
        if !((48..=95).contains(&application) || matches!(application, 202 | 203)) {
            return err(tag, 402, "402 Application does not support labels");
        }
        let Ok(unit) = words[3].parse::<u8>() else {
            return err(tag, 400, "400 Invalid label unit-id");
        };
        let key = match words.get(4) {
            Some(word) => match word.parse::<u8>() {
                Ok(key @ 1..=8) => Some(key),
                _ => return err(tag, 400, "400 Label key-number must be in 1..8"),
            },
            None => None,
        };

        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(tag, 408, &format!("408 Label route unavailable: {error}"))
                }
            }
        };

        let (pci_generation, pci) = self.current_pci_epoch().await;
        let cleared = if route.is_empty() {
            pci.clear_dynamic_label_cache(unit, key).await
        } else {
            pci.clear_dynamic_label_cache_routed(&route, unit, key)
                .await
        };
        match cleared {
            Ok(()) => {
                let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                    return err(
                        tag,
                        408,
                        "408 Label cache clear invalidated by PCI reconnect",
                    );
                };
                // Observed dynamic-label traffic is network-wide and cannot
                // be attributed to a recipient. Any accepted cache clear can
                // therefore make every retained observation stale.
                if route.is_empty() {
                    self.observed_labels.lock().await.observations.clear();
                }
                ok(tag, vec![], "200 OK")
            }
            Err(error) => err(
                tag,
                408,
                &format!("408 {} (command failed: {error})", words[2]),
            ),
        }
    }

    async fn label_kfi(&self, tag: &str, words: &[&str], upper: &[String]) -> Response {
        let _commands = self.commands.lock().await;
        let set = upper.get(1).is_some_and(|sub| sub == "KFISET");
        let expected_words = if set { 12 } else { 4 };
        if words.len() != expected_words {
            let syntax = if set {
                "400 LABEL KFISET requires an application, unit-id and eight KFI values"
            } else {
                "400 LABEL KFIGET requires an application and unit-id"
            };
            return err(tag, 400, syntax);
        }
        let Some((network, application)) = self.addressed_application(words[2]) else {
            return err(tag, 404, "404 Label application is not in this project");
        };
        // Native kz uses the requested application only to resolve an object
        // and require `LabelSupportingApplication`. It passes the transport,
        // base network and unit to kv/kw; the application ID never enters the
        // KFI transaction, whose selector write is deliberately fixed at
        // `00 82 00 1C`. Mirror that class gate with the native label-capable
        // application families rather than rewriting 0x1C from this path.
        if !((48..=95).contains(&application) || matches!(application, 202 | 203)) {
            return err(tag, 402, "402 Application does not support labels");
        }
        let Ok(unit) = words[3].parse::<u8>() else {
            return err(tag, 400, "400 Invalid KFI unit-id");
        };
        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => return err(tag, 408, &format!("408 KFI route unavailable: {error}")),
            }
        };
        let (pci_generation, pci) = self.current_pci_epoch().await;
        if set {
            let mut values = [0u8; cbus_protocol::kfi::COUNT];
            for (value, word) in values.iter_mut().zip(&words[4..]) {
                let Ok(parsed) = word.parse::<u8>() else {
                    return err(tag, 400, "400 KFI values must be in 0..15");
                };
                if parsed > 15 {
                    return err(tag, 400, "400 KFI values must be in 0..15");
                }
                *value = parsed;
            }
            let stored = if route.is_empty() {
                pci.set_key_function_indicators(unit, values).await
            } else {
                pci.set_key_function_indicators_routed(&route, unit, values)
                    .await
            };
            return match stored {
                Ok(()) => {
                    let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await
                    else {
                        return err(tag, 408, "408 KFI write invalidated by PCI reconnect");
                    };
                    ok(tag, vec![], "200 OK")
                }
                Err(error) => err(
                    tag,
                    408,
                    &format!("408 {} (command failed: {error})", words[2]),
                ),
            };
        }

        let replies = if route.is_empty() {
            pci.get_key_function_indicators(unit).await
        } else {
            pci.get_key_function_indicators_routed(&route, unit).await
        };
        let replies = match replies {
            Ok(replies) => {
                let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                    return err(tag, 408, "408 KFI read invalidated by PCI reconnect");
                };
                Ok(replies)
            }
            Err(error) => Err(error),
        };
        match replies {
            Ok(replies) if replies.is_empty() => err(tag, 524, "524 No response."),
            Ok(replies) if replies.len() > 1 => err(tag, 524, "524 Too many responses."),
            Ok(replies) => {
                let values = replies[0];
                let mut rows = values
                    .iter()
                    .enumerate()
                    .map(|(index, value)| format!("kfi{}={value}", index + 1))
                    .collect::<Vec<_>>();
                let final_row = rows.pop().expect("KFI reply always has eight values");
                Response {
                    tag: tag.to_string(),
                    lines: rows.into_iter().map(|row| format!("300-{row}")).collect(),
                    final_text: format!("300 {final_row}"),
                    status: 300,
                }
            }
            Err(error) => err(
                tag,
                408,
                &format!("408 {} (command failed: {error})", words[2]),
            ),
        }
    }

    async fn enable(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let response = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(line)
        };
        if response.status >= 400 {
            return response;
        }
        let Some(address) = words.get(2) else {
            return err(tag, 400, "400 Invalid Enable Control address");
        };
        let Some((network, application, variable)) = self.addressed_group(address) else {
            return err(tag, 404, "404 Network is not connected to this service");
        };
        if application != 203 {
            return err(tag, 400, "400 Enable Control application must be 203");
        }
        if words[1].eq_ignore_ascii_case("REMOVE") {
            // C-Gate's REMOVE deletes only the optional saved-state record;
            // the live observed cache remains untouched.
            let mut model = self.model.lock().await;
            if remove_enable_state(&mut model, &self.project, network, variable) {
                if let Err(error) = Database::from_server(&model).save(&self.state_path) {
                    tracing::error!("C-Gate enable state removal commit failed: {error}");
                }
            }
            return response;
        }
        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical application route unavailable: {error}"),
                    )
                }
            }
        };
        let value = words[3].parse::<u8>().expect("model validated value");
        let (pci_generation, pci) = self.current_pci_epoch().await;
        let sal = Sal::EnableSetNetworkVariable { variable, value };
        let delivered = if route.is_empty() {
            pci.send_confirmed(&Packet::PointToMultipoint {
                meta: Meta::new(true, 0),
                application,
                sals: vec![sal],
            })
            .await
        } else {
            pci.send_routed_application_confirmed_once(&route, sal)
                .await
        };
        match delivered {
            Ok(()) => {
                let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                    return err(tag, 408, "408 Enable delivery invalidated by PCI reconnect");
                };
                let mut model = self.model.lock().await;
                if let Some(network_state) = model
                    .projects
                    .get_mut(&self.project)
                    .and_then(|p| p.networks.get_mut(&network))
                {
                    network_state.levels.insert((203, variable), value);
                }
                if persist_enable_state(&mut model, &self.project, network, variable, value) {
                    if let Err(error) = Database::from_server(&model).save(&self.state_path) {
                        tracing::error!("C-Gate enable state commit failed: {error}");
                    }
                }
                drop(model);
                let _ = self.events.send(format!(
                    "#e# enable {address} set value={value} sourceUnit=0"
                ));
                response
            }
            Err(error) => err(tag, 502, &format!("502 Enable delivery failed: {error}")),
        }
    }

    async fn clock(&self, client: &ClientState, line: &str, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        let target = words.get(2).copied().unwrap_or("");
        let Some((network, application)) = self.addressed_application(target) else {
            return err(tag, 404, "404 Clock application is not on this network");
        };
        if application != 223 {
            return err(tag, 404, "404 Clock application is not on this network");
        }
        if words[1].eq_ignore_ascii_case("REQUEST_REFRESH") {
            let response = {
                let mut staged = self.model.lock().await.clone();
                staged.current = client
                    .current
                    .clone()
                    .or_else(|| Some(self.project.clone()));
                staged.handle(line)
            };
            if response.status >= 400 {
                return response;
            }
            return if network == self.network {
                self.send_application(tag, Sal::ClockRequest, response, "Clock request")
                    .await
            } else {
                self.send_application_to_network(
                    network,
                    tag,
                    Sal::ClockRequest,
                    (
                        response,
                        err(tag, 404, "404 Clock application is not on this network"),
                    ),
                    "Clock request",
                    false,
                )
                .await
            };
        }
        if words.len() == 3 {
            let mut model = self.model.lock().await;
            model.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            return model.handle(line);
        }
        if words.len() != 4 {
            let mut staged = self.model.lock().await.clone();
            return staged.handle(line);
        }
        let now = Local::now();
        let resolved = if words[3].eq_ignore_ascii_case("SYSTEM") {
            if words[1].eq_ignore_ascii_case("DATE") {
                format!("{:04}-{:02}-{:02}", now.year(), now.month(), now.day())
            } else {
                format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second())
            }
        } else {
            words[3].to_string()
        };
        let normalized = format!("[{tag}] CLOCK {} {target} {resolved}", words[1]);
        let response = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(&normalized)
        };
        if response.status >= 400 {
            return response;
        }
        let (key, sal) = if words[1].eq_ignore_ascii_case("DATE") {
            let date = NaiveDate::parse_from_str(&resolved, "%Y-%m-%d")
                .expect("model validated clock date");
            (
                "CLOCK DATE",
                Sal::ClockUpdateDate {
                    year: date.year() as u16,
                    month: date.month() as u8,
                    day: date.day() as u8,
                },
            )
        } else {
            let time = NaiveTime::parse_from_str(&resolved, "%H:%M:%S")
                .expect("model validated clock time");
            (
                "CLOCK TIME",
                Sal::ClockUpdateTime {
                    hour: time.hour() as u8,
                    minute: time.minute() as u8,
                    second: time.second() as u8,
                },
            )
        };
        if network == self.network {
            let (pci_generation, pci) = self.current_pci_epoch().await;
            let result = self
                .send_application_on_pci(tag, sal, response, "Clock update", &pci)
                .await;
            if result.status >= 400 {
                return result;
            }
            let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                return err(tag, 408, "408 Clock update invalidated by PCI reconnect");
            };
            self.model
                .lock()
                .await
                .application_state
                .insert(key.to_string(), resolved);
            return result;
        }
        self.send_application_to_network(
            network,
            tag,
            sal,
            (
                response,
                err(tag, 404, "404 Clock application is not on this network"),
            ),
            "Clock update",
            false,
        )
        .await
    }

    async fn temperature(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let (response, address) = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            let response = staged.handle(line);
            let address = words
                .get(2)
                .and_then(|address| staged.qualify_group(address));
            (response, address)
        };
        if response.status >= 400 {
            return response;
        }
        if words
            .get(4)
            .is_some_and(|option| !option.eq_ignore_ascii_case("FORCE"))
        {
            return err(tag, 400, "400 Invalid TEMPERATURE BROADCAST option");
        }
        let Some(address) = address else {
            return err(tag, 400, "400 Invalid temperature group address");
        };
        let Some((network, application, group)) = self.addressed_group(&address) else {
            return err(tag, 404, "404 Network is not connected to this service");
        };
        if application != 25 {
            return err(tag, 400, "400 Temperature application must be 25");
        }
        let Some(temperature) = words.get(3).and_then(|value| parse_temperature(value)) else {
            return err(tag, 405, "405 Temperature is out of range");
        };
        let temperature = f64::from((temperature * 4.0) as u8) / 4.0;
        let sal = Sal::TemperatureBroadcast {
            group_address: group,
            temperature,
        };
        let result = if network == self.network {
            let (pci_generation, pci) = self.current_pci_epoch().await;
            let result = self
                .send_application_on_pci(tag, sal, response, "Temperature broadcast", &pci)
                .await;
            if result.status >= 400 {
                return result;
            }
            let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                return err(
                    tag,
                    408,
                    "408 Temperature broadcast invalidated by PCI reconnect",
                );
            };
            result
        } else {
            self.send_application_to_network(
                network,
                tag,
                sal,
                (
                    response,
                    err(tag, 404, "404 Network is not connected to this service"),
                ),
                "Temperature broadcast",
                false,
            )
            .await
        };
        if result.status < 400 {
            let address = format!("//{}/{network}/25/{group}", self.project);
            let value = format_temperature(temperature);
            if network == self.network {
                self.model.lock().await.application_state.insert(
                    "TEMPERATURE BROADCAST".to_string(),
                    format!("{address} {value}"),
                );
            }
            let _ = self.events.send(format!(
                "#e# temperature broadcast {address} {value} sourceUnit=0"
            ));
        }
        result
    }

    async fn send_application(
        &self,
        tag: &str,
        sal: Sal,
        response: Response,
        operation: &str,
    ) -> Response {
        let (generation, pci) = self.current_pci_epoch().await;
        let result = self
            .send_application_on_pci(tag, sal, response, operation, &pci)
            .await;
        // A confirmation from a retired shared interface cannot establish
        // delivery on the active connection. Callers that also commit live
        // state use send_application_on_pci directly and keep their own epoch
        // guard through the cache mutation and success event.
        let Some(_commit_guard) = self.pci_commit_guard(generation, &pci).await else {
            return err(
                tag,
                502,
                &format!("502 {operation} failed: PCI connection generation changed"),
            );
        };
        result
    }

    async fn send_application_once(
        &self,
        tag: &str,
        sal: Sal,
        response: Response,
        operation: &str,
    ) -> Response {
        let (generation, pci) = self.current_pci_epoch().await;
        let packet = Packet::PointToMultipoint {
            meta: Meta::new(true, 0),
            application: sal.application(),
            sals: vec![sal],
        };
        let result = match pci.send_confirmed_once(&packet).await {
            Ok(()) => response,
            Err(error) => err(tag, 502, &format!("502 {operation} failed: {error}")),
        };
        let Some(_commit_guard) = self.pci_commit_guard(generation, &pci).await else {
            return err(
                tag,
                502,
                &format!("502 {operation} failed: PCI connection generation changed"),
            );
        };
        result
    }

    /// Deliver an application command to the configured network or to a
    /// database-resolved route. Direct commands retain their established
    /// retry policy; every routed command is a single, confirmation-correlated
    /// send because a lost bridge confirmation cannot establish whether the
    /// downstream application acted.
    async fn send_application_to_network(
        &self,
        network: u8,
        tag: &str,
        sal: Sal,
        responses: (Response, Response),
        operation: &str,
        direct_exact_once: bool,
    ) -> Response {
        let (response, missing_network) = responses;
        if network == self.network {
            return if direct_exact_once {
                self.send_application_once(tag, sal, response, operation)
                    .await
            } else {
                self.send_application(tag, sal, response, operation).await
            };
        }

        let route = match self.route_to_network(network).await {
            Ok(route) => route,
            Err(error) => {
                if error == "network not found" {
                    return missing_network;
                }
                return err(
                    tag,
                    408,
                    &format!("408 Physical application route unavailable: {error}"),
                );
            }
        };
        let (generation, pci) = self.current_pci_epoch().await;
        let result = match pci
            .send_routed_application_confirmed_once(&route, sal)
            .await
        {
            Ok(()) => response,
            Err(error) => err(tag, 502, &format!("502 {operation} failed: {error}")),
        };
        let Some(_commit_guard) = self.pci_commit_guard(generation, &pci).await else {
            return err(
                tag,
                502,
                &format!("502 {operation} failed: PCI connection generation changed"),
            );
        };
        result
    }

    async fn send_application_on_pci(
        &self,
        tag: &str,
        sal: Sal,
        response: Response,
        operation: &str,
        pci: &Arc<PciClient>,
    ) -> Response {
        let packet = Packet::PointToMultipoint {
            meta: Meta::new(true, 0),
            application: sal.application(),
            sals: vec![sal],
        };
        match pci.send_confirmed(&packet).await {
            Ok(()) => response,
            Err(error) => err(tag, 502, &format!("502 {operation} failed: {error}")),
        }
    }

    async fn read_memory(&self, tag: &str, words: &[&str]) -> Response {
        if words.len() != 5 {
            return err(
                tag,
                400,
                "400 UNIT READMEM //PROJECT/NET/p/UNIT physical-address count",
            );
        }
        let Some((project, network, unit)) = Server::split_unit(words[2]) else {
            return err(tag, 400, "400 Invalid unit address");
        };
        if project != self.project || network != self.network {
            return err(tag, 404, "404 Network is not connected to this service");
        }
        let (Ok(address), Ok(count)) = (words[3].parse::<u32>(), words[4].parse::<usize>()) else {
            return err(tag, 400, "400 Invalid memory range");
        };
        if !(1..=4096).contains(&count) {
            return err(tag, 400, "400 Memory range must contain 1..4096 bytes");
        }
        {
            let model = self.model.lock().await;
            if !model
                .projects
                .get(&project)
                .and_then(|p| p.networks.get(&network))
                .is_some_and(|n| n.units.contains_key(&unit))
            {
                return err(tag, 404, "404 Unit is not in the configured project");
            }
        }
        let pci = self.pci.read().await.clone();
        match pci.read_memory(unit, address, count).await {
            Ok(bytes) => ok(tag, vec![serde_json::json!({"address":words[2],"physical_address":address,"data_hex":hex::encode(bytes),"source":"physical"}).to_string()], "200 OK"),
            Err(e) => err(tag, 502, &format!("502 Memory read failed: {e}")),
        }
    }

    async fn programmer_start(
        self: &Arc<Self>,
        client: &mut ClientState,
        tag: &str,
        words: &[&str],
    ) -> Response {
        if words.len() != 4 {
            return err(tag, 400, "400 Syntax Error: Invalid number of parameters");
        }
        let key = Server::programmer_key(words[2]);
        let serial = {
            let mut model = self.model.lock().await;
            if !model.allow_programming
                || matches!(model.access, AccessLevel::Admin | AccessLevel::Monitor)
            {
                return err(tag, status::ACCESS_DENIED, "420 Access denied");
            }
            let Some(programmer) = model.programmers.get_mut(&key) else {
                return Server::programmer_not_found(tag, words[2]);
            };
            if programmer.state != ProgrammerState::Init {
                return Server::programmer_transition_refused(tag, "START", programmer.state);
            }
            programmer.state = ProgrammerState::Running;
            programmer.started_time = Some(Server::deployment_timestamp());
            programmer.serial
        };
        // C-Gate acknowledges START once the transition is accepted and runs
        // the queue on its own thread; the command connection stays free.
        let worker_client = client.clone();
        self.spawn_blocking_worker(move |service| {
            Box::pin(service.run_programmer(worker_client, key, serial, false))
        });
        ok(tag, vec![], "200 OK: triggered")
    }

    /// Register an instruction through the compatibility model and remember
    /// the issuing connection. Its PP lock/session ownership is what the
    /// worker later uses, so a task started or queued from another connection
    /// can still run the instruction, as native C-Gate allows.
    async fn programmer_add_instruction(
        self: &Arc<Self>,
        client: &mut ClientState,
        line: &str,
        words: &[&str],
    ) -> Response {
        let mut model = self.model.lock().await;
        model.set_command_session(client.command_session);
        let response = model.handle(line);
        model.set_command_session(None);
        let id = response
            .final_text
            .strip_prefix("200 OK: id: ")
            .and_then(|id| id.parse::<u64>().ok());
        let serial = words
            .get(2)
            .and_then(|name| model.programmers.get(&Server::programmer_key(name)))
            .map(|programmer| programmer.serial);
        if let (Some(id), Some(serial)) = (id, serial) {
            let live = model
                .programmers
                .values()
                .map(|programmer| programmer.serial)
                .chain(
                    model
                        .deploy_queue
                        .iter()
                        .map(|entry| entry.programmer.serial),
                )
                .collect::<HashSet<_>>();
            let mut worker = self
                .deploy_worker
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            // Forget connections of programmers that no longer exist anywhere.
            worker
                .instruction_clients
                .retain(|(owner, _), _| live.contains(owner));
            worker
                .instruction_clients
                .insert((serial, id), client.clone());
        }
        response
    }

    /// Native DEPLOY_QUEUE ADD only registers the task group as pending. One
    /// queue worker starts entries in order, so a later task group waits
    /// until the active one has finished.
    async fn deploy_queue_add(
        self: &Arc<Self>,
        client: &mut ClientState,
        tag: &str,
        words: &[&str],
    ) -> Response {
        if words.len() != 3 {
            return err(tag, 400, "400 Syntax Error: Invalid number of parameters");
        }
        let key = Server::programmer_key(words[2]);
        let (serial, events) = {
            let mut model = self.model.lock().await;
            if !model.allow_programming
                || matches!(model.access, AccessLevel::Admin | AccessLevel::Monitor)
            {
                return err(tag, status::ACCESS_DENIED, "420 Access denied");
            }
            let Some(programmer) = model.programmers.get(&key) else {
                return Server::programmer_not_found(tag, words[2]);
            };
            let serial = programmer.serial;
            if model.deployment_index(serial).is_some() {
                return err(
                    tag,
                    501,
                    "501 can't add programmer into queue if it already exists.",
                );
            }
            let snapshot = programmer.clone();
            model.deploy_queue.push(DeploymentEntry {
                key,
                programmer: snapshot.clone(),
                phase: DeploymentPhase::Pending,
            });
            model.deployment_updated_event(&format!("addTaskGroup: {}", snapshot.name));
            (serial, model.drain_events())
        };
        for event in events {
            let _ = self.events.send(event);
        }
        self.enqueue_deployment(serial, client);
        ok(tag, vec![], "200 OK: added")
    }

    /// Native RETRY admits only a STOPPED/ERROR programmer that is in the
    /// failed or completed collection. It removes that entry, reinitializes
    /// every instruction (including cancelled ones) and re-adds the task group
    /// as pending. This is the only path that re-executes an instruction.
    async fn deploy_queue_retry(
        self: &Arc<Self>,
        client: &mut ClientState,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let (serial, events) = {
            let mut model = self.model.lock().await;
            if !model.allow_programming
                || matches!(model.access, AccessLevel::Admin | AccessLevel::Monitor)
            {
                return err(tag, status::ACCESS_DENIED, "420 Access denied");
            }
            match model.deploy_queue_requeue(tag, words) {
                Ok(serial) => {
                    self.deploy_worker
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .retries
                        .insert(serial);
                    (serial, model.drain_events())
                }
                Err(response) => return response,
            }
        };
        for event in events {
            let _ = self.events.send(event);
        }
        self.enqueue_deployment(serial, client);
        ok(tag, vec![], "200 OK: retry added")
    }

    /// Run `work` on a detached blocking-pool thread pinned to this runtime.
    /// Internal PP/DALI dispatch recursively enters `handle`, whose future is
    /// intentionally not Send; timers and I/O still run on this runtime.
    fn spawn_blocking_worker(
        self: &Arc<Self>,
        work: impl FnOnce(Arc<Self>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>
            + Send
            + 'static,
    ) {
        let service = Arc::clone(self);
        let runtime = tokio::runtime::Handle::current();
        std::mem::drop(tokio::task::spawn_blocking(move || {
            runtime.block_on(work(service));
        }));
    }

    /// Remember the connection whose PP ownership a pending task group uses
    /// and make sure the single deployment worker is running.
    fn enqueue_deployment(self: &Arc<Self>, serial: u64, client: &ClientState) {
        let start = {
            let mut worker = self
                .deploy_worker
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            worker.clients.insert(serial, client.clone());
            !std::mem::replace(&mut worker.running, true)
        };
        if start {
            self.spawn_blocking_worker(|service| Box::pin(service.run_deployment_queue()));
        }
    }

    /// The native deployment thread: take the oldest pending entry, start it
    /// when INIT, wait for a directly started one, or file a terminal one
    /// without execution. Exactly one task group is active at a time.
    async fn run_deployment_queue(self: Arc<Self>) {
        enum Next {
            Run(String, u64),
            Await(String, u64),
            Filed,
        }
        loop {
            let (next, events) = {
                let mut model = self.model.lock().await;
                let Some(index) = model
                    .deploy_queue
                    .iter()
                    .position(|entry| entry.phase == DeploymentPhase::Pending)
                else {
                    // Checked and cleared under the model lock: an ADD that
                    // pushes afterwards observes `running == false`.
                    self.deploy_worker
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .running = false;
                    return;
                };
                model.deploy_queue[index].phase = DeploymentPhase::Active;
                let key = model.deploy_queue[index].key.clone();
                let serial = model.deploy_queue[index].programmer.serial;
                let started_time = Server::deployment_timestamp();
                let programmer = model
                    .programmer_by_serial(&key, serial)
                    .expect("a queue entry always carries its programmer");
                let next = match programmer.state {
                    ProgrammerState::Init => {
                        programmer.state = ProgrammerState::Running;
                        programmer.started_time = Some(started_time);
                        let started = programmer.clone();
                        model.deployment_started_event(&started);
                        Next::Run(key, serial)
                    }
                    ProgrammerState::Running | ProgrammerState::Paused => Next::Await(key, serial),
                    ProgrammerState::Stopped | ProgrammerState::Error => {
                        model.file_deployment_entry(serial);
                        Next::Filed
                    }
                };
                (next, model.drain_events())
            };
            for event in events {
                let _ = self.events.send(event);
            }
            match next {
                Next::Filed => {}
                Next::Run(key, serial) => {
                    let client = self
                        .deploy_worker
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .clients
                        .remove(&serial)
                        .unwrap_or_default();
                    Arc::clone(&self)
                        .run_programmer(client, key, serial, true)
                        .await;
                }
                Next::Await(key, serial) => {
                    // A directly started programmer finishes on its own
                    // worker; the queue only records its terminal state.
                    loop {
                        let mut model = self.model.lock().await;
                        let terminal =
                            model
                                .programmer_by_serial(&key, serial)
                                .is_none_or(|programmer| {
                                    matches!(
                                        programmer.state,
                                        ProgrammerState::Stopped | ProgrammerState::Error
                                    )
                                });
                        if terminal {
                            model.file_deployment_entry(serial);
                            for event in model.drain_events() {
                                let _ = self.events.send(event);
                            }
                            break;
                        }
                        drop(model);
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        }
    }

    /// Explicit RETRY may rebase only changes wholly restaged by PP_SET before
    /// the first SAVE. Reload under the original owner's connection, never the
    /// RETRY issuer; an uncertain SAVE cannot otherwise revive PP provenance.
    async fn prepare_programmer_retry(
        self: &Arc<Self>,
        key: &str,
        serial: u64,
    ) -> Option<Response> {
        let mut prepared = Vec::new();
        let response = self
            .prepare_programmer_retry_inner(key, serial, &mut prepared)
            .await;
        if response.is_some() {
            let mut model = self.model.lock().await;
            for (before, after) in prepared {
                if let Some(current) = model.sessions.get_mut(&before.name) {
                    // Never overwrite edits, a replacement session or a SAVE
                    // that happened after this preparation completed.
                    if *current == after {
                        let attempt = current.physical_load_attempt;
                        *current = before;
                        current.physical_load_attempt = attempt;
                        current.physical_load = PpPhysicalLoadState::Invalidated;
                    }
                }
            }
        }
        response
    }

    async fn prepare_programmer_retry_inner(
        self: &Arc<Self>,
        key: &str,
        serial: u64,
        prepared: &mut Vec<(crate::PpSession, crate::PpSession)>,
    ) -> Option<Response> {
        let instructions = {
            let mut model = self.model.lock().await;
            model
                .programmer_by_serial(key, serial)?
                .instructions
                .clone()
        };
        let mut planned = Vec::new();
        let mut seen = HashSet::new();
        for instruction in &instructions {
            if !matches!(instruction.kind.as_str(), "PP_SET" | "PP_SAVE") {
                continue;
            }
            let Some(name) = instruction.arguments.first() else {
                continue;
            };
            if !seen.insert(name.clone()) {
                continue;
            }
            let owner = self
                .deploy_worker
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .instruction_clients
                .get(&(serial, instruction.id))
                .cloned();
            let Some(owner) = owner else {
                return Some(err(
                    "retry-load",
                    408,
                    "408 RETRY requires original instruction ownership",
                ));
            };
            let before = {
                let mut model = self.model.lock().await;
                let Some(session) = model.sessions.get(name).cloned() else {
                    return Some(err(
                        "retry-load",
                        408,
                        "408 RETRY session is no longer present",
                    ));
                };
                if session.physical_load != PpPhysicalLoadState::Invalidated {
                    continue;
                }
                if !owner.sessions.contains(name) {
                    return Some(err(
                        "retry-load",
                        420,
                        "420 RETRY session belongs to another connection",
                    ));
                }
                let worker = self.deploy_worker.lock().unwrap_or_else(|p| p.into_inner());
                if instructions
                    .iter()
                    .filter(|i| {
                        matches!(i.kind.as_str(), "PP_SET" | "PP_SAVE")
                            && i.arguments.first() == Some(name)
                    })
                    .any(|i| {
                        !worker
                            .instruction_clients
                            .get(&(serial, i.id))
                            .is_some_and(|origin| {
                                origin.command_session == owner.command_session
                                    && origin.sessions.contains(name)
                            })
                    })
                {
                    return Some(err(
                        "retry-load",
                        420,
                        "420 RETRY requires one original session owner for all PP edits",
                    ));
                }
                drop(worker);
                let mut restaged = HashSet::new();
                for candidate in &instructions {
                    if candidate.arguments.first() != Some(name) {
                        continue;
                    }
                    if candidate.kind == "PP_SAVE" {
                        break;
                    }
                    if candidate.kind == "PP_SET" {
                        if let Some(parameter) = candidate.arguments.get(1) {
                            restaged.insert(parameter.clone());
                        }
                    } else {
                        return Some(err(
                            "retry-load",
                            408,
                            "408 RETRY session has unsupported preparation",
                        ));
                    }
                }
                if !session.dirty.is_subset(&restaged) {
                    return Some(err(
                        "retry-load",
                        408,
                        "408 RETRY would discard unstaged parameter changes",
                    ));
                }
                let spec = session
                    .unit_type
                    .as_deref()
                    .and_then(|kind| model.spec_for(kind));
                let spec = spec.unwrap_or_default();
                if session
                    .dirty
                    .iter()
                    .any(|name| !spec.iter().any(|p| &p.name == name))
                {
                    return Some(err(
                        "retry-load",
                        408,
                        "408 RETRY requires schema-defined staged parameters",
                    ));
                }
                let mut reconstructed = session.raw_unit.clone();
                for parameter in spec.iter().filter(|p| session.dirty.contains(&p.name)) {
                    let Ok(layout) = unitspec::ParameterLayout::for_param(parameter) else {
                        return Some(err(
                            "retry-load",
                            408,
                            "408 RETRY cannot reconstruct staged memory",
                        ));
                    };
                    let (start, count) = layout.logical_range();
                    let Some(slice) = reconstructed.get_mut(start..start.saturating_add(count))
                    else {
                        return Some(err(
                            "retry-load",
                            408,
                            "408 RETRY has incomplete loaded memory",
                        ));
                    };
                    let Some(mut bytes) = slice.iter().copied().collect::<Option<Vec<_>>>() else {
                        return Some(err("retry-load", 408, "408 RETRY has unread loaded memory"));
                    };
                    let Some(value) = session.params.get(&parameter.name) else {
                        return Some(err("retry-load", 408, "408 RETRY has missing staged value"));
                    };
                    if layout.encode_into(parameter, value, &mut bytes).is_err() {
                        return Some(err(
                            "retry-load",
                            408,
                            "408 RETRY cannot reconstruct staged value",
                        ));
                    }
                    for (slot, value) in slice.iter_mut().zip(bytes) {
                        *slot = Some(value);
                    }
                }
                if session
                    .raw_changed
                    .iter()
                    .any(|offset| reconstructed.get(*offset) != session.raw.get(*offset))
                {
                    return Some(err(
                        "retry-load",
                        408,
                        "408 RETRY would discard unstaged raw bits",
                    ));
                }
                session.clone()
            };
            let Some(_source) = before
                .source
                .as_deref()
                .filter(|source| !source.contains("/db/"))
            else {
                return Some(err(
                    "retry-load",
                    408,
                    "408 RETRY requires a physical loaded source",
                ));
            };
            planned.push((name.clone(), owner, before));
        }
        for (name, owner, before) in planned {
            let source = before.source.as_deref().expect("preflight checked source");
            let name = &name;
            let line = internal_command(
                "retry-load",
                "PP",
                "LOAD",
                &[name.clone(), source.to_string()],
            );
            let pending = {
                let mut model = self.model.lock().await;
                let Some(current) = model.sessions.get_mut(name) else {
                    return Some(err(
                        "retry-load",
                        408,
                        "408 RETRY session ended before reload",
                    ));
                };
                if *current != before {
                    return Some(err(
                        "retry-load",
                        408,
                        "408 RETRY session changed before reload",
                    ));
                }
                let attempt = self
                    .next_physical_pp_attempt
                    .fetch_add(1, Ordering::Relaxed);
                current.physical_load_attempt = attempt;
                current.clone()
            };
            let mut observation = PpLoadObservation {
                expected: Some(pending),
                committed: None,
            };
            let response = self
                .pp_load_physical(
                    &owner,
                    &line,
                    "retry-load",
                    &["PP", "LOAD", name, source],
                    &mut observation,
                )
                .await;
            let mut model = self.model.lock().await;
            let Some(current) = model.sessions.get_mut(name) else {
                return Some(err(
                    "retry-load",
                    408,
                    "408 RETRY session ended during reload",
                ));
            };
            match Self::finish_retry_reload(current, before, &observation, response) {
                Ok(pair) => prepared.push(pair),
                Err(response) => return Some(response),
            }
        }
        None
    }

    /// Only the loader's atomic commit witness can authorize continuation or
    /// restoration. A post-await current clone may contain a newer edit.
    fn finish_retry_reload(
        current: &mut crate::PpSession,
        before: crate::PpSession,
        observation: &PpLoadObservation,
        response: Response,
    ) -> Result<(crate::PpSession, crate::PpSession), Response> {
        let committed_matches = observation.committed.as_ref() == Some(current);
        if response.status < 400
            && committed_matches
            && current.lock == before.lock
            && current.source == before.source
            && current.unit_type == before.unit_type
            && current.firmware == before.firmware
            && matches!(current.physical_load, PpPhysicalLoadState::Loaded(_))
        {
            return Ok((before, current.clone()));
        }
        if observation.expected.as_ref() == Some(current) || committed_matches {
            let attempt = current.physical_load_attempt;
            *current = before;
            current.physical_load_attempt = attempt;
            current.physical_load = PpPhysicalLoadState::Invalidated;
        } else if observation
            .expected
            .as_ref()
            .is_some_and(|pending| current.physical_load_attempt == pending.physical_load_attempt)
        {
            // Preserve the newer staged evidence; this recovery cannot expose
            // or use the read it raced, even if that read itself succeeded.
            current.physical_load = PpPhysicalLoadState::Invalidated;
        }
        Err(if response.status >= 400 {
            response
        } else {
            err(
                "retry-load",
                409,
                "409 RETRY physical identity or staged session changed during reload",
            )
        })
    }

    /// Run one PROGRAMMER's instructions exactly once through the real
    /// service dispatch. The next instruction is chosen from the live queue
    /// each time, so work added while RUNNING is executed. A failed instruction
    /// stops the queue in ERROR; nothing is replayed automatically.
    async fn run_programmer(
        self: Arc<Self>,
        mut client: ClientState,
        key: String,
        serial: u64,
        queued: bool,
    ) {
        let retry = self
            .deploy_worker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retries
            .remove(&serial);
        let mut retry_prepared = !retry;
        let mut failure = None;
        loop {
            let instruction = {
                let mut model = self.model.lock().await;
                let Some(programmer) = model.programmer_by_serial(&key, serial) else {
                    break;
                };
                match programmer.state {
                    ProgrammerState::Running => {}
                    ProgrammerState::Paused => {
                        drop(model);
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        continue;
                    }
                    _ => break,
                }
                let Some(instruction) = programmer
                    .instructions
                    .iter_mut()
                    .find(|instruction| !instruction.completed && !instruction.failed)
                else {
                    break;
                };
                if instruction.cancelled {
                    // A cancelled instruction is polled and skipped.
                    instruction.completed = true;
                    continue;
                }
                // Once an operation has entered its PP/DALI backend it is
                // never aborted or replayed because its remote outcome could
                // be uncertain.
                instruction.active = true;
                instruction.clone()
            };

            let response = if instruction.kind == "TEST" {
                match self
                    .run_programmer_test(&key, serial, instruction.id, instruction.seconds)
                    .await
                {
                    Ok(()) => ok("programmer-test", vec![], "200 OK"),
                    Err(()) => {
                        // STOP/ERROR interrupted the countdown: the instruction
                        // keeps its remaining estimate, as in native STATUS.
                        self.finish_programmer_instruction(
                            &key,
                            serial,
                            instruction.id,
                            InstructionOutcome::Interrupted,
                        )
                        .await;
                        break;
                    }
                }
            } else {
                let origin = self
                    .deploy_worker
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .instruction_clients
                    .get(&(serial, instruction.id))
                    .cloned();
                let response = match origin {
                    Some(mut origin) => {
                        let preparation = if !retry_prepared {
                            retry_prepared = true;
                            self.prepare_programmer_retry(&key, serial).await
                        } else {
                            None
                        };
                        if let Some(response) = preparation {
                            response
                        } else {
                            self.execute_programmer_instruction(&mut origin, &key, &instruction)
                                .await
                        }
                    }
                    None => {
                        self.execute_programmer_instruction(&mut client, &key, &instruction)
                            .await
                    }
                };
                self.echo_instruction_reply(&instruction, &response);
                response
            };
            let failed = response.status >= 400;
            let outcome = if failed {
                InstructionOutcome::Failed
            } else {
                InstructionOutcome::Completed
            };
            self.finish_programmer_instruction(&key, serial, instruction.id, outcome)
                .await;
            if failed {
                failure = Some((instruction, response));
                break;
            }
        }

        let final_events = {
            let mut model = self.model.lock().await;
            let ended_time = Server::deployment_timestamp();
            let snapshot = model.programmer_by_serial(&key, serial).map(|programmer| {
                programmer.state = match programmer.state {
                    ProgrammerState::Stopped => ProgrammerState::Stopped,
                    ProgrammerState::Error => ProgrammerState::Error,
                    _ if failure.is_some() => ProgrammerState::Error,
                    _ => ProgrammerState::Stopped,
                };
                for instruction in &mut programmer.instructions {
                    instruction.active = false;
                }
                programmer.ended_time = Some(ended_time);
                programmer.clone()
            });
            if let (true, Some(snapshot)) = (queued, snapshot) {
                if let Some((instruction, response)) = &failure {
                    model.push_event(Server::deployment_event(
                        "deploy-queue.debug",
                        &serde_json::json!({
                            "name": snapshot.name,
                            "instructionId": instruction.id,
                            "instructionType": instruction.kind,
                            "status": response.status,
                            "error": response.final_text,
                            "automaticReplay": false,
                        })
                        .to_string(),
                    ));
                }
                model.file_deployment_entry(serial);
            }
            model.drain_events()
        };
        for event in final_events {
            let _ = self.events.send(event);
        }
    }

    /// Native C-Gate forwards an executed instruction's reply lines to the
    /// connection that issued its ADD_INSTRUCTION, under that command's tag.
    /// The private marker keeps the lines away from every other subscriber.
    fn echo_instruction_reply(&self, instruction: &ProgrammerInstruction, response: &Response) {
        let Some((session, tag)) = &instruction.origin else {
            return;
        };
        let mut reply = response.clone();
        reply.tag = tag.clone();
        for line in format_response(&reply).lines() {
            let _ = self
                .events
                .send(format!("{PROGRAMMER_REPLY_MARKER}{session} {line}"));
        }
    }

    async fn finish_programmer_instruction(
        &self,
        key: &str,
        serial: u64,
        id: u64,
        outcome: InstructionOutcome,
    ) {
        let mut model = self.model.lock().await;
        if let Some(instruction) = model
            .programmer_by_serial(key, serial)
            .and_then(|programmer| {
                programmer
                    .instructions
                    .iter_mut()
                    .find(|instruction| instruction.id == id)
            })
        {
            instruction.active = false;
            match outcome {
                InstructionOutcome::Completed => {
                    instruction.completed = true;
                    instruction.remaining_seconds = 0;
                }
                InstructionOutcome::Failed => instruction.failed = true,
                InstructionOutcome::Interrupted => {}
            }
        }
    }

    /// Count a TEST instruction down once per second while RUNNING. PAUSED
    /// holds the countdown; STOP/ERROR ends it; cancellation completes it.
    async fn run_programmer_test(
        &self,
        key: &str,
        serial: u64,
        id: u64,
        seconds: u64,
    ) -> Result<(), ()> {
        let mut remaining = seconds;
        while remaining > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut model = self.model.lock().await;
            let Some(programmer) = model.programmer_by_serial(key, serial) else {
                return Err(());
            };
            match programmer.state {
                ProgrammerState::Running => {}
                ProgrammerState::Paused => continue,
                _ => return Err(()),
            }
            let Some(instruction) = programmer
                .instructions
                .iter_mut()
                .find(|instruction| instruction.id == id)
            else {
                return Err(());
            };
            if instruction.cancelled {
                return Ok(());
            }
            remaining -= 1;
            instruction.remaining_seconds = remaining;
        }
        Ok(())
    }

    async fn execute_programmer_instruction(
        self: &Arc<Self>,
        client: &mut ClientState,
        programmer_key: &str,
        instruction: &ProgrammerInstruction,
    ) -> Response {
        let internal_tag = format!(
            "programmer-{}-{}",
            self.next_programmer_identity
                .fetch_add(1, Ordering::Relaxed),
            instruction.id
        );
        match instruction.kind.as_str() {
            // Native TEST is a timing/diagnostic instruction. Completing it
            // locally preserves queue ordering without inventing PCI traffic.
            "TEST" => ok(&internal_tag, vec![], "200 OK"),
            "PP_SET" => {
                let line = internal_command(&internal_tag, "PP", "SET", &instruction.arguments);
                Box::pin(self.handle(client, &line)).await
            }
            "PP_SAVE" => {
                let line = internal_command(&internal_tag, "PP", "SAVE", &instruction.arguments);
                Box::pin(self.handle(client, &line)).await
            }
            "PP_END" => {
                let line = internal_command(&internal_tag, "PP", "END", &instruction.arguments);
                Box::pin(self.handle(client, &line)).await
            }
            "PP_UNLOCK" => {
                let line = internal_command(&internal_tag, "PP", "UNLOCK", &instruction.arguments);
                Box::pin(self.handle(client, &line)).await
            }
            "PP_COPY" => {
                self.programmer_pp_copy(client, &internal_tag, programmer_key, instruction)
                    .await
            }
            "DALI_READ" => {
                let Some(target) = instruction.arguments.first() else {
                    return err(&internal_tag, 400, "400 DALI_READ requires a gateway");
                };
                let line = internal_command(
                    &internal_tag,
                    "DALI",
                    "GATEWAY READ_EXTENDED_PARAMETERS",
                    std::slice::from_ref(target),
                );
                Box::pin(self.handle(client, &line)).await
            }
            "DALI_PROGRAM" => {
                let Some(target) = instruction.arguments.first() else {
                    return err(&internal_tag, 400, "400 DALI_PROGRAM requires a gateway");
                };
                let line = internal_command(
                    &internal_tag,
                    "DALI",
                    "GATEWAY WRITE_EXTENDED_PARAMETERS",
                    std::slice::from_ref(target),
                );
                Box::pin(self.handle(client, &line)).await
            }
            "DALI" => {
                // Native PROGRAMMER retains the public DALI grammar after the
                // instruction type: subcommand first, followed by the normal
                // mode/gateway/line/payload arguments. Dispatch that exact
                // tail through the interactive physical DALI implementation.
                let Some(command) = instruction.arguments.first() else {
                    return err(
                        &internal_tag,
                        400,
                        "400 DALI instruction requires a subcommand",
                    );
                };
                let line = internal_command(
                    &internal_tag,
                    "DALI",
                    &command_token(command),
                    &instruction.arguments[1..],
                );
                Box::pin(self.handle(client, &line)).await
            }
            kind => err(
                &internal_tag,
                502,
                &format!("502 Unsupported PROGRAMMER instruction: {kind}"),
            ),
        }
    }

    async fn programmer_pp_copy(
        self: &Arc<Self>,
        client: &mut ClientState,
        tag: &str,
        programmer_key: &str,
        instruction: &ProgrammerInstruction,
    ) -> Response {
        if instruction.arguments.len() < 3 {
            return err(
                tag,
                400,
                "400 PP COPY requires a lock, source and destination",
            );
        }
        let lock = &instruction.arguments[0];
        if !client.locks.contains(lock) {
            return err(tag, 420, "420 Lock belongs to another connection");
        }
        let identity = self
            .next_programmer_identity
            .fetch_add(1, Ordering::Relaxed);
        let safe_key = programmer_key
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(24)
            .collect::<String>();
        let session = format!("cmqtt_prog_{safe_key}_{identity}");
        let start = internal_command(tag, "PP", "START", &[session.clone(), lock.clone()]);
        let response = Box::pin(self.handle(client, &start)).await;
        if response.status >= 400 {
            return response;
        }

        let mut load_arguments = vec![session.clone(), instruction.arguments[1].clone()];
        load_arguments.extend_from_slice(&instruction.arguments[3..]);
        let load = internal_command(tag, "PP", "LOAD", &load_arguments);
        let mut primary = Box::pin(self.handle(client, &load)).await;
        if primary.status < 400 {
            let mut save_arguments = vec![session.clone(), instruction.arguments[2].clone()];
            save_arguments.extend_from_slice(&instruction.arguments[3..]);
            let save = internal_command(tag, "PP", "SAVE", &save_arguments);
            primary = Box::pin(self.handle(client, &save)).await;
        }

        // PP COPY owns only its temporary session. Always issue exactly one
        // END, including after a failed/partially confirmed SAVE, and never
        // retry the source load or destination write.
        let end = internal_command(tag, "PP", "END", std::slice::from_ref(&session));
        let cleanup = Box::pin(self.handle(client, &end)).await;
        if primary.status >= 400 {
            primary
        } else if cleanup.status >= 400 {
            cleanup
        } else {
            ok(tag, vec![], "200 OK")
        }
    }

    async fn pp_patch_version(&self, tag: &str, words: &[&str]) -> Response {
        let model = self.model.lock().await;
        if !model.allow_programming
            || matches!(model.access, AccessLevel::Admin | AccessLevel::Monitor)
        {
            return err(tag, status::ACCESS_DENIED, "420 Access denied");
        }
        match pp_patch::manifest_info(&model, &self.project) {
            Ok(info)
                if words
                    .get(2)
                    .is_some_and(|word| word.eq_ignore_ascii_case("debug")) =>
            {
                // Native li_0 flushes 301 as a continuation before its 347
                // debug text. Response cannot leave a continuation open, so
                // terminate on the final safe 347 detail line.
                let mut details = info.debug;
                let final_text = details
                    .pop()
                    .unwrap_or_else(|| "347 End patch information".to_string())
                    .replacen("347-", "347 ", 1);
                let mut lines = vec![format!("301-version={}", info.version)];
                lines.extend(details);
                Response {
                    tag: tag.to_string(),
                    lines,
                    final_text,
                    status: 347,
                }
            }
            Ok(info) => Response {
                tag: tag.to_string(),
                lines: vec![],
                final_text: format!("301 version={}", info.version),
                status: 301,
            },
            Err(error) if error.starts_with("No patch manifest") => err(
                tag,
                408,
                "408 Operation failed: Exception reading patch set: com.clipsal.cgate.cbus.pp.patch.PatchException: Unable to load patch set: Patch set patchset.zip not Found",
            ),
            Err(error) => err(tag, 408, &format!("408 Invalid patch manifest: {error}")),
        }
    }

    /// Run C-Gate 3.4's distinct disable/write/verify/version/enable pipeline
    /// from a strict manifest in the controlled FILE namespace.
    async fn pp_write_patch(&self, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        {
            let model = self.model.lock().await;
            if !model.allow_programming
                || matches!(model.access, AccessLevel::Admin | AccessLevel::Monitor)
            {
                return err(tag, status::ACCESS_DENIED, "420 Access denied");
            }
        }
        if words.len() < 4 {
            return err(tag, 400, "400 not enough arguments to command");
        }
        // WRITE_PATCH owns its target parser. Reject independent tag rows
        // before numeric aliases or manifest selection can bind the PCI.
        if self.model.lock().await.independent_tag_target(words[2]) {
            return err(
                tag,
                404,
                "404 Named database Network is not connected to a physical interface",
            );
        }
        if words[2].trim_start_matches('/').split('/').count() != 4 {
            return err(tag, 401, "401 Bad address");
        }
        let Some((project, network, unit)) = Server::split_unit(words[2]) else {
            return err(tag, 401, "401 Bad address");
        };
        if project != self.project || network != self.network {
            return err(tag, 401, "401 Bad address");
        }
        if !(1..=254).contains(&unit) {
            return err(
                tag,
                400,
                "400 PP WRITE_PATCH requires a unit address from 1 through 254",
            );
        }
        let target_version = match pp_patch::parse_version(words[3]) {
            Ok(version) => version,
            Err(pp_patch::VersionParseError::Syntax) => {
                return err(tag, 400, "400 bad patch version");
            }
            Err(pp_patch::VersionParseError::OutOfRange) => {
                return err(tag, 408, "408 bad patch version");
            }
        };
        // Native consumes one optional token, treats only `simulate`
        // case-insensitively as true, and ignores later tokens.
        let simulate = words
            .get(4)
            .is_some_and(|option| option.eq_ignore_ascii_case("simulate"));
        let mut expected_sha256 = None;
        for option in words.iter().skip(4) {
            const PREFIX: &str = "EXPECT_SHA256=";
            if option
                .get(..PREFIX.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
            {
                if expected_sha256.is_some() {
                    return err(tag, 400, "400 duplicate EXPECT_SHA256 option");
                }
                let digest = &option[PREFIX.len()..];
                if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return err(tag, 400, "400 invalid EXPECT_SHA256 option");
                }
                expected_sha256 = Some(digest.to_ascii_lowercase());
            }
        }
        let (unit_record, patch) = {
            let model = self.model.lock().await;
            let Some(unit_record) = model
                .projects
                .get(&self.project)
                .and_then(|project| project.networks.get(&self.network))
                .and_then(|network| network.units.get(&unit))
                .cloned()
            else {
                return err(tag, 408, "408 Unable to resolve unit");
            };
            if unit_record.unit_type.is_empty() || unit_record.firmware.is_empty() {
                return err(tag, 408, "408 Bad type or version");
            }
            let patch = match pp_patch::select(&model, &self.project, &unit_record, target_version)
            {
                Ok(patch) => patch,
                Err(error) => return err(tag, 408, &format!("408 {error}")),
            };
            (unit_record, patch)
        };
        if expected_sha256
            .as_ref()
            .is_some_and(|expected| expected != &patch.manifest_sha256)
        {
            return err(
                tag,
                409,
                "409 Patch manifest SHA-256 does not match EXPECT_SHA256",
            );
        }
        let progress = patch_progress(&patch, simulate);
        if simulate {
            return ok(tag, progress, "200 OK");
        }

        let (generation, pci) = self.current_pci_epoch().await;
        let live_type = match pci.identify_all(unit, 1).await {
            Ok(replies) if replies.len() == 1 => match identity_text(&replies[0], "unit type") {
                Ok(value) => value,
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP identity failed: {error}"),
                    )
                }
            },
            Ok(replies) if replies.is_empty() => {
                return err(tag, 401, "401 Physical unit did not answer IDENTIFY")
            }
            Ok(_) => {
                return err(
                    tag,
                    409,
                    "409 More than one physical unit answered the target address",
                )
            }
            Err(error) => {
                return err(
                    tag,
                    502,
                    &format!("502 Physical PP identity failed: {error}"),
                )
            }
        };
        let live_firmware = match pci.identify_all(unit, 2).await {
            Ok(replies) if replies.len() == 1 => {
                match identity_text(&replies[0], "firmware version") {
                    Ok(value) => value,
                    Err(error) => {
                        return err(
                            tag,
                            502,
                            &format!("502 Physical PP identity failed: {error}"),
                        )
                    }
                }
            }
            Ok(replies) if replies.is_empty() => {
                return err(tag, 408, "408 Physical unit provided no firmware identity")
            }
            Ok(_) => {
                return err(
                    tag,
                    409,
                    "409 More than one physical unit answered the target address",
                )
            }
            Err(error) => {
                return err(
                    tag,
                    502,
                    &format!("502 Physical PP identity failed: {error}"),
                )
            }
        };
        if live_type != unit_record.unit_type
            || live_firmware != unit_record.firmware
            || live_type != patch.unit_type
            || !pp_patch::firmware_in_range(
                &live_firmware,
                &patch.min_firmware,
                &patch.max_firmware,
            )
            .unwrap_or(false)
        {
            return err(
                tag,
                409,
                "409 Physical unit identity does not match the selected patch",
            );
        }
        let blocks = patch
            .blocks
            .iter()
            .map(|block| PatchProgrammingBlock {
                parameter: block.parameter,
                data: block.data.clone(),
                unlock: block.unlock,
            })
            .collect::<Vec<_>>();
        let receipt = match pci
            .write_patch_verified(
                unit,
                patch.patch_version_parameter,
                &patch.current_versions,
                target_version,
                &blocks,
            )
            .await
        {
            Ok(receipt) => receipt,
            Err(error) => {
                return err(
                    tag,
                    502,
                    &format!("502 Physical PP WRITE_PATCH failed: {error}"),
                )
            }
        };
        let Some(_commit_guard) = self.pci_commit_guard(generation, &pci).await else {
            return err(
                tag,
                408,
                "408 Physical PP WRITE_PATCH completed on a replaced PCI; database was not updated",
            );
        };
        let mut model = self.model.lock().await;
        // The final F2 readback is physical truth even when a concurrent FILE
        // or database edit prevents the durable provenance commit below. SHOW
        // and GET prefer this volatile snapshot, so do not leave it stale.
        update_physical_patch_version(
            &mut model,
            &self.project,
            self.network,
            unit,
            target_version,
        );
        let before = model.clone();
        let manifest_still_matches =
            pp_patch::select(&model, &self.project, &unit_record, target_version).is_ok_and(
                |current| {
                    current.manifest_path == patch.manifest_path
                        && current.manifest_sha256 == patch.manifest_sha256
                },
            );
        if !manifest_still_matches {
            return err(
                tag,
                409,
                "409 Patch manifest changed during physical patch; PatchVersion was not committed",
            );
        }
        if let Err(reason) = commit_verified_patch_version(
            &mut model,
            &self.project,
            self.network,
            unit,
            &unit_record,
            target_version,
            (&patch.manifest_sha256, &patch.manifest_version),
        ) {
            return err(
                tag,
                409,
                if reason == "disappeared" {
                    "409 Unit database record disappeared after physical patch"
                } else {
                    "409 Unit database record changed during physical patch; PatchVersion was not committed"
                },
            );
        }
        let mut persistence_error = None;
        if let Err(error) = Database::from_server(&model).save(&self.state_path) {
            tracing::error!("PP WRITE_PATCH database commit failed: {error}");
            if repository_io::commit_applied(&error) {
                persistence_error = Some(repository_uncertain(tag));
            } else {
                *model = before;
                return err(
                    tag,
                    500,
                    "500 Physical patch verified but database commit failed",
                );
            }
        }
        drop(model);
        let progress = patch_result_progress(&patch, receipt.disposition);
        let _ = self.events.send(format!(
            "#e# pp patch {} version={target_version:02X} blocks={} disposition={} manifest_sha256={}",
            words[2],
            receipt.verified_blocks,
            receipt.disposition.as_str(),
            patch.manifest_sha256
        ));
        persistence_error.unwrap_or_else(|| ok(tag, progress, "200 OK"))
    }

    /// Expose immutable LOAD provenance only on the same connected PCI epoch.
    /// The generation guard remains held while model INFO constructs its XML.
    async fn pp_info_loaded(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
    ) -> Option<Response> {
        let name = *words.get(2)?;
        {
            let model = self.model.lock().await;
            let session = model.sessions.get(name)?;
            if !client.sessions.contains(name) {
                return Some(err(
                    tag,
                    420,
                    "420 Programming object belongs to another connection",
                ));
            }
            if session.physical_load == PpPhysicalLoadState::NotPhysical {
                return None;
            }
        }
        let (generation, pci) = self.current_pci_epoch().await;
        let Some(_generation_guard) = self.pci_commit_guard(generation, &pci).await else {
            return Some(err(
                tag,
                408,
                "408 Physical PP loaded identity is invalidated; LOAD again",
            ));
        };
        let mut model = self.model.lock().await;
        let Some(session) = model.sessions.get_mut(name) else {
            return Some(err(tag, 404, "404 Session not found"));
        };
        if !client.sessions.contains(name) {
            return Some(err(
                tag,
                420,
                "420 Programming object belongs to another connection",
            ));
        }
        if matches!(&session.physical_load, PpPhysicalLoadState::Loaded(identity)
            if identity.pci_generation != generation)
        {
            session.physical_load = PpPhysicalLoadState::Invalidated;
            session.physical_load_attempt = self
                .next_physical_pp_attempt
                .fetch_add(1, Ordering::Relaxed);
        }
        Some(model.handle(line))
    }

    async fn pp_load_physical(
        &self,
        client: &ClientState,
        line: &str,
        tag: &str,
        words: &[&str],
        observation: &mut PpLoadObservation,
    ) -> Response {
        const MAX_PARAMETERS: usize = 4096;
        const MAX_UNIQUE_BYTES: usize = 1024 * 1024;

        let _commands = self.commands.lock().await;
        if words.len() < 4 {
            return err(tag, 400, "400 PP LOAD requires a session and source");
        }
        let Some((project, network, unit)) = Server::split_unit(words[3]) else {
            return err(tag, 400, "400 Invalid physical unit source");
        };
        if project != self.project {
            return err(tag, 404, "404 Network is not connected to this service");
        }
        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical network route unavailable: {error}"),
                    )
                }
            }
        };
        let (session_name, session_lock, expected) = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            let name = words[2];
            if staged.sessions.contains_key(name) && !client.sessions.contains(name) {
                return err(
                    tag,
                    420,
                    "420 Programming object belongs to another connection",
                );
            }
            let Some(expected) = staged.sessions.get(name).cloned() else {
                return err(tag, 404, "404 Session not found");
            };
            if observation.expected.as_ref() != Some(&expected) {
                return err(
                    tag,
                    409,
                    "409 Programming session changed before physical load",
                );
            }
            let response = staged.handle(line);
            if response.status >= 400 {
                return response;
            }
            let Some(session) = staged.sessions.get(name) else {
                return err(tag, 404, "404 Session not found");
            };
            let Some(lock_address) = staged.locks.get(&session.lock) else {
                return err(tag, 409, "409 Lock not held");
            };
            if self.addressed_network(lock_address) != Some(network) {
                return err(
                    tag,
                    409,
                    "409 Session lock does not cover the physical network",
                );
            }
            (session.name.clone(), session.lock.clone(), expected)
        };

        let (pci_generation, pci) = self.current_pci_epoch().await;
        let unit_type = match if route.is_empty() {
            pci.identify_first(unit, 1).await
        } else {
            pci.identify_first_routed_once(&route, unit, 1).await
        } {
            Ok(Some(bytes)) => match identity_text(&bytes, "unit type") {
                Ok(value) => value,
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP identity failed: {error}"),
                    )
                }
            },
            Ok(None) => return err(tag, 401, "401 Physical unit did not answer IDENTIFY"),
            Err(error) => {
                return err(
                    tag,
                    502,
                    &format!("502 Physical PP identity failed: {error}"),
                )
            }
        };
        let firmware = match if route.is_empty() {
            pci.identify_first(unit, 2).await
        } else {
            pci.identify_first_routed_once(&route, unit, 2).await
        } {
            Ok(Some(bytes)) => match identity_text(&bytes, "firmware version") {
                Ok(value) => value,
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP identity failed: {error}"),
                    )
                }
            },
            Ok(None) => return err(tag, 408, "408 Physical unit provided no firmware identity"),
            Err(error) => {
                return err(
                    tag,
                    502,
                    &format!("502 Physical PP identity failed: {error}"),
                )
            }
        };

        let tags = words[4..]
            .iter()
            .map(|value| dequote_value(value).to_ascii_lowercase())
            .collect::<HashSet<_>>();
        let spec = {
            let mut model = self.model.lock().await;
            match model.spec_for(&unit_type) {
                Some(spec) => spec,
                None => {
                    return err(
                        tag,
                        502,
                        &format!("502 No decoded unit specification is configured for {unit_type}"),
                    )
                }
            }
        };
        let selected = spec
            .iter()
            .filter(|param| {
                tags.is_empty()
                    || param
                        .tags
                        .iter()
                        .any(|candidate| tags.contains(&candidate.to_ascii_lowercase()))
            })
            .collect::<Vec<_>>();
        if selected.len() > MAX_PARAMETERS {
            return err(
                tag,
                502,
                "502 Unit specification exceeds the PP parameter limit",
            );
        }
        let mut layouts = Vec::with_capacity(selected.len());
        let mut recalls = HashMap::<u8, usize>::new();
        let mut paged_ranges = Vec::<(PagedProgramming, u32, u32)>::new();
        let mut memory_ranges = Vec::<(OemProgramming, u32, u32)>::new();
        let mut goc_ranges = Vec::<(GocProgramming, u32, u32)>::new();
        for param in &selected {
            let layout = match unitspec::ParameterLayout::for_param(param) {
                Ok(layout) => layout,
                Err(error) => return err(tag, 502, &format!("502 {error}")),
            };
            if !route.is_empty() {
                let mut method = param
                    .get("ProgramMethod")
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if method.is_empty() {
                    method = "direct".to_string();
                }
                let routed_supported = match layout.transfer {
                    unitspec::ParameterTransfer::Recall { .. } => matches!(
                        method.as_str(),
                        "direct" | "giu" | "sgiu" | "dali" | "goc" | "gocbyt" | "goc2"
                    ),
                    unitspec::ParameterTransfer::Paged { .. } => {
                        matches!(method.as_str(), "paged" | "ncc")
                    }
                    unitspec::ParameterTransfer::Memory { .. } => {
                        matches!(method.as_str(), "edlt" | "giu" | "sgiu" | "dali")
                    }
                    unitspec::ParameterTransfer::GocMemory { .. } => {
                        matches!(method.as_str(), "goc" | "gocbyt" | "goc2")
                    }
                };
                if !routed_supported {
                    return err(
                        tag,
                        502,
                        "502 Routed PP LOAD does not support this program-method/layout pair",
                    );
                }
            }
            match layout.transfer {
                unitspec::ParameterTransfer::Recall { parameter, count } => {
                    recalls
                        .entry(parameter)
                        .and_modify(|current| *current = (*current).max(count))
                        .or_insert(count);
                }
                unitspec::ParameterTransfer::Paged { address, count } => {
                    paged_ranges.push((paged_programming(param), address, address + count as u32));
                }
                unitspec::ParameterTransfer::Memory { address, count } => {
                    memory_ranges.push((oem_programming(param), address, address + count as u32));
                }
                unitspec::ParameterTransfer::GocMemory { address, count } => {
                    let Some(dialect) = goc_programming(param) else {
                        return err(tag, 502, "502 GOC parameter has no programming dialect");
                    };
                    goc_ranges.push((dialect, address, address + count as u32));
                }
            }
            layouts.push((*param, layout));
        }
        // Ranges merge only within one native method dialect, so each read
        // keeps that method's C-Gate request limit.
        paged_ranges.sort_unstable();
        let mut paged_merged = Vec::<(PagedProgramming, u32, u32)>::new();
        for (dialect, start, end) in paged_ranges {
            if let Some(last) = paged_merged.last_mut() {
                if last.0 == dialect && start <= last.2 {
                    last.2 = last.2.max(end);
                    continue;
                }
            }
            paged_merged.push((dialect, start, end));
        }
        memory_ranges.sort_unstable();
        let mut merged = Vec::<(OemProgramming, u32, u32)>::new();
        for (dialect, start, end) in memory_ranges {
            if let Some(last) = merged.last_mut() {
                if last.0 == dialect && start <= last.2 {
                    last.2 = last.2.max(end);
                    continue;
                }
            }
            merged.push((dialect, start, end));
        }
        goc_ranges.sort_unstable();
        let mut goc_merged = Vec::<(GocProgramming, u32, u32)>::new();
        for (dialect, start, end) in goc_ranges {
            if let Some(last) = goc_merged.last_mut() {
                if last.0 == dialect && start <= last.2 {
                    last.2 = last.2.max(end);
                    continue;
                }
            }
            goc_merged.push((dialect, start, end));
        }
        let unique_bytes = recalls.values().sum::<usize>()
            + paged_merged
                .iter()
                .map(|(_, start, end)| (*end - *start) as usize)
                .sum::<usize>()
            + merged
                .iter()
                .map(|(_, start, end)| (*end - *start) as usize)
                .sum::<usize>()
            + goc_merged
                .iter()
                .map(|(_, start, end)| (*end - *start) as usize)
                .sum::<usize>();
        if unique_bytes > MAX_UNIQUE_BYTES {
            return err(
                tag,
                502,
                "502 Unit specification exceeds the PP transfer limit",
            );
        }

        let mut recalled = HashMap::<u8, Vec<u8>>::new();
        let mut ordered_recalls = recalls.into_iter().collect::<Vec<_>>();
        ordered_recalls.sort_unstable_by_key(|(parameter, _)| *parameter);
        for (parameter, count) in ordered_recalls {
            let result = if route.is_empty() {
                pci.recall_direct_parameter(unit, parameter, count).await
            } else {
                pci.recall_direct_parameter_routed(&route, unit, parameter, count)
                    .await
            };
            match result {
                Ok(bytes) => {
                    recalled.insert(parameter, bytes);
                }
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP parameter {parameter} read failed: {error}"),
                    )
                }
            }
        }
        let mut paged = Vec::<(u32, Vec<u8>)>::with_capacity(paged_merged.len());
        for (dialect, start, end) in paged_merged {
            let result = if route.is_empty() {
                pci.recall_paged_method(unit, start, (end - start) as usize, dialect)
                    .await
            } else {
                pci.recall_paged_method_routed(&route, unit, start, (end - start) as usize, dialect)
                    .await
            };
            match result {
                Ok(bytes) => paged.push((start, bytes)),
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP paged read failed: {error}"),
                    )
                }
            }
        }
        let mut memory = Vec::<(u32, Vec<u8>)>::with_capacity(merged.len());
        for (dialect, start, end) in merged {
            let mut bytes = Vec::with_capacity((end - start) as usize);
            while bytes.len() < (end - start) as usize {
                let address = start + bytes.len() as u32;
                let count = ((end - address) as usize).min(65_536);
                let result = if route.is_empty() {
                    pci.read_oem_memory(unit, address, count, dialect).await
                } else {
                    pci.read_oem_memory_routed(&route, unit, address, count, dialect)
                        .await
                };
                match result {
                    Ok(chunk) => bytes.extend(chunk),
                    Err(error) => {
                        return err(
                            tag,
                            502,
                            &format!("502 Physical PP memory read failed: {error}"),
                        )
                    }
                }
            }
            memory.push((start, bytes));
        }
        let mut goc = Vec::<(GocProgramming, u32, Vec<u8>)>::with_capacity(goc_merged.len());
        for (dialect, start, end) in goc_merged {
            let result = if route.is_empty() {
                pci.read_goc_memory(unit, start, (end - start) as usize, dialect)
                    .await
            } else {
                pci.read_goc_memory_routed(&route, unit, start, (end - start) as usize, dialect)
                    .await
            };
            match result {
                Ok(bytes) => goc.push((dialect, start, bytes)),
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP GOC read failed: {error}"),
                    )
                }
            }
        }

        let mut params = HashMap::with_capacity(layouts.len());
        let mut raw = vec![None; 2048];
        for (param, layout) in layouts {
            let data = match layout.transfer {
                unitspec::ParameterTransfer::Recall { parameter, count } => {
                    &recalled[&parameter][..count]
                }
                unitspec::ParameterTransfer::Paged { address, count } => {
                    let Some((start, bytes)) = paged.iter().find(|(start, bytes)| {
                        address >= *start
                            && u64::from(address) + count as u64
                                <= u64::from(*start) + bytes.len() as u64
                    }) else {
                        return err(tag, 500, "500 Physical PP paged plan was incomplete");
                    };
                    let offset = (address - *start) as usize;
                    &bytes[offset..offset + count]
                }
                unitspec::ParameterTransfer::Memory { address, count } => {
                    let Some((start, bytes)) = memory.iter().find(|(start, bytes)| {
                        address >= *start
                            && u64::from(address) + count as u64
                                <= u64::from(*start) + bytes.len() as u64
                    }) else {
                        return err(tag, 500, "500 Physical PP memory plan was incomplete");
                    };
                    let offset = (address - *start) as usize;
                    &bytes[offset..offset + count]
                }
                unitspec::ParameterTransfer::GocMemory { address, count } => {
                    let Some(dialect) = goc_programming(param) else {
                        return err(tag, 502, "502 GOC parameter has no programming dialect");
                    };
                    let Some((_, start, bytes)) = goc.iter().find(|(candidate, start, bytes)| {
                        *candidate == dialect
                            && address >= *start
                            && u64::from(address) + count as u64
                                <= u64::from(*start) + bytes.len() as u64
                    }) else {
                        return err(tag, 500, "500 Physical PP GOC plan was incomplete");
                    };
                    let offset = (address - *start) as usize;
                    &bytes[offset..offset + count]
                }
            };
            let (logical_start, logical_count) = layout.logical_range();
            let logical_end = logical_start + logical_count;
            if raw.len() < logical_end {
                raw.resize(logical_end, None);
            }
            for (offset, byte) in data.iter().copied().enumerate() {
                raw[logical_start + offset] = Some(byte);
            }
            let value = match layout.decode(param, data) {
                Ok(value) => value,
                Err(error) => return err(tag, 502, &format!("502 {error}")),
            };
            params.insert(param.name.clone(), value);
        }

        let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
            return err(
                tag,
                408,
                "408 Physical PP load invalidated by PCI reconnect",
            );
        };
        let mut model = self.model.lock().await;
        let lock_held = model.locks.contains_key(&session_lock);
        let Some(session) = model.sessions.get_mut(&session_name) else {
            return err(
                tag,
                409,
                "409 Programming session ended during physical load",
            );
        };
        if session.lock != session_lock
            || !lock_held
            || !client.sessions.contains(&session_name)
            || *session != expected
        {
            return err(
                tag,
                409,
                "409 Programming session changed during physical load",
            );
        }
        let source = format!("//{project}/{network}/p/{unit}");
        session.physical_load = PpPhysicalLoadState::Loaded(PpLoadedPhysicalIdentity {
            unit_type: unit_type.clone(),
            firmware: firmware.clone(),
            source: source.clone(),
            pci_generation,
        });
        session.source = Some(source);
        session.unit_type = Some(unit_type);
        session.firmware = Some(firmware);
        session.catalog_number = None;
        session.params = params;
        session.dirty.clear();
        session.raw = raw.clone();
        session.raw_unit = raw;
        session.raw_changed.clear();
        observation.committed = Some(session.clone());
        ok(tag, vec![], "200 OK")
    }

    async fn pp_save_physical(&self, client: &ClientState, tag: &str, words: &[&str]) -> Response {
        const MAX_PARAMETERS: usize = 4096;
        const MAX_UNIQUE_BYTES: usize = 1024 * 1024;

        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Space {
            Standard,
            Paged,
            Ncc,
            Memory,
            Giu,
            Sgiu,
            Dali,
            Goc,
            GocByt,
            Goc2,
        }
        struct Pending<'a> {
            param: &'a unitspec::SpecParam,
            layout: unitspec::ParameterLayout,
            value: String,
            space: Space,
            start: u32,
            end: u32,
            locked: bool,
        }
        struct Region {
            space: Space,
            start: u32,
            original: Vec<u8>,
            modified: Vec<u8>,
        }

        let _commands = self.commands.lock().await;
        let save_to_source = words
            .get(1)
            .is_some_and(|verb| verb.eq_ignore_ascii_case("SAVE_TO_SOURCE"));
        if (save_to_source && words.len() < 3) || (!save_to_source && words.len() < 4) {
            return err(tag, 400, "400 PP SAVE requires a session and destination");
        }
        // Validate captured LOAD provenance before clearing it. Even a
        // same-source SAVE may stop after an uncertain write, so no later
        // INFO may present the preceding LOAD as its resulting image.
        let loaded_identity = {
            let (generation, pci) = self.current_pci_epoch().await;
            let guard = self.pci_commit_guard(generation, &pci).await;
            let mut model = self.model.lock().await;
            let Some(session) = model.sessions.get_mut(words[2]) else {
                return err(tag, 404, "404 Session not found");
            };
            if !client.sessions.contains(words[2]) {
                return err(
                    tag,
                    420,
                    "420 Programming object belongs to another connection",
                );
            }
            match &session.physical_load {
                PpPhysicalLoadState::Invalidated => {
                    return err(
                        tag,
                        408,
                        "408 Physical PP loaded identity is invalidated; LOAD again",
                    );
                }
                PpPhysicalLoadState::Loaded(identity) => {
                    let identity = identity.clone();
                    let current = guard.is_some() && identity.pci_generation == generation;
                    session.physical_load = PpPhysicalLoadState::Invalidated;
                    session.physical_load_attempt = self
                        .next_physical_pp_attempt
                        .fetch_add(1, Ordering::Relaxed);
                    if !current {
                        return err(
                            tag,
                            408,
                            "408 Physical PP loaded identity is invalidated; LOAD again",
                        );
                    }
                    Some((identity, session.physical_load_attempt))
                }
                PpPhysicalLoadState::NotPhysical => None,
            }
        };
        let (
            session_name,
            session_lock,
            session_lock_address,
            target,
            expected_type,
            expected_firmware,
            params,
            dirty,
        ) = {
            let model = self.model.lock().await;
            let name = words[2];
            if model.sessions.contains_key(name) && !client.sessions.contains(name) {
                return err(
                    tag,
                    420,
                    "420 Programming object belongs to another connection",
                );
            }
            let Some(session) = model.sessions.get(name) else {
                return err(tag, 404, "404 Session not found");
            };
            let Some(lock_address) = model.locks.get(&session.lock) else {
                return err(tag, 409, "409 Lock not held");
            };
            let target = if save_to_source {
                let Some(source) = session.source.clone() else {
                    return err(tag, 408, "408 Session has no loaded source");
                };
                source
            } else {
                words[3].to_string()
            };
            let Some(unit_type) = session.unit_type.clone() else {
                return err(tag, 408, "408 Session has no unit type");
            };
            let Some(firmware) = session.firmware.clone() else {
                return err(tag, 408, "408 Session has no firmware version");
            };
            (
                session.name.clone(),
                session.lock.clone(),
                lock_address.clone(),
                target,
                unit_type,
                firmware,
                session.params.clone(),
                session.dirty.clone(),
            )
        };
        let Some((project, network, unit)) = Server::split_unit(&target) else {
            return err(tag, 400, "400 Invalid physical unit destination");
        };
        if project != self.project {
            return err(tag, 404, "404 Network is not connected to this service");
        }
        let target = format!("//{project}/{network}/p/{unit}");
        if self.addressed_network(&session_lock_address) != Some(network) {
            return err(
                tag,
                409,
                "409 Session lock does not cover the physical network",
            );
        }
        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical network route unavailable: {error}"),
                    )
                }
            }
        };

        let tag_start = if save_to_source { 3 } else { 4 };
        let tags = words[tag_start..]
            .iter()
            .map(|value| dequote_value(value).to_ascii_lowercase())
            .collect::<HashSet<_>>();
        let spec = {
            let mut model = self.model.lock().await;
            match model.spec_for(&expected_type) {
                Some(spec) => spec,
                None => {
                    return err(
                        tag,
                        502,
                        &format!(
                            "502 No decoded unit specification is configured for {expected_type}"
                        ),
                    )
                }
            }
        };
        let spec_requires_nvm_commit = unitspec::requires_nvm_commit(&spec);
        if !route.is_empty() {
            for param in spec.iter().filter(|param| dirty.contains(&param.name)) {
                if !tags.is_empty()
                    && !param
                        .tags
                        .iter()
                        .any(|candidate| tags.contains(&candidate.to_ascii_lowercase()))
                {
                    continue;
                }
                let protection = save_protection(param);
                if matches!(protection.as_str(), "factory" | "special") {
                    continue;
                }
                let mut method = param
                    .get("ProgramMethod")
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if method.is_empty() {
                    method = "direct".to_string();
                }
                let layout = match unitspec::ParameterLayout::for_param(param) {
                    Ok(layout) => layout,
                    Err(error) => return err(tag, 502, &format!("502 {error}")),
                };
                let locked = protection == "lock";
                let routed_supported = match layout.transfer {
                    unitspec::ParameterTransfer::Recall { .. } => matches!(
                        method.as_str(),
                        "direct" | "giu" | "sgiu" | "dali" | "goc" | "gocbyt" | "goc2"
                    ),
                    unitspec::ParameterTransfer::Paged { .. } => {
                        matches!(method.as_str(), "paged" | "ncc")
                    }
                    unitspec::ParameterTransfer::Memory { .. } => {
                        !locked && matches!(method.as_str(), "edlt" | "giu" | "sgiu" | "dali")
                    }
                    unitspec::ParameterTransfer::GocMemory { .. } => {
                        !locked && matches!(method.as_str(), "goc" | "gocbyt" | "goc2")
                    }
                };
                if !routed_supported || !matches!(protection.as_str(), "none" | "checksum" | "lock")
                {
                    return err(
                        tag,
                        502,
                        "502 Routed PP SAVE does not support this program-method/layout/protection combination",
                    );
                }
            }
        }
        let requires_nvm_commit = spec_requires_nvm_commit;
        let (pci_generation, pci) = self.current_pci_epoch().await;
        if loaded_identity
            .as_ref()
            .is_some_and(|loaded| loaded.0.pci_generation != pci_generation || !pci.is_connected())
        {
            return err(
                tag,
                408,
                "408 Physical PP loaded identity is invalidated; LOAD again",
            );
        }

        let live_type = match if route.is_empty() {
            pci.identify_first(unit, 1).await
        } else {
            pci.identify_first_routed_once(&route, unit, 1).await
        } {
            Ok(Some(bytes)) => match identity_text(&bytes, "unit type") {
                Ok(value) => value,
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP identity failed: {error}"),
                    )
                }
            },
            Ok(None) => return err(tag, 401, "401 Physical unit did not answer IDENTIFY"),
            Err(error) => {
                return err(
                    tag,
                    502,
                    &format!("502 Physical PP identity failed: {error}"),
                )
            }
        };
        let live_firmware = match if route.is_empty() {
            pci.identify_first(unit, 2).await
        } else {
            pci.identify_first_routed_once(&route, unit, 2).await
        } {
            Ok(Some(bytes)) => match identity_text(&bytes, "firmware version") {
                Ok(value) => value,
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP identity failed: {error}"),
                    )
                }
            },
            Ok(None) => return err(tag, 408, "408 Physical unit provided no firmware identity"),
            Err(error) => {
                return err(
                    tag,
                    502,
                    &format!("502 Physical PP identity failed: {error}"),
                )
            }
        };
        if live_type != expected_type || live_firmware != expected_firmware {
            return err(
                tag,
                409,
                "409 Physical destination identity does not match the programming session",
            );
        }

        let mut pending = Vec::new();
        let mut cleared = HashSet::new();
        for name in &dirty {
            if !spec.iter().any(|candidate| candidate.name == *name) {
                return err(
                    tag,
                    502,
                    &format!("502 No schema exists for parameter {name:?}"),
                );
            }
        }
        // Unit-spec order is significant when several logical parameters
        // share one physical byte. Never let HashSet iteration choose which
        // staged value is applied last.
        for param in spec.iter().filter(|param| dirty.contains(&param.name)) {
            let name = &param.name;
            if !tags.is_empty()
                && !param
                    .tags
                    .iter()
                    .any(|candidate| tags.contains(&candidate.to_ascii_lowercase()))
            {
                continue;
            }
            let protection = save_protection(param);
            if matches!(protection.as_str(), "factory" | "special") {
                cleared.insert(name.clone());
                continue;
            }
            if !matches!(protection.as_str(), "none" | "checksum" | "lock") {
                return err(
                    tag,
                    502,
                    &format!("502 Unsupported protection {protection:?} for {name:?}"),
                );
            }
            let layout = match unitspec::ParameterLayout::for_param(param) {
                Ok(layout) => layout,
                Err(error) => return err(tag, 502, &format!("502 {error}")),
            };
            let mut method = param
                .get("ProgramMethod")
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if method.is_empty() {
                method = "direct".to_string();
            }
            let locked = protection == "lock";
            let (space, start, count) = match layout.transfer {
                unitspec::ParameterTransfer::Recall { parameter, count }
                    if matches!(
                        method.as_str(),
                        "direct" | "giu" | "sgiu" | "dali" | "goc" | "gocbyt" | "goc2"
                    ) =>
                {
                    (Space::Standard, u32::from(parameter), count)
                }
                unitspec::ParameterTransfer::Paged { address, count } if method == "paged" => {
                    (Space::Paged, address, count)
                }
                unitspec::ParameterTransfer::Paged { address, count } if method == "ncc" => {
                    (Space::Ncc, address, count)
                }
                unitspec::ParameterTransfer::Memory { address, count }
                    if method == "edlt" && !locked =>
                {
                    (Space::Memory, address, count)
                }
                unitspec::ParameterTransfer::Memory { address, count }
                    if method == "giu" && !locked =>
                {
                    (Space::Giu, address, count)
                }
                unitspec::ParameterTransfer::Memory { address, count }
                    if method == "sgiu" && !locked =>
                {
                    (Space::Sgiu, address, count)
                }
                unitspec::ParameterTransfer::Memory { address, count }
                    if method == "dali" && !locked =>
                {
                    (Space::Dali, address, count)
                }
                unitspec::ParameterTransfer::GocMemory { address, count }
                    if method == "goc" && !locked =>
                {
                    (Space::Goc, address, count)
                }
                unitspec::ParameterTransfer::GocMemory { address, count }
                    if method == "gocbyt" && !locked =>
                {
                    (Space::GocByt, address, count)
                }
                unitspec::ParameterTransfer::GocMemory { address, count }
                    if method == "goc2" && !locked =>
                {
                    (Space::Goc2, address, count)
                }
                _ => {
                    return err(
                        tag,
                        502,
                        &format!("502 Unsupported program method {method:?} for {name:?}"),
                    )
                }
            };
            let Some(value) = params.get(name).cloned() else {
                return err(
                    tag,
                    502,
                    &format!("502 No staged value exists for {name:?}"),
                );
            };
            pending.push(Pending {
                param,
                layout,
                value,
                space,
                start,
                end: start + count as u32,
                locked,
            });
            cleared.insert(name.clone());
        }
        if pending.len() > MAX_PARAMETERS {
            return err(tag, 502, "502 PP save exceeds the parameter limit");
        }

        let mut ranges = pending
            .iter()
            .map(|item| (item.space, item.start, item.end))
            .collect::<Vec<_>>();
        ranges.sort_unstable();
        let mut merged = Vec::<(Space, u32, u32)>::new();
        for (space, start, end) in ranges {
            if let Some(last) = merged.last_mut() {
                if last.0 == space && start <= last.2 {
                    last.2 = last.2.max(end);
                    continue;
                }
            }
            merged.push((space, start, end));
        }
        let unique_bytes = merged
            .iter()
            .map(|(_, start, end)| (*end - *start) as usize)
            .sum::<usize>();
        if unique_bytes > MAX_UNIQUE_BYTES {
            return err(tag, 502, "502 PP save exceeds the transfer limit");
        }
        let mut regions = Vec::with_capacity(merged.len());
        for (space, start, end) in merged {
            let count = (end - start) as usize;
            let original = match space {
                Space::Standard if count <= u8::MAX as usize && end <= 256 => {
                    if route.is_empty() {
                        pci.recall_direct_parameter(unit, start as u8, count).await
                    } else {
                        pci.recall_direct_parameter_routed(&route, unit, start as u8, count)
                            .await
                    }
                }
                Space::Standard => return err(tag, 502, "502 Standard PP save range is too large"),
                Space::Paged | Space::Ncc => {
                    let dialect = if space == Space::Ncc {
                        PagedProgramming::Ncc
                    } else {
                        PagedProgramming::Paged
                    };
                    if route.is_empty() {
                        pci.recall_paged_method(unit, start, count, dialect).await
                    } else {
                        pci.recall_paged_method_routed(&route, unit, start, count, dialect)
                            .await
                    }
                }
                Space::Memory | Space::Giu | Space::Sgiu | Space::Dali => {
                    let dialect = match space {
                        Space::Giu => OemProgramming::Giu,
                        Space::Sgiu => OemProgramming::Sgiu,
                        Space::Dali => OemProgramming::Dali,
                        _ => OemProgramming::Edlt,
                    };
                    if route.is_empty() {
                        pci.read_oem_memory(unit, start, count, dialect).await
                    } else {
                        pci.read_oem_memory_routed(&route, unit, start, count, dialect)
                            .await
                    }
                }
                Space::Goc => {
                    if route.is_empty() {
                        pci.read_goc_memory(unit, start, count, GocProgramming::Goc)
                            .await
                    } else {
                        pci.read_goc_memory_routed(&route, unit, start, count, GocProgramming::Goc)
                            .await
                    }
                }
                Space::GocByt => {
                    if route.is_empty() {
                        pci.read_goc_memory(unit, start, count, GocProgramming::GocByt)
                            .await
                    } else {
                        pci.read_goc_memory_routed(
                            &route,
                            unit,
                            start,
                            count,
                            GocProgramming::GocByt,
                        )
                        .await
                    }
                }
                Space::Goc2 => {
                    if route.is_empty() {
                        pci.read_goc_memory(unit, start, count, GocProgramming::Goc2)
                            .await
                    } else {
                        pci.read_goc_memory_routed(&route, unit, start, count, GocProgramming::Goc2)
                            .await
                    }
                }
            };
            let original = match original {
                Ok(bytes) => bytes,
                Err(error) => {
                    return err(
                        tag,
                        502,
                        &format!("502 Physical PP pre-read failed: {error}"),
                    )
                }
            };
            regions.push(Region {
                space,
                start,
                modified: original.clone(),
                original,
            });
        }
        let mut wrote_any = false;
        let mut confirmed: u32 = 0;
        for item in &pending {
            let Some(region) = regions.iter_mut().find(|region| {
                region.space == item.space
                    && item.start >= region.start
                    && item.end <= region.start + region.modified.len() as u32
            }) else {
                return err(tag, 500, "500 Physical PP save plan was incomplete");
            };
            let offset = (item.start - region.start) as usize;
            let count = (item.end - item.start) as usize;
            if let Err(error) = item.layout.encode_into(
                item.param,
                &item.value,
                &mut region.modified[offset..offset + count],
            ) {
                return err(tag, 502, &format!("502 {error}"));
            }
        }

        for item in &pending {
            let Some(region) = regions.iter().find(|region| {
                region.space == item.space
                    && item.start >= region.start
                    && item.end <= region.start + region.modified.len() as u32
            }) else {
                return err(tag, 500, "500 Physical PP save plan was incomplete");
            };
            let offset = (item.start - region.start) as usize;
            let count = (item.end - item.start) as usize;
            let original = &region.original[offset..offset + count];
            let modified = &region.modified[offset..offset + count];
            if modified == original {
                continue;
            }
            let result = match item.space {
                Space::Standard if item.locked => {
                    if route.is_empty() {
                        pci.store_locked_parameter_verified(unit, item.start as u8, modified)
                            .await
                    } else {
                        pci.store_locked_parameter_verified_routed(
                            &route,
                            unit,
                            item.start as u8,
                            modified,
                        )
                        .await
                    }
                }
                Space::Standard => {
                    if route.is_empty() {
                        pci.store_parameter_verified(unit, item.start as u8, modified)
                            .await
                    } else {
                        pci.store_parameter_verified_routed(
                            &route,
                            unit,
                            item.start as u8,
                            modified,
                        )
                        .await
                    }
                }
                Space::Paged | Space::Ncc => {
                    let dialect = if item.space == Space::Ncc {
                        PagedProgramming::Ncc
                    } else {
                        PagedProgramming::Paged
                    };
                    if route.is_empty() {
                        pci.store_paged_method_verified(
                            unit,
                            item.start,
                            modified,
                            item.locked,
                            dialect,
                        )
                        .await
                    } else {
                        pci.store_paged_method_verified_routed(
                            &route,
                            unit,
                            item.start,
                            modified,
                            item.locked,
                            dialect,
                        )
                        .await
                    }
                }
                Space::Memory => {
                    if route.is_empty() {
                        pci.write_memory_verified(unit, item.start, modified).await
                    } else {
                        pci.write_memory_verified_routed(&route, unit, item.start, modified)
                            .await
                    }
                }
                Space::Giu => {
                    if route.is_empty() {
                        pci.write_giu_memory_verified(unit, item.start, modified)
                            .await
                    } else {
                        pci.write_giu_memory_verified_routed(&route, unit, item.start, modified)
                            .await
                    }
                }
                Space::Sgiu => {
                    if route.is_empty() {
                        pci.write_sgiu_memory_verified(unit, item.start, modified)
                            .await
                    } else {
                        pci.write_sgiu_memory_verified_routed(&route, unit, item.start, modified)
                            .await
                    }
                }
                Space::Dali => {
                    if route.is_empty() {
                        pci.write_dali_memory_verified(unit, item.start, modified)
                            .await
                    } else {
                        pci.write_dali_memory_verified_routed(&route, unit, item.start, modified)
                            .await
                    }
                }
                Space::Goc => {
                    if route.is_empty() {
                        pci.write_goc_memory_verified(
                            unit,
                            item.start,
                            modified,
                            GocProgramming::Goc,
                        )
                        .await
                    } else {
                        pci.write_goc_memory_verified_routed(
                            &route,
                            unit,
                            item.start,
                            modified,
                            GocProgramming::Goc,
                        )
                        .await
                    }
                }
                Space::GocByt => {
                    if route.is_empty() {
                        pci.write_goc_memory_verified(
                            unit,
                            item.start,
                            modified,
                            GocProgramming::GocByt,
                        )
                        .await
                    } else {
                        pci.write_goc_memory_verified_routed(
                            &route,
                            unit,
                            item.start,
                            modified,
                            GocProgramming::GocByt,
                        )
                        .await
                    }
                }
                Space::Goc2 => {
                    if route.is_empty() {
                        pci.write_goc_memory_verified(
                            unit,
                            item.start,
                            modified,
                            GocProgramming::Goc2,
                        )
                        .await
                    } else {
                        pci.write_goc_memory_verified_routed(
                            &route,
                            unit,
                            item.start,
                            modified,
                            GocProgramming::Goc2,
                        )
                        .await
                    }
                }
            };
            if let Err(error) = result {
                return err(
                    tag,
                    502,
                    &format!(
                        "502 Physical PP save failed after {confirmed} confirmed write(s): {error}"
                    ),
                );
            }
            wrote_any = true;
            confirmed += 1;
        }
        if wrote_any && requires_nvm_commit {
            let result = if route.is_empty() {
                pci.save_to_nvm(unit).await
            } else {
                pci.save_to_nvm_routed(&route, unit).await
            };
            if let Err(error) = result {
                return err(
                    tag,
                    502,
                    &format!(
                        "502 Physical PP Save-to-NVM failed after {confirmed} confirmed write(s): {error}"
                    ),
                );
            }
        }

        let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
            return err(
                tag,
                408,
                "408 Physical PP save invalidated by PCI reconnect",
            );
        };
        let mut model = self.model.lock().await;
        let lock_held = model.locks.contains_key(&session_lock);
        let Some(session) = model.sessions.get_mut(&session_name) else {
            return err(
                tag,
                409,
                "409 Programming session ended during physical save",
            );
        };
        if session.lock != session_lock
            || !lock_held
            || !client.sessions.contains(&session_name)
            || loaded_identity
                .as_ref()
                .is_some_and(|(_, attempt)| session.physical_load_attempt != *attempt)
        {
            return err(
                tag,
                409,
                "409 Programming session changed during physical save",
            );
        }
        // A confirmed same-source save may retain the original LOAD identity
        // provenance. Never assign that stamp to a different destination, a
        // replaced session, or an uncertain save result.
        if let Some((identity, attempt)) = loaded_identity {
            if session.physical_load_attempt == attempt
                && identity.source == target
                && session.physical_load == PpPhysicalLoadState::Invalidated
                && session.source.as_deref() == Some(identity.source.as_str())
                && session.unit_type.as_deref() == Some(identity.unit_type.as_str())
                && session.firmware.as_deref() == Some(identity.firmware.as_str())
            {
                session.physical_load = PpPhysicalLoadState::Loaded(identity);
            }
        }
        session.source = Some(target);
        session.dirty.retain(|name| !cleared.contains(name));
        for parameter in &spec {
            if !cleared.contains(&parameter.name) {
                continue;
            }
            if let Ok(layout) = unitspec::ParameterLayout::for_param(parameter) {
                let (start, count) = layout.logical_range();
                for address in start..start.saturating_add(count) {
                    session.raw_changed.remove(&address);
                    if address < session.raw.len() {
                        if session.raw_unit.len() <= address {
                            session.raw_unit.resize(address + 1, None);
                        }
                        session.raw_unit[address] = session.raw[address];
                    }
                }
            }
        }
        // Bare 200 covers the tag-selected subset only: tag-filtered params
        // stay dirty for a later matching-tags SAVE, discoverable via dirty.
        ok(tag, vec![], "200 OK")
    }

    async fn lighting(self: &Arc<Self>, client: &ClientState, line: &str, tag: &str) -> Response {
        let _commands = self.commands.lock().await;
        let (response, event) = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.drain_events();
            // STOP is valid even if no brightness was observed. Seed only
            // the disposable validation model; this is never a live level.
            if let Ok(command) = parse_command(line) {
                let parts: Vec<_> = command.body.split_whitespace().collect();
                let index = if parts
                    .first()
                    .is_some_and(|s| s.eq_ignore_ascii_case("TERMINATERAMP"))
                {
                    Some(1)
                } else if parts
                    .first()
                    .is_some_and(|s| s.eq_ignore_ascii_case("LIGHTING"))
                    && parts.get(1).is_some_and(|s| {
                        s.eq_ignore_ascii_case("STOP") || s.eq_ignore_ascii_case("TERMINATERAMP")
                    })
                {
                    Some(2)
                } else {
                    None
                };
                if let Some((network, app, group)) = index
                    .and_then(|i| parts.get(i))
                    .and_then(|a| staged.qualify_group(a))
                    .and_then(|a| self.addressed_group(&a))
                {
                    if let Some(net) = staged
                        .projects
                        .get_mut(&self.project)
                        .and_then(|p| p.networks.get_mut(&network))
                    {
                        net.levels.entry((app, group)).or_insert(0);
                    }
                }
            }
            let response = staged.handle(line);
            let event = staged
                .drain_events()
                .into_iter()
                .find(|e| e.starts_with("#e# lighting "));
            (response, event)
        };
        if response.status >= 400 {
            return response;
        }
        let Some(event) = event else {
            return err(tag, 408, "408 No live group state available");
        };
        let words: Vec<_> = event.split_whitespace().collect();
        let Some((network, app, group)) = self.addressed_group(words[2]) else {
            return err(tag, 404, "404 Network is not connected to this service");
        };
        if !(48..=95).contains(&app) {
            return err(tag, 400, "400 Not a lighting application");
        }
        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(
                        tag,
                        408,
                        &format!("408 Physical application route unavailable: {error}"),
                    )
                }
            }
        };
        let sal = match words[3] {
            "ON" => Sal::LightingOn {
                application: app,
                group_address: group,
            },
            "OFF" => Sal::LightingOff {
                application: app,
                group_address: group,
            },
            "RAMP" => Sal::LightingRamp {
                application: app,
                group_address: group,
                level: words[4].parse().unwrap(),
                duration: words[5].parse().unwrap(),
            },
            "STOP" => Sal::LightingTerminateRamp {
                application: app,
                group_address: group,
            },
            _ => return err(tag, 502, "502 Unsupported lighting operation"),
        };
        // A status request immediately after a timed ramp can report an
        // intermediate level. Ask again after the encoded C-Bus ramp duration
        // (which is snapped up to the native rate table), with a small margin
        // for the final level to be available on the bus. Only a received
        // report may populate the live cache.
        let final_readback_delay = match &sal {
            Sal::LightingRamp { duration, .. } if *duration > 0 => {
                let rate = duration_to_ramp_rate(i64::from(*duration));
                let snapped = ramp_rate_to_duration(rate)
                    .expect("duration_to_ramp_rate always selects a native ramp rate");
                Some(Duration::from_secs(u64::from(snapped)) + Duration::from_millis(500))
            }
            _ => None,
        };
        let (pci_generation, pci) = self.current_pci_epoch().await;
        // The previous observation predates this command. Invalidate it before
        // sending so a report arriving ahead of the confirmation is retained.
        if self
            .invalidate_level_for_epoch(pci_generation, &pci, network, app, group)
            .await
            .is_err()
        {
            return err(
                tag,
                408,
                "408 Lighting delivery invalidated by PCI reconnect",
            );
        }
        let delivered = if route.is_empty() {
            pci.send_confirmed(&Packet::PointToMultipoint {
                meta: Meta::new(true, 0),
                application: app,
                sals: vec![sal],
            })
            .await
        } else {
            pci.send_routed_application_confirmed_once(&route, sal)
                .await
        };
        match delivered {
            Ok(()) => {
                let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                    return err(
                        tag,
                        408,
                        "408 Lighting delivery invalidated by PCI reconnect",
                    );
                };
                let _ = self.events.send(event);
                if route.is_empty() {
                    // Queue the existing direct physical readback. There is no
                    // retained routed status-reply contract for these commands,
                    // so a bridged confirmation does not invent one.
                    // Replace only this group's pending final ramp read. A
                    // different group in the same block can have a distinct
                    // completion deadline and must retain its final read.
                    let key = (app, group);
                    let mut pending = self.pending_lighting_ramps.lock().await;
                    if let Some((_, cancel)) = pending.remove(&key) {
                        let _ = cancel.send(());
                    }
                    let mut cancellation = final_readback_delay.map(|_| {
                        let id = self
                            .next_lighting_ramp_timer
                            .fetch_add(1, Ordering::Relaxed);
                        let (sender, receiver) = oneshot::channel();
                        pending.insert(key, (id, sender));
                        (id, receiver)
                    });
                    drop(pending);
                    let service = Arc::clone(self);
                    tokio::spawn(async move {
                        let final_at =
                            final_readback_delay.map(|delay| tokio::time::Instant::now() + delay);
                        if let Some(generation_guard) =
                            service.pci_commit_guard(pci_generation, &pci).await
                        {
                            // The flow controller may wait for a stalled CNI
                            // write. Do not hold the replacement gate across
                            // it. A replacement racing after this check can
                            // receive only a read on the old captured PCI.
                            drop(generation_guard);
                            let _ = pci.request_status(group & 0xe0, app, true).await;
                            if let (Some(final_at), Some((_, receiver))) =
                                (final_at, cancellation.as_mut())
                            {
                                tokio::select! {
                                    _ = tokio::time::sleep_until(final_at) => {
                                        if let Some(generation_guard) =
                                            service.pci_commit_guard(pci_generation, &pci).await
                                        {
                                            drop(generation_guard);
                                            let _ = pci.request_status(group & 0xe0, app, true).await;
                                        }
                                    }
                                    _ = receiver => {}
                                }
                            }
                        }
                        if let Some((id, _)) = cancellation {
                            let mut pending = service.pending_lighting_ramps.lock().await;
                            if pending.get(&key).is_some_and(|(current, _)| *current == id) {
                                pending.remove(&key);
                            }
                        }
                    });
                }
                response
            }
            Err(e) => err(tag, 502, &format!("502 Lighting delivery failed: {e}")),
        }
    }

    async fn scene(&self, client: &ClientState, line: &str, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        let (response, snapshot) = {
            let mut model = self.model.lock().await;
            model.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));

            // Let the compatibility model own the command grammar and the
            // native 401 response for an unknown scene. RECORD must use only
            // genuine observations from this service's configured network.
            if words.len() == 4 && words[1].eq_ignore_ascii_case("RECORD") {
                let key = format!("{}/{}", words[2], words[3]);
                let snapshot = model
                    .projects
                    .get(&self.project)
                    .and_then(|project| project.networks.get(&self.network))
                    .map(|network| {
                        let mut values = network
                            .levels
                            .iter()
                            .filter(|((application, _), _)| (48..=95).contains(application))
                            .map(|((application, group), level)| {
                                (
                                    format!(
                                        "//{}/{}/{application}/{group}",
                                        self.project, self.network
                                    ),
                                    *level,
                                )
                            })
                            .collect::<Vec<_>>();
                        values.sort();
                        values
                    })
                    .unwrap_or_default();
                let before = model.scene_snapshots.insert(key.clone(), snapshot);
                let database = Database::from_server(&model);
                if let Err(error) = database.save(&self.state_path) {
                    tracing::error!("C-Gate scene commit failed: {error}");
                    if repository_io::commit_applied(&error) {
                        return repository_uncertain(tag);
                    }
                    if let Some(before) = before {
                        model.scene_snapshots.insert(key, before);
                    } else {
                        model.scene_snapshots.remove(&key);
                    }
                    return err(tag, 500, "500 Database commit failed; scene not recorded");
                }
                (ok(tag, vec![], "200 OK."), None)
            } else {
                let mut staged = model.clone();
                staged.current = model.current.clone();
                let response = staged.handle(line);
                let snapshot = if response.status < 400
                    && words.len() == 4
                    && words[1].eq_ignore_ascii_case("PLAY")
                {
                    model
                        .scene_snapshots
                        .get(&format!("{}/{}", words[2], words[3]))
                        .cloned()
                } else {
                    None
                };
                (response, snapshot)
            }
        };
        if response.status >= 400
            || words
                .get(1)
                .is_some_and(|word| word.eq_ignore_ascii_case("RECORD"))
        {
            return response;
        }
        let Some(snapshot) = snapshot else {
            return response;
        };

        let mut actions = Vec::with_capacity(snapshot.len());
        for (address, level) in snapshot {
            let Some((network, application, group)) = self.addressed_group(&address) else {
                return err(
                    tag,
                    409,
                    "409 Scene contains an address outside this network",
                );
            };
            if !(48..=95).contains(&application) {
                return err(tag, 409, "409 Scene contains a non-lighting address");
            }
            actions.push((address, network, application, group, level));
        }

        // Resolve every target before the first physical write.  A scene may
        // contain direct and bridged groups, but an invalid topology must not
        // leave a partially executed scene merely because it appeared later
        // in the persisted snapshot.
        let mut routes = HashMap::<u8, Vec<u8>>::new();
        for (_, network, _, _, _) in &actions {
            if *network != self.network && !routes.contains_key(network) {
                let route = match self.route_to_network(*network).await {
                    Ok(route) => route,
                    Err(error) => {
                        return err(
                            tag,
                            408,
                            &format!("408 Scene route unavailable before delivery: {error}"),
                        )
                    }
                };
                routes.insert(*network, route);
            }
        }

        let (pci_generation, pci) = self.current_pci_epoch().await;
        let total = actions.len();
        let mut status_blocks = HashSet::new();
        for (delivered, (address, network, application, group, level)) in
            actions.into_iter().enumerate()
        {
            if self
                .invalidate_level_for_epoch(pci_generation, &pci, network, application, group)
                .await
                .is_err()
            {
                return err(
                    tag,
                    408,
                    &format!(
                        "408 Scene delivery invalidated by PCI reconnect after {delivered} of {total} actions"
                    ),
                );
            }
            let sal = Sal::LightingRamp {
                application,
                group_address: group,
                level,
                duration: 0,
            };
            let result = if network == self.network {
                pci.send_confirmed(&Packet::PointToMultipoint {
                    meta: Meta::new(true, 0),
                    application,
                    sals: vec![sal],
                })
                .await
            } else {
                pci.send_routed_application_confirmed_once(
                    routes
                        .get(&network)
                        .expect("all routed scene targets were preflighted"),
                    sal,
                )
                .await
            };
            if let Err(error) = result {
                return err(
                    tag,
                    502,
                    &format!(
                        "502 Scene delivery failed after {delivered} of {total} actions: {error}"
                    ),
                );
            }
            let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                return err(
                    tag,
                    408,
                    &format!(
                        "408 Scene delivery invalidated by PCI reconnect after {} of {total} actions",
                        delivered + 1
                    ),
                );
            };
            if network == self.network {
                status_blocks.insert((application, group & 0xe0));
            }
            let _ = self
                .events
                .send(format!("#e# lighting {address} RAMP {level} 0"));
        }
        let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
            return err(
                tag,
                408,
                &format!(
                    "408 Scene delivery invalidated by PCI reconnect after {total} of {total} actions"
                ),
            );
        };
        for (application, block) in status_blocks {
            let pci = pci.clone();
            tokio::spawn(async move {
                let _ = pci.request_status(block, application, true).await;
            });
        }
        response
    }

    fn start_background_job(&self, tag: &str, words: &[&str]) -> Response {
        match words.get(1) {
            None => err(tag, 400, "400 Syntax Error."),
            Some(job) if job.eq_ignore_ascii_case("XmlToSqlTransformJob") => {
                ok(tag, vec![], "200 OK.")
            }
            Some(_) => err(
                tag,
                400,
                "400 Syntax Error: Invalid parameter : The background job is not defined.",
            ),
        }
    }

    /// nH and nA use different opcodes and limits but share the response layout.
    fn recall_write_enabled(model: &Server) -> bool {
        config_parameter("allow-recall-write")
            .is_some_and(|p| config_global_value(model, p).eq_ignore_ascii_case("yes"))
    }

    async fn unit_byte_command(&self, tag: &str, words: &[&str], verb: &str) -> Response {
        let [_, address, start, rest @ ..] = words else {
            return err(tag, 400, "400 Syntax Error.");
        };
        let offset = match start.strip_prefix('$') {
            Some(hex) => i32::from_str_radix(hex, 16),
            None => start.parse(),
        };
        let (Ok(offset), Ok(count)) = (offset, rest.first().unwrap_or(&"1").parse::<i32>()) else {
            return err(tag, 400, "400 Syntax Error.");
        };
        let limit = if verb == "GETSTATUS" { 16 } else { 8 };
        if !(1..=limit).contains(&count) || !(0..=256 - count).contains(&offset) {
            return err(tag, 405, "405 Parameter out of range.");
        }
        let data = match self
            .read_bytes(tag, address, verb, offset as u8, count as u8)
            .await
        {
            Ok(data) => data,
            Err(response) => return response,
        };
        let values = data
            .iter()
            .map(|byte| format!("${byte:x}({byte})"))
            .collect::<Vec<_>>()
            .join(",");
        let (project, net, unit) = Server::split_unit(address).unwrap();
        err(
            tag,
            300,
            &format!(
                "300 //{project}/{net}/p/{unit}: {}={values}",
                verb.to_ascii_lowercase()
            ),
        )
    }

    async fn read_bytes(
        &self,
        tag: &str,
        address: &str,
        verb: &str,
        offset: u8,
        count: u8,
    ) -> Result<Vec<u8>, Response> {
        let Some((project, net, unit)) = Server::split_unit(address) else {
            return Err(err(tag, 401, "401 Bad object or device ID."));
        };
        let target = format!("//{project}/{net}/p/{unit}");
        {
            let model = self.model.lock().await;
            if project != self.project
                || !target.eq_ignore_ascii_case(address)
                || !model.unit_anywhere(&target)
            {
                return Err(err(tag, 401, "401 Bad object or device ID."));
            }
            if !matches!(
                model.projects[&project].networks[&net].state,
                NetworkState::Open | NetworkState::Ok
            ) {
                return Err(err(tag, 521, "521 Unit unavailable."));
            }
        }
        let Ok(route) = self.route_to_network(net).await else {
            return Err(err(tag, 401, "401 Bad object or device ID."));
        };
        let (generation, pci) = self.current_pci_epoch().await;
        let data = if verb == "GETSTATUS" {
            pci.unit_status_bytes(&route, unit, offset, count).await
        } else if route.is_empty() {
            pci.recall_parameter(unit, offset, count as usize).await
        } else {
            pci.recall_parameter_routed(&route, unit, offset, count as usize)
                .await
        };
        let failure = || {
            err(
                tag,
                522,
                if verb == "GETSTATUS" {
                    "522 Unit error: Could not get status bytes"
                } else {
                    "522 Unit error: Could not recall bytes"
                },
            )
        };
        let Some(_guard) = self.pci_commit_guard(generation, &pci).await else {
            return Err(failure());
        };
        data.map_err(|_| failure())
    }

    async fn identify_unit(&self, tag: &str, words: &[&str]) -> Response {
        let Some(address) = words.get(1).copied() else {
            return err(tag, 400, "400 Syntax Error.");
        };
        let not_found = || {
            err(
                tag,
                401,
                &format!("401 Bad object or device ID: {address} (Object not found )"),
            )
        };
        let unavailable = || err(tag, 521, "521 Unit unavailable: Identify failed.");
        let Some((project, network, unit)) = Server::split_unit(address) else {
            return not_found();
        };
        if project != self.project {
            return not_found();
        }
        let field = crate::identify_field(words);
        let (exists, online) = {
            let model = self.model.lock().await;
            let Some(record) = model
                .projects
                .get(&project)
                .and_then(|project| project.networks.get(&network))
            else {
                return not_found();
            };
            (
                record.units.contains_key(&unit) || record.physical.contains_key(&unit),
                matches!(record.state, NetworkState::Open | NetworkState::Ok),
            )
        };
        if !exists {
            return not_found();
        }
        if field == "summary" {
            return crate::identify_response(tag, network, unit, &field, "[not available]");
        }
        if !online {
            return unavailable();
        }
        let attribute = match field.as_str() {
            "manufacturer" => 0,
            "type" => 1,
            "version" => 2,
            _ => return unavailable(),
        };
        let Ok(route) = self.route_to_network(network).await else {
            return unavailable();
        };
        let (generation, pci) = self.current_pci_epoch().await;
        let reply = if route.is_empty() {
            pci.identify_first(unit, attribute).await
        } else {
            pci.identify_first_routed_once(&route, unit, attribute)
                .await
        };
        let Some(_guard) = self.pci_commit_guard(generation, &pci).await else {
            return unavailable();
        };
        let Ok(Some(data)) = reply else {
            return unavailable();
        };
        let Ok(value) = identity_text(&data, &field) else {
            return unavailable();
        };
        if value.chars().any(char::is_control) {
            return unavailable();
        }
        crate::identify_response(tag, network, unit, &field, &value)
    }

    async fn send_literal(&self, client: &ClientState, tag: &str, words: &[&str]) -> Response {
        let (Some(target), Some(_command)) = (words.get(1), words.get(2)) else {
            return err(tag, 400, "400 Syntax Error.");
        };
        let trimmed = target.trim_matches('/');
        let (project, network_text) = match trimmed.split('/').collect::<Vec<_>>().as_slice() {
            [network] => (
                client
                    .current
                    .clone()
                    .unwrap_or_else(|| self.project.clone()),
                *network,
            ),
            [project, network] => ((*project).to_string(), *network),
            _ => return err(tag, 401, "401 Bad object or device ID."),
        };
        let Ok(network) = network_text.parse::<u8>() else {
            return err(tag, 401, "401 Bad object or device ID.");
        };
        let state = {
            let model = self.model.lock().await;
            model
                .projects
                .get(&project)
                .and_then(|project| project.networks.get(&network))
                .map(|network| network.state)
        };
        let Some(state) = state else {
            return err(tag, 401, "401 Bad object or device ID.");
        };
        let lines = if state == NetworkState::Closed {
            vec![format!("524-//{project}/{network}: Command send error")]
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

    async fn do_method(
        self: &Arc<Self>,
        client: &ClientState,
        tag: &str,
        words: &[&str],
    ) -> Response {
        if words.len() < 3 {
            return err(tag, 400, "400 DO requires an object and method");
        }
        let method = words[2].to_ascii_uppercase();
        // Native method levels (`Ch`) were applied before dispatch by
        // `Service::object_access`.
        let response = if matches!(method.as_str(), "ON" | "OFF" | "RAMP" | "TERMINATERAMP") {
            let mut command = vec![method, words[1].to_string()];
            command.extend(words[3..].iter().map(|word| (*word).to_string()));
            let line = format!("[{tag}] {}", command.join(" "));
            self.lighting(client, &line, tag).await
        } else if method == "SYNC" {
            let command = ["NET", "SYNC", words[1]];
            let line = format!("[{tag}] NET SYNC {}", words[1]);
            self.net_sync(client, &line, tag, &command).await
        } else if method == "UNRAVEL" {
            if words.len() != 3 {
                return err(tag, 400, "400 Syntax Error: Too many parameters");
            }
            let command = ["NET", "UNRAVEL", words[1]];
            let line = format!("[{tag}] NET UNRAVEL {}", words[1]);
            self.net_unravel(client, &line, tag, &command).await
        } else if method == "FACTORYDEFAULT" {
            self.factory_default_edlt(client, tag, words).await
        } else if matches!(method.as_str(), "PSYNC" | "QSYNC") {
            if words.len() != 3 {
                return err(tag, 400, "400 Syntax Error: Too many parameters");
            }
            self.psync_unit(tag, words[1]).await
        } else if matches!(
            method.as_str(),
            "READRAWVALUES" | "RESETHARDWARE" | "RECALLOPSTATS" | "RESETOPSTATS" | "MAISYNC"
        ) {
            if words.len() != 3 {
                return err(tag, 400, "400 Syntax Error: Too many parameters");
            }
            self.unit_action_method(tag, words[1], &method).await
        } else {
            return err(tag, 402, "402 Method not supported by object");
        };
        if response.status >= 400 {
            response
        } else {
            Response {
                tag: tag.to_string(),
                lines: response.lines,
                final_text: format!("202 Done: {}", words[1]),
                status: 202,
            }
        }
    }

    /// Validate one recovered Toolkit unit action method (`readrawvalues`,
    /// `ResetHardware`, `RecallOpStats`, `ResetOpStats`, `MAISync`) and return
    /// its native accepted acknowledgement. The model must know the unit on
    /// the configured network; an unknown object remains the native 401.
    async fn unit_action_method(&self, tag: &str, address: &str, method: &str) -> Response {
        let not_found = || {
            err(
                tag,
                401,
                &format!("401 Bad object or device ID: {address} (Unit not found)"),
            )
        };
        let Some((project, network, unit)) = Server::split_unit(address) else {
            return not_found();
        };
        if project != self.project || network != self.network {
            return not_found();
        }
        let exists = {
            let model = self.model.lock().await;
            model
                .projects
                .get(&project)
                .and_then(|project| project.networks.get(&network))
                .is_some_and(|network| {
                    network.units.contains_key(&unit) || network.physical.contains_key(&unit)
                })
        };
        if !exists {
            return not_found();
        }
        if method == "MAISYNC" {
            let (generation, pci) = self.current_pci_epoch().await;
            let reply = pci.identify_first(unit, 0xfe).await;
            let Some(_guard) = self.pci_commit_guard(generation, &pci).await else {
                return err(
                    tag,
                    502,
                    "502 MAISync failed: PCI connection generation changed",
                );
            };
            match reply {
                Ok(Some(data)) if !data.is_empty() => {
                    if let Some(record) = self
                        .model
                        .lock()
                        .await
                        .projects
                        .get_mut(&project)
                        .and_then(|project| project.networks.get_mut(&network))
                        .and_then(|network| network.physical.get_mut(&unit))
                    {
                        record.fields.insert(
                            "ManufacturerCode".into(),
                            data.first().copied().unwrap_or_default().to_string(),
                        );
                    }
                    ok(tag, vec![], "200 OK")
                }
                _ => err(tag, 408, &format!("408 Operation failed: {address} ()")),
            }
        } else {
            // Native C-Gate acknowledges these asynchronous unit actions with
            // the same 202 completion row. ReadRawValues/ResetOpStats/
            // RecallOpStats/ResetHardware have no database mutation here;
            // their physical device effect remains a hardware-acceptance item.
            ok(tag, vec![], "200 OK")
        }
    }

    /// Native `DO unit Psync` for a unit on the directly attached network.
    /// CBus2Unit.m reads IDENTIFY16 (y: BurdenActive is bit 7) and then
    /// IDENTIFY4 (x: NetVoltage byte 9), refreshing whichever succeeds. A
    /// silent unit is native `408 Operation failed: <unit> ()`; a unit never
    /// observed on the bus is `401 ... (Unit not found)`.
    async fn psync_unit(&self, tag: &str, address: &str) -> Response {
        let _commands = self.commands.lock().await;
        let not_found = || {
            err(
                tag,
                401,
                &format!("401 Bad object or device ID: {address} (Unit not found)"),
            )
        };
        let Some((project, network, unit)) = Server::split_unit(address) else {
            return not_found();
        };
        if project != self.project {
            return not_found();
        }
        // Native input-unit classes (CBus2InputUnit.m) skip IDENTIFY16. The
        // class comes from the configured catalogue; without that evidence
        // the CBus2Unit.m order (IDENTIFY16, then IDENTIFY4) is used.
        let reads_burden = {
            let mut model = self.model.lock().await;
            let Some((unit_type, firmware)) = model
                .projects
                .get(&project)
                .and_then(|project| project.networks.get(&network))
                .and_then(|network| network.physical.get(&unit))
                .map(|record| (record.unit_type.clone(), record.firmware.clone()))
            else {
                return not_found();
            };
            model
                .catalog()
                .ok()
                .and_then(|catalog| catalog.psync_reads_burden(&unit_type, &firmware))
                .unwrap_or(true)
        };
        if network != self.network {
            return err(
                tag,
                408,
                &format!("408 Operation failed: {address} (routed Psync is not supported)"),
            );
        }
        let (pci_generation, pci) = self.current_pci_epoch().await;
        let burden = if reads_burden {
            match pci.identify_first(unit, 16).await {
                Ok(Some(data)) if !data.is_empty() => Some(data[0] & 0x80 != 0),
                _ => None,
            }
        } else {
            None
        };
        let voltage = match pci.identify_all(unit, 4).await {
            Ok(replies) if replies.len() == 1 => net_voltage_text(&replies[0]),
            _ => None,
        };
        let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
            return err(tag, 408, "408 Psync invalidated by PCI reconnect");
        };
        if let Some(record) = self
            .model
            .lock()
            .await
            .projects
            .get_mut(&project)
            .and_then(|project| project.networks.get_mut(&network))
            .and_then(|network| network.physical.get_mut(&unit))
        {
            if let Some(burden) = burden {
                record.fields.insert(
                    "BurdenActive".into(),
                    if burden { "yes" } else { "no" }.into(),
                );
            }
            if let Some(voltage) = &voltage {
                record.fields.insert("NetVoltage".into(), voltage.clone());
            }
        }
        if (reads_burden && burden.is_none()) || voltage.is_none() {
            return err(tag, 408, &format!("408 Operation failed: {address} ()"));
        }
        ok(tag, vec![], "200 OK")
    }

    async fn factory_default_edlt(
        &self,
        client: &ClientState,
        tag: &str,
        words: &[&str],
    ) -> Response {
        let _commands = self.commands.lock().await;
        let response = {
            let mut staged = self.model.lock().await.clone();
            staged.current = client
                .current
                .clone()
                .or_else(|| Some(self.project.clone()));
            staged.handle(&format!("[{tag}] {}", words.join(" ")))
        };
        if response.status >= 400 {
            return response;
        }
        let Some((project, network, unit)) = words
            .get(1)
            .and_then(|address| Server::split_unit(address))
            .filter(|(project, _network, unit)| {
                *project == self.project && (1..=254).contains(unit)
            })
        else {
            return err(tag, 404, "404 eDLT is not in this project");
        };
        let identity = self
            .model
            .lock()
            .await
            .projects
            .get(&project)
            .and_then(|project| project.networks.get(&network))
            .and_then(|network| network.units.get(&unit))
            .map(|record| (record.unit_type.clone(), record.field("FirmwareVersion")));
        let Some((unit_type, firmware)) = identity else {
            return err(tag, 401, "401 Unit not found");
        };
        if let Some(reason) = edlt_control_refusal(&unit_type, &firmware) {
            return err(
                tag,
                402,
                &format!("402 Target is not a supported eDLT: {reason}"),
            );
        }

        let route = if network == self.network {
            Vec::new()
        } else {
            match self.route_to_network(network).await {
                Ok(route) => route,
                Err(error) => {
                    return err(tag, 408, &format!("408 eDLT route unavailable: {error}"))
                }
            }
        };

        let (pci_generation, pci) = self.current_pci_epoch().await;
        let reset = if route.is_empty() {
            pci.factory_default_edlt(unit).await
        } else {
            pci.factory_default_edlt_routed(&route, unit).await
        };
        match reset {
            Ok(()) => {
                let Some(_commit_guard) = self.pci_commit_guard(pci_generation, &pci).await else {
                    return err(
                        tag,
                        408,
                        "408 eDLT factory default invalidated by PCI reconnect",
                    );
                };
                // FactoryDefault can invalidate every cached display label.
                // It does not change the saved database representation here.
                if route.is_empty() {
                    self.observed_labels.lock().await.observations.clear();
                }
                let _ = self
                    .events
                    .send(format!("#e# factory default accepted {}", words[1]));
                ok(tag, vec![], "200 OK")
            }
            Err(error) => err(
                tag,
                502,
                &format!("502 eDLT factory default failed: {error}"),
            ),
        }
    }

    async fn clock_summaries(&self) -> Result<(Vec<ClockSummary>, Vec<String>), String> {
        let mut addresses = {
            let model = self.model.lock().await;
            model.projects[&self.project].networks[&self.network]
                .physical
                .keys()
                .copied()
                .collect::<Vec<_>>()
        };
        if addresses.is_empty() {
            return Err(
                "network has no synchronized physical inventory; run NET SYNC first".into(),
            );
        }
        addresses.sort_unstable();
        let pci = self.pci.read().await.clone();
        let mut summaries = Vec::new();
        let mut failures = Vec::new();
        for address in addresses {
            match pci.identify_first(address, 16).await {
                Ok(Some(data)) if data.len() == 4 => {
                    summaries.push(ClockSummary {
                        address,
                        active: data[0] & 0x01 != 0,
                        enabled: data[0] & 0x02 != 0,
                        burden: data[0] & 0x80 != 0,
                    });
                }
                Ok(_) => failures.push(format!(
                    "120-Failed to obtain output unit summary from address {address}."
                )),
                Err(error) => {
                    return Err(format!(
                        "output unit summary failed at address {address}: {error}"
                    ));
                }
            }
        }
        Ok((summaries, failures))
    }

    async fn set_clock_enabled(&self, address: u8, enabled: bool) -> Result<bool, String> {
        let unit_type = {
            let model = self.model.lock().await;
            model.projects[&self.project].networks[&self.network]
                .physical
                .get(&address)
                .map(|unit| unit.unit_type.clone())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "physical unit type is unknown; run NET SYNC first".to_string())?
        };
        let (param, layout) = {
            let mut model = self.model.lock().await;
            let spec = model.spec_for(&unit_type).ok_or_else(|| {
                format!("no decoded unit specification is configured for {unit_type}")
            })?;
            let param = spec
                .into_iter()
                .find(|param| param.name == "ClockGenEnable")
                .ok_or_else(|| format!("{unit_type} has no ClockGenEnable parameter"))?;
            let method = param
                .get("ProgramMethod")
                .unwrap_or("direct")
                .trim()
                .to_ascii_lowercase();
            if !method.is_empty() && method != "direct" {
                return Err(format!(
                    "ClockGenEnable uses unsupported programming method {method:?}"
                ));
            }
            let layout = unitspec::ParameterLayout::for_param(&param)?;
            (param, layout)
        };
        let unitspec::ParameterTransfer::Recall { parameter, count } = layout.transfer else {
            return Err("ClockGenEnable is not a direct CAL parameter".into());
        };
        let pci = self.pci.read().await.clone();
        let mut data = pci
            .recall_parameter(address, parameter, count)
            .await
            .map_err(|error| format!("ClockGenEnable read failed: {error}"))?;
        let before = data.clone();
        layout.encode_into(&param, if enabled { "1" } else { "0" }, &mut data)?;
        if data == before {
            return Ok(false);
        }
        match param
            .get("Protection")
            .unwrap_or("none")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "none" | "checksum" => {
                pci.store_parameter_verified(address, parameter, &data)
                    .await
            }
            "lock" => {
                pci.store_locked_parameter_verified(address, parameter, &data)
                    .await
            }
            protection => {
                return Err(format!(
                    "ClockGenEnable uses unsupported protection {protection:?}"
                ));
            }
        }
        .map_err(|error| format!("ClockGenEnable write failed: {error}"))?;
        Ok(true)
    }

    async fn net_clocks(&self, tag: &str, words: &[&str]) -> Response {
        let _commands = self.commands.lock().await;
        if !(3..=4).contains(&words.len()) || !self.bound_network(words[2]) {
            return err(tag, 400, "400 NET CLOCKS requires the configured network");
        }
        enum Action {
            Inspect,
            Target(usize),
            Recover,
        }
        let action = match words.get(3) {
            None => Action::Inspect,
            Some(value) if value.eq_ignore_ascii_case("R") => Action::Recover,
            Some(value) => match value.parse::<usize>() {
                Ok(target @ 1..=10) => Action::Target(target),
                _ => return err(tag, 400, "400 Clock target must be in 1..10"),
            },
        };
        let (summaries, mut lines) = match self.clock_summaries().await {
            Ok(value) => value,
            Err(error) => {
                return err(
                    tag,
                    408,
                    &format!("408 Physical clock query failed: {error}"),
                )
            }
        };
        for summary in &summaries {
            lines.push(format!(
                "120-address={} output_units=1 clocks_enabled={} clocks_active={} burdens_enabled={}",
                summary.address,
                u8::from(summary.enabled),
                u8::from(summary.active),
                u8::from(summary.burden)
            ));
        }
        match action {
            Action::Inspect => {}
            Action::Recover => {
                let gateways = {
                    let model = self.model.lock().await;
                    model.projects[&self.project].networks[&self.network]
                        .units
                        .values()
                        .filter(|unit| {
                            let unit_type = unit.unit_type.to_ascii_uppercase();
                            unit_type.starts_with("PC_CNI") || unit_type.starts_with("PC_PCI")
                        })
                        .map(|unit| unit.address)
                        .collect::<Vec<_>>()
                };
                let [gateway] = gateways.as_slice() else {
                    return err(tag, 408, "408 Physical gateway identity is not unique");
                };
                match self.set_clock_enabled(*gateway, true).await {
                    Ok(true) => lines.push(format!(
                        "120-Gateway clock at address {gateway} is now enabled."
                    )),
                    Ok(false) => {}
                    Err(error) => lines.push(format!(
                        "120-Clock at address {gateway} could NOT be enabled: {error}"
                    )),
                }
            }
            Action::Target(target) => {
                let enabled = summaries.iter().filter(|summary| summary.enabled).count();
                let changes = if enabled < target {
                    summaries
                        .iter()
                        .filter(|summary| !summary.enabled)
                        .map(|summary| (summary.address, true))
                        .take(target - enabled)
                        .collect::<Vec<_>>()
                } else {
                    let mut candidates = summaries
                        .iter()
                        .filter(|summary| summary.enabled)
                        .copied()
                        .collect::<Vec<_>>();
                    candidates.sort_by_key(|summary| summary.active);
                    candidates
                        .into_iter()
                        .map(|summary| (summary.address, false))
                        .take(enabled - target)
                        .collect::<Vec<_>>()
                };
                for (address, value) in changes {
                    let operation = if value { "enabled" } else { "disabled" };
                    match self.set_clock_enabled(address, value).await {
                        Ok(true) => lines.push(format!(
                            "120-Clock at address {address} is now {operation}."
                        )),
                        Ok(false) => {}
                        Err(error) => lines.push(format!(
                            "120-Clock at address {address} could NOT be {operation}: {error}"
                        )),
                    }
                }
            }
        }
        ok(tag, lines, "200 OK")
    }

    /// `CONFIG SET` changes native admission for subsequent connections now,
    /// despite the catalogue's `effective=restart` metadata. Read only the
    /// current global value; an already admitted session is unaffected.
    /// Secondary per-object checks after the GET/SET/DO handler floors.
    /// Native `Ck` parameters carry independent read and write levels and
    /// `Ch` methods a run level; `object_access` holds the generated table
    /// (native_cgate_object_authorization_probe.json). Native C-Gate resolves
    /// the object first, so a GET of a missing project, network or unit is
    /// left to the handler's not-found reply. SET and DO fail closed instead:
    /// cmqttd handlers can reach the bus for units absent from its model. The
    /// check precedes every side effect.
    async fn object_access(
        &self,
        client: &mut ClientState,
        tag: &str,
        words: &[&str],
        verb: &str,
    ) -> Option<Response> {
        if !matches!(verb, "GET" | "SET" | "DO") {
            return None;
        }
        let path = crate::object_access::object_path(words.get(1)?)?;
        let level = self.ensure_access_level(client).await;
        if verb == "GET" && path.kind != crate::object_access::ObjectKind::Root {
            let model = self.model.lock().await;
            let network = model
                .projects
                .get(path.project)
                .map(|project| path.network.map(|address| project.networks.get(&address)));
            let exists = match (network, path.unit) {
                (Some(Some(Some(network))), Some(unit)) => {
                    network.units.contains_key(&unit) || network.physical.contains_key(&unit)
                }
                (Some(Some(network)), None) => network.is_some(),
                (Some(None), _) => true,
                _ => false,
            };
            if !exists {
                return None;
            }
        }
        if let Some(text) = crate::object_access::denial(path.kind, verb, words, level) {
            return Some(err(tag, 420, &text));
        }
        // The native root KCount is an internal counter; cmqttd has none.
        (path.kind == crate::object_access::ObjectKind::Root
            && verb == "GET"
            && words.len() == 3
            && words[2].eq_ignore_ascii_case("KCount"))
        .then(|| Response {
            tag: tag.to_string(),
            lines: Vec::new(),
            final_text: "300 cgate: KCount=0".to_string(),
            status: 300,
        })
    }

    /// Native event, load-change and config-change listeners admit a peer
    /// only at Monitor or above. cmqttd's loopback recovery fallback exists
    /// for the command listener and is not applied to this read-only stream.
    async fn admits_event_peer(&self, local: std::net::IpAddr, peer: std::net::IpAddr) -> bool {
        let model = self.model.lock().await;
        peer_access_level(&model, local, peer) >= CgateAccessLevel::Monitor
    }

    async fn accepts_command_peer(&self, peer: std::net::IpAddr) -> bool {
        let value = {
            let model = self.model.lock().await;
            let parameter = config_parameter("accept-connections-from")
                .expect("native command admission parameter is catalogued");
            config_global_value(&model, parameter)
        };
        connection_admission::accepts(&value, peer).await
    }

    /// Run a bounded listener. The caller owns binding and task supervision.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        self.start_heartbeat();
        self.start_background_tasks();
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let permit = slots
                .clone()
                .acquire_owned()
                .await
                .map_err(io::Error::other)?;
            let (stream, _) = listener.accept().await?;
            let peer = stream.peer_addr()?.ip();
            let service = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                if !service.accepts_command_peer(peer).await {
                    if let Err(e) = connection_admission::hold_silent(stream).await {
                        tracing::debug!("C-Gate refused command peer disconnected: {e}");
                    }
                    return;
                }
                if let Err(e) = service.connection(stream).await {
                    tracing::debug!("C-Gate connection ended: {e}");
                }
            });
        }
    }

    /// TLS variant of [`Service::serve`]: each accepted connection
    /// completes a rustls server handshake before entering the shared
    /// per-connection handler. A failed handshake drops only that
    /// connection; the listener stays up. No TLS client authentication
    /// is performed here (P4b is transport-only); the
    /// optional command-layer LOGIN gate (see [`Service::set_auth_token_hash`])
    /// is independent of TLS.
    /// The caller owns binding and task supervision.
    ///
    /// The pre-handshake accept is bounded by
    /// [`TLS_HANDSHAKE_TIMEOUT`] so a stalled client cannot hold a
    /// 64-slot semaphore permit forever. Use
    /// [`Service::serve_tls_with_timeout`] in tests for a short bound.
    pub async fn serve_tls(
        self: Arc<Self>,
        listener: TcpListener,
        tls: Arc<rustls::ServerConfig>,
    ) -> io::Result<()> {
        self.serve_tls_with_timeout(listener, tls, TLS_HANDSHAKE_TIMEOUT)
            .await
    }

    /// [`Service::serve_tls`] with an explicit handshake bound.
    pub async fn serve_tls_with_timeout(
        self: Arc<Self>,
        listener: TcpListener,
        tls: Arc<rustls::ServerConfig>,
        timeout: Duration,
    ) -> io::Result<()> {
        self.start_heartbeat();
        self.start_background_tasks();
        let acceptor = tokio_rustls::TlsAcceptor::from(tls);
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let permit = slots
                .clone()
                .acquire_owned()
                .await
                .map_err(io::Error::other)?;
            let (stream, _) = listener.accept().await?;
            let peer = stream.peer_addr()?.ip();
            let acceptor = acceptor.clone();
            let service = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                if !service.accepts_command_peer(peer).await {
                    if let Err(e) = connection_admission::hold_silent(stream).await {
                        tracing::debug!("C-Gate refused TLS peer disconnected: {e}");
                    }
                    return;
                }
                match tokio::time::timeout(timeout, acceptor.accept(stream)).await {
                    Ok(Ok(tls_stream)) => {
                        if let Err(e) = service.connection_tls(tls_stream).await {
                            tracing::debug!("C-Gate TLS connection ended: {e}");
                        }
                    }
                    Ok(Err(e)) => {
                        tracing::debug!("C-Gate TLS handshake failed: {e}");
                    }
                    Err(_) => {
                        tracing::debug!("C-Gate TLS handshake timed out");
                    }
                }
            });
        }
    }

    /// Native event-port server mode: a read-only stream of bare CRLF event
    /// rows, with no greeting or command replies. The independent connection
    /// limit prevents unread event clients from exhausting command slots.
    pub async fn serve_event_server(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        self.start_heartbeat();
        self.start_background_tasks();
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let permit = slots
                .clone()
                .acquire_owned()
                .await
                .map_err(io::Error::other)?;
            let (stream, _) = listener.accept().await?;
            let peer = stream.peer_addr()?.ip();
            let local = stream.local_addr()?.ip();
            let service = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                // Deliberate tightening: native build 2001 does not apply
                // accept-connections-from to the event port, but a cmqttd
                // event subscriber must never bypass a configured deny.
                if !service.accepts_command_peer(peer).await {
                    if let Err(error) = connection_admission::hold_silent(stream).await {
                        tracing::debug!("C-Gate refused event peer disconnected: {error}");
                    }
                    return;
                }
                // Native event-server admission (class BF) requires the live
                // ACCESS level of this peer to be at least Monitor. Below it
                // the socket is closed at once and event 805 names the peer
                // (native_cgate_secondary_authorization_probe.json).
                if !service.admits_event_peer(local, peer).await {
                    drop(stream);
                    let _ = service.events.send(format!(
                        "#e# {} 805 null - Access control refused event connection from /{peer}",
                        service.event_timestamp()
                    ));
                    return;
                }
                if let Err(error) = service.event_stream(stream, false).await {
                    tracing::debug!("C-Gate event-port client ended: {error}");
                }
            });
        }
    }

    /// Native load-change port 20025: read-only raw `BL` status rows.
    pub async fn serve_load_change_server(
        self: Arc<Self>,
        listener: TcpListener,
    ) -> io::Result<()> {
        self.serve_change_server(listener, ChangePortKind::LoadChange)
            .await
    }

    /// Native config-change port 20026: read-only raw `BA` rows.
    pub async fn serve_config_change_server(
        self: Arc<Self>,
        listener: TcpListener,
    ) -> io::Result<()> {
        self.serve_change_server(listener, ChangePortKind::ConfigChange)
            .await
    }

    async fn serve_change_server(
        self: Arc<Self>,
        listener: TcpListener,
        kind: ChangePortKind,
    ) -> io::Result<()> {
        self.start_background_tasks();
        let slots = Arc::new(Semaphore::new(64));
        loop {
            let permit = slots
                .clone()
                .acquire_owned()
                .await
                .map_err(io::Error::other)?;
            let (stream, peer_addr) = listener.accept().await?;
            let peer = peer_addr.ip();
            let local = stream.local_addr()?.ip();
            let local_port = stream.local_addr()?.port();
            let service = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                // Deliberate tightening matching the event server: read-only
                // change streams never bypass accept-connections-from.
                if !service.accepts_command_peer(peer).await {
                    if let Err(error) = connection_admission::hold_silent(stream).await {
                        tracing::debug!("C-Gate refused change peer disconnected: {error}");
                    }
                    return;
                }
                if !service.admits_event_peer(local, peer).await {
                    drop(stream);
                    let code = if kind.is_load_change() { 805 } else { 806 };
                    let _ = service.events.send(format!(
                        "#e# {} {code} null - Access control refused {} connection from /{peer}",
                        service.event_timestamp(),
                        kind.label()
                    ));
                    return;
                }
                let _ = service.events.send(format!(
                    "#e# {} 803 null - Host:/{peer} opened {} interface from port: {} on local port: {local_port}",
                    service.event_timestamp(),
                    kind.label(),
                    peer_addr.port()
                ));
                let result = service.clone().change_stream(stream, kind).await;
                let _ = service.events.send(format!(
                    "#e# {} 804 sys Host:/{peer} closed {} interface from port: {}",
                    service.event_timestamp(),
                    kind.label(),
                    peer_addr.port()
                ));
                if let Err(error) = result {
                    tracing::debug!("C-Gate change-port client ended: {error}");
                }
            });
        }
    }

    async fn change_stream(
        self: Arc<Self>,
        stream: TcpStream,
        kind: ChangePortKind,
    ) -> io::Result<()> {
        let mut source = if kind.is_load_change() {
            self.events.subscribe()
        } else {
            self.config_events.subscribe()
        };
        let (mut reader, mut writer) = stream.into_split();
        let buffer_size = if kind.is_load_change() {
            self.startup_change_ports.load_change_buffer_size
        } else {
            500
        };
        let capacity = buffer_size.saturating_add(1).max(1);
        let (tx, mut rx) = mpsc::channel::<String>(capacity);
        let label = if kind.is_load_change() {
            "LoadChange"
        } else {
            "ConfigChange"
        };
        let mut writer_task = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                writer.write_all(line.as_bytes()).await?;
                writer.write_all(b"\r\n").await?;
                writer.flush().await?;
            }
            let _ = writer.shutdown().await;
            Ok::<(), io::Error>(())
        });
        let mut overflowed = false;
        let mut input = [0u8; 1024];
        loop {
            tokio::select! {
                written = &mut writer_task => {
                    return match written {
                        Ok(result) => result,
                        Err(error) => Err(io::Error::other(format!("change stream writer failed: {error}"))),
                    };
                }
                read = reader.read(&mut input) => {
                    if read? == 0 {
                        drop(tx);
                        let _ = writer_task.await;
                        return Ok(());
                    }
                }
                event = source.recv() => match event {
                    Ok(event) => {
                        let prefix = if kind.is_load_change() { "#s# " } else { "#c# " };
                        let Some(row) = event.strip_prefix(prefix) else {
                            continue;
                        };
                        if !kind.is_load_change() || tx.capacity() > 1 {
                            if tx.try_send(row.to_string()).is_ok() {
                                overflowed = false;
                            }
                        } else if !overflowed {
                            let overflow = format!(
                                "###!!!Event buffer overflow. Events have been missed. (buffer={label}_1 size={buffer_size})!!!###"
                            );
                            if tx.try_send(overflow).is_ok() {
                                overflowed = true;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if !overflowed {
                            let overflow = format!(
                                "###!!!Event buffer overflow. Events have been missed. (buffer={label}_1 size={buffer_size})!!!###"
                            );
                            if tx.try_send(overflow).is_ok() {
                                overflowed = true;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        drop(tx);
                        let _ = writer_task.await;
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Native socket mode connects to one configured host/port and streams
    /// events outward. Failed or lost event delivery never tears down MQTT or
    /// the shared PCI; there is no event replay after reconnect.
    pub async fn serve_event_socket(self: Arc<Self>, host: String, port: u16) {
        self.start_heartbeat();
        let mut startup_pending = true;
        loop {
            let connected = tokio::time::timeout(
                Duration::from_secs(5),
                TcpStream::connect((host.as_str(), port)),
            )
            .await;
            match connected {
                Ok(Ok(stream)) => {
                    let result = self.clone().event_stream(stream, startup_pending).await;
                    startup_pending = false;
                    if let Err(error) = result {
                        tracing::warn!("C-Gate event socket disconnected: {error}");
                    }
                }
                Ok(Err(error)) => tracing::warn!("C-Gate event socket unavailable: {error}"),
                Err(_) => tracing::warn!("C-Gate event socket connect timed out"),
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }

    async fn event_stream(self: Arc<Self>, stream: TcpStream, startup: bool) -> io::Result<()> {
        let mut events = self.events.subscribe();
        let (mut reader, mut writer) = stream.into_split();
        if startup && self.global_event_level >= 5 {
            let line = format!("{} 800 cgate - C-Gate started.", self.event_timestamp());
            let line = event_oid_column(&line, self.event_display_oids);
            writer.write_all(format!("{line}\r\n").as_bytes()).await?;
        }
        let mut input = [0u8; 1024];
        loop {
            tokio::select! {
                read = reader.read(&mut input) => {
                    if read? == 0 { return Ok(()); }
                    // Native event sockets ignore received command text.
                }
                event = events.recv() => match event {
                    Ok(event) => {
                        if event.starts_with(PROGRAMMER_REPLY_MARKER) {
                            continue;
                        }
                        if let Some(line) = cgate_event_delivery(EventMode::DEFAULT, self.global_event_level, &event) {
                            let line = line.strip_prefix("#e# ").unwrap_or(line);
                            let line = event_oid_column(line, self.event_display_oids);
                            tokio::time::timeout(Duration::from_secs(10), writer.write_all(format!("{line}\r\n").as_bytes()))
                                .await.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "C-Gate event sink is not reading"))??;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => return Err(io::Error::other("C-Gate event queue overflow")),
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                }
            }
        }
    }

    fn event_timestamp(&self) -> String {
        let now = Local::now();
        if self.event_millis {
            now.format("%Y%m%d-%H%M%S%.3f").to_string()
        } else {
            now.format("%Y%m%d-%H%M%S").to_string()
        }
    }

    /// Start the configured state-interval reporter and background sync
    /// scheduler once. Weak references keep shutdown ownership with listeners.
    pub fn start_background_tasks(self: &Arc<Self>) {
        if self.background_started.set(()).is_err() {
            return;
        }
        if let Some(interval) = self.startup_background.state_interval {
            let weak = Arc::downgrade(self);
            tokio::spawn(async move {
                loop {
                    let Some(service) = weak.upgrade() else {
                        break;
                    };
                    service.emit_network_state_events().await;
                    drop(service);
                    tokio::time::sleep(interval).await;
                }
            });
        }
        if let Some(interval) = self.startup_background.sync_time {
            let weak = Arc::downgrade(self);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    let Some(service) = weak.upgrade() else {
                        break;
                    };
                    service.run_background_sync().await;
                }
            });
        }
        if self.startup_background.clock_master {
            let interval = self.startup_background.clock_update_interval;
            let initial = if self.startup_background.clock_master_primary {
                Duration::from_secs(60)
            } else {
                interval.saturating_mul(2)
            };
            let weak = Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(initial).await;
                loop {
                    let Some(service) = weak.upgrade() else {
                        break;
                    };
                    service.emit_clock_master_update().await;
                    drop(service);
                    tokio::time::sleep(interval).await;
                }
            });
        }
    }

    /// Native primary/master Clock application broadcast: send the current
    /// local time and date to application 223 as confirmed multicast SALs.
    pub async fn emit_clock_master_update(&self) {
        if !self.startup_background.clock_master {
            return;
        }
        let pci = self.pci.read().await.clone();
        if !pci.is_connected() {
            return;
        }
        let now = Local::now();
        let (hour, minute, second) = (now.hour() as u8, now.minute() as u8, now.second() as u8);
        let (year, month, day) = (now.year() as u16, now.month() as u8, now.day() as u8);
        let time_text = format!("{hour:02}:{minute:02}:{second:02}");
        let date_text = format!("{year:04}-{month:02}-{day:02}");
        for (sal, key, value) in [
            (
                Sal::ClockUpdateTime {
                    hour,
                    minute,
                    second,
                },
                "CLOCK TIME",
                time_text,
            ),
            (
                Sal::ClockUpdateDate { year, month, day },
                "CLOCK DATE",
                date_text,
            ),
        ] {
            let packet = Packet::PointToMultipoint {
                meta: Meta::new(true, 0),
                application: 223,
                sals: vec![sal],
            };
            match pci.send_confirmed(&packet).await {
                Ok(()) => {
                    self.model
                        .lock()
                        .await
                        .application_state
                        .insert(key.to_string(), value);
                }
                Err(error) => tracing::debug!("C-Gate clock master update failed: {error}"),
            }
        }
    }

    /// Native `CBusBaseNetwork.aA()` periodic level-3 704 state row for every
    /// loaded network, formatted from the network's interface and runtime
    /// state.
    pub async fn emit_network_state_events(&self) {
        let rows = {
            let model = self.model.lock().await;
            let mut rows = Vec::new();
            for (project, record) in &model.projects {
                for (address, network) in &record.networks {
                    let source = format!("//{project}/{address}");
                    let oid = if network.oid.is_empty() {
                        "-".to_string()
                    } else {
                        network.oid.clone()
                    };
                    let state = network_state_label(network.state);
                    let interface_state = match network.state {
                        NetworkState::Closed => "closed",
                        NetworkState::Open | NetworkState::Ok | NetworkState::Syncing => "open",
                    };
                    rows.push((
                        source,
                        oid,
                        format!(
                            "interfaceType={} interfaceAddress={} state={state} interfaceState={interface_state}",
                            network.iface_type, network.iface_addr
                        ),
                    ));
                }
            }
            rows
        };
        let timestamp = self.event_timestamp();
        for (source, oid, payload) in rows {
            let _ = self
                .events
                .send(format!("#e# {timestamp} 704 {source} {oid} {payload}"));
        }
    }

    /// Run one scheduled network sync without a command session. Failures are
    /// logged, never allowed to stop the background scheduler.
    pub async fn run_background_sync(self: &Arc<Self>) {
        if !self.pci.read().await.is_connected() {
            return;
        }
        let mut client = ClientState {
            current: Some(self.project.clone()),
            ..Default::default()
        };
        let command = format!("[background] NET SYNC //{}/{}", self.project, self.network);
        let response = self.handle(&mut client, &command).await;
        if response.status >= 400 {
            tracing::debug!(
                "background network sync failed: {} {}",
                response.status,
                response.final_text
            );
        }
    }

    fn start_heartbeat(self: &Arc<Self>) {
        let Some(interval) = self.heartbeat_interval else {
            return;
        };
        // Plain TCP and TLS can share one Service. Start only one timer, and
        // keep no strong reference that would prevent daemon shutdown.
        if self.heartbeat_started.set(()).is_err() {
            return;
        }
        let service = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let Some(service) = service.upgrade() else {
                    break;
                };
                let event = format!("#e# {} 700 cgate - Heartbeat.", service.event_timestamp());
                let _ = service.events.send(event);
            }
        });
    }

    fn event_with_startup_precision(&self, event: String) -> String {
        // BROADCAST_EVENT's native 703 line is created by the shared model.
        // Format it at the embedded-service boundary using the same startup
        // setting as command and response trace events.
        if !self.event_millis {
            if let Some((timestamp, payload)) = event
                .strip_prefix("#e# ")
                .and_then(|body| body.split_once(" 703 "))
            {
                if let Some((seconds, millis)) = timestamp.split_once('.') {
                    if millis.len() == 3 && millis.bytes().all(|byte| byte.is_ascii_digit()) {
                        return format!("#e# {seconds} 703 {payload}");
                    }
                }
            }
        }
        event
    }

    /// Native C-Gate emits a 761 entry only after it recognizes the command
    /// family. An unknown top-level verb and malformed command-id text still
    /// receive a 766 response entry, but have no 761 Command entry. Known
    /// families keep 761 even when their arguments later fail validation.
    fn native_logs_command_entry(raw: &str) -> bool {
        let body = if raw.starts_with('[') {
            let Ok(command) = parse_command(raw) else {
                return false;
            };
            command.body
        } else {
            raw.to_string()
        };
        let Some(root) = body.split_whitespace().next() else {
            return false;
        };
        if root.starts_with('#') || root.starts_with("//") {
            return false;
        }
        let root = root.to_ascii_uppercase();
        if legacy::minimum(&root).is_some()
            || matches!(root.as_str(), "RECALL" | "GETSTATUS" | "DBGETMETA")
        {
            return true;
        }
        // `AccessControlCommand` registers its native root as the unseparated
        // `ACCESSCONTROL`; the decompiled group table spells it
        // `ACCESS_CONTROL`, so both spellings reach dispatch.
        matches!(
            root.as_str(),
            "CMQTT"
                | "UNIT"
                | "EVENTS"
                | "EXIT"
                | "MOCK"
                | "ACCESSCONTROL"
                | "?"
                | "JPYTHON"
                | "="
                | "WEB"
                | "RESTART"
        ) || crate::manual::DOCUMENTED_COMMANDS.iter().any(|path| {
            path.split_whitespace()
                .next()
                .is_some_and(|known| known.eq_ignore_ascii_case(&root))
        }) || crate::manual::DECOMPILED_COMMAND_GROUPS
            .iter()
            .any(|(known, _)| known.eq_ignore_ascii_case(&root))
            || crate::manual::RECOVERED_TOOLKIT_COMMANDS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&root))
    }

    fn publish_command_entry(&self, client: &ClientState, raw: &str) -> Option<String> {
        if !Self::native_logs_command_entry(raw) || native_hides_command_trace(raw) {
            return None;
        }
        let session = client.command_session?;
        // Native command events include credential text. This service keeps
        // its existing digest-only credential contract on the event stream.
        let safe = redact_command_event(raw).replace('\r', "\\r");
        let timestamp = self.event_timestamp();
        let event = format!("#e# {timestamp} 761 cmd{session} - Command: {safe}");
        let _ = self.events.send(event.clone());
        Some(event)
    }

    fn publish_command_responses(
        &self,
        client: &ClientState,
        wire: &str,
        raw: &str,
    ) -> Vec<String> {
        if !self.command_show_responses || native_hides_command_trace(raw) {
            return Vec::new();
        }
        let Some(session) = client.command_session else {
            return Vec::new();
        };
        let sensitive = command_has_credential(raw);
        let mut events = Vec::new();
        for line in wire.lines() {
            let timestamp = self.event_timestamp();
            let safe = if sensitive {
                "<redacted>"
            } else {
                line.trim_end_matches('\r')
            };
            let event = format!("#e# {timestamp} 766 cmd{session} - Response: {safe}");
            let _ = self.events.send(event.clone());
            events.push(event);
        }
        events
    }

    fn publish_command_time(
        &self,
        client: &ClientState,
        tag: &str,
        started: Instant,
    ) -> Option<String> {
        if !self.command_show_time {
            return None;
        }
        let session = client.command_session?;
        let timestamp = self.event_timestamp();
        let milliseconds = started.elapsed().as_millis();
        let event =
            format!("#e# {timestamp} 767 cmd{session} - commandId={tag} time={milliseconds}");
        let _ = self.events.send(event.clone());
        Some(event)
    }

    async fn connection(self: &Arc<Self>, stream: TcpStream) -> io::Result<()> {
        let peer = stream.peer_addr()?;
        let local = stream.local_addr()?;
        let origin = format!("/{peer}");
        let (reader, writer) = stream.into_split();
        self.connection_io(
            BufReader::new(reader),
            writer,
            origin,
            local.ip(),
            peer.ip(),
            peer.port(),
        )
        .await
    }

    async fn connection_tls(
        self: &Arc<Self>,
        stream: tokio_rustls::server::TlsStream<TcpStream>,
    ) -> io::Result<()> {
        let peer = stream.get_ref().0.peer_addr()?;
        let local = stream.get_ref().0.local_addr()?;
        let origin = format!("/{peer}");
        let (reader, writer) = tokio::io::split(stream);
        self.connection_io(
            BufReader::new(reader),
            writer,
            origin,
            local.ip(),
            peer.ip(),
            peer.port(),
        )
        .await
    }

    /// Shared per-connection handler for plaintext and TLS streams alike.
    async fn connection_io<R, W>(
        self: &Arc<Self>,
        mut reader: BufReader<R>,
        mut writer: W,
        origin: String,
        local_address: std::net::IpAddr,
        remote_address: std::net::IpAddr,
        remote_port: u16,
    ) -> io::Result<()>
    where
        R: tokio::io::AsyncRead + Unpin,
        W: tokio::io::AsyncWrite + Unpin,
    {
        let mut events = self.events.subscribe();
        let mut config_events = self.config_events.subscribe();
        let mut mode = EventMode::OFF;
        let mut client = ClientState::default();
        client.current = self.startup_default_for_loaded_project().await;
        client.project_default_applied = true;
        client.local_address = Some(local_address);
        client.remote_address = Some(remote_address);
        client.access_level = Some({
            let model = self.model.lock().await;
            connection_access_level(&model, &client)
        });
        if client.access_level == Some(CgateAccessLevel::None) {
            if self.auth_token_hash.get().is_some() {
                // Keep the high-entropy recovery credential reachable even
                // when explicit address policy no longer matches this peer.
                // The handler permits only session commands until it succeeds.
                client.recovery_only = true;
            } else {
                // Native allocates a session number before refusing a peer
                // whose live ACCESS level is None, then logs event 805.
                let refused = {
                    let mut sessions = self.command_sessions.lock().await;
                    let id = sessions.register(origin.clone());
                    sessions.sessions.remove(&id);
                    id
                };
                let _ = self.events.send(format!(
                    "#e# {} 805 cmd{refused} - Access control refused connection from /{remote_address}",
                    self.event_timestamp()
                ));
                writer.write_all(b"421 Connection refused.\r\n").await?;
                writer.flush().await?;
                writer.shutdown().await?;
                return Ok(());
            }
        }
        let command_session = self.command_sessions.lock().await.register(origin);
        client.command_session = Some(command_session);
        // Owned build-2001 event-port capture: accepted command connections
        // publish 999, 803, 899, then the greeting's 766. The internal Console
        // occupies cmd1/context cc001, and external contexts begin at cc002.
        let _ = self.events.send(format!(
            "#e# {} 999 sys Socket accepted.",
            self.event_timestamp()
        ));
        let _ = self.events.send(format!(
            "#e# {} 803 cmd{command_session} - Host:/{remote_address} opened command interface from port: {remote_port}",
            self.event_timestamp()
        ));
        let access_session = command_session.saturating_add(1);
        let context = access_session / 2;
        let _ = self.events.send(format!(
            "#e# {} 899 sys Debug: New Command Context: cc{context:03} = AccessContext Session /{remote_address}#{access_session}",
            self.event_timestamp()
        ));
        let mut pending_line = Vec::new();
        let mut graceful_close = false;
        let result = async {
            const GREETING: &str = "201 cmqttd C-Gate service ready";
            writer.write_all(format!("{GREETING}\r\n").as_bytes()).await?;
            if self.command_show_responses {
                let _ = self.events.send(format!(
                    "#e# {} 766 cmd{command_session} - Response: {GREETING}",
                    self.event_timestamp()
                ));
            }
            loop {
                tokio::select! {
                    result = bounded_line(&mut reader, &mut pending_line) => {
                        let Some(line) = result? else { return Ok(()); };
                        // Native command files and interactive clients may
                        // send either untagged comment spelling. Comments are
                        // consumed silently and allocate no command state;
                        // tagged markers remain command text and receive the
                        // captured syntax error below.
                        if is_cgate_comment(&line) {
                            continue;
                        }
                        if let Some(event) = self.publish_command_entry(&client, &line) {
                            write_own_command_event(&mut writer, mode, self.global_event_level, self.event_display_oids, &event).await?;
                        }
                        let started = Instant::now();
                        let tagged = line.starts_with('[');
                        if let Some((head, delimiter)) = split_heredoc(&line) {
                            let command = if tagged { head } else { format!("[untagged] {head}") };
                            client.pending_exit = None;
                            let (mut response, close_after_reply) = match bounded_document(&mut reader, &delimiter).await? {
                                DocumentRead::Complete(document) => {
                                    {
                                        let delivery = CommandEventDelivery::new(self, mode, &client, command_session);
                                        let response = delivery.wait(
                                            self.handle_document(&mut client, &command, &document),
                                            &mut writer,
                                            &mut events,
                                        ).await?;
                                        (response, false)
                                    }
                                }
                                DocumentRead::Exceeded => {
                                    let tag = parse_command(&command).map_or_else(|_| String::new(), |c| c.tag);
                                    (err(&tag, 400, "400 document exceeded configured limit"), false)
                                }
                                DocumentRead::Truncated => {
                                    let tag = parse_command(&command).map_or_else(|_| String::new(), |c| c.tag);
                                    (err(&tag, 400, "400 truncated here-document"), true)
                                }
                            };
                            if !tagged { response.tag.clear(); }
                            let wire = format_response(&response).replace('\n', "\r\n");
                            tokio::time::timeout(Duration::from_secs(10), writer.write_all(wire.as_bytes())).await
                                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut,"C-Gate client is not reading"))??;
                            if !close_after_reply {
                                for event in self.publish_command_responses(&client, &wire, &line) {
                                    write_own_command_event(&mut writer, mode, self.global_event_level, self.event_display_oids, &event).await?;
                                }
                                if let Some(event) = self.publish_command_time(&client, &response.tag, started) {
                                    write_own_command_event(&mut writer, mode, self.global_event_level, self.event_display_oids, &event).await?;
                                }
                            }
                            if close_after_reply {
                                return Ok(());
                            }
                            continue;
                        }
                        let command = if tagged {line} else {format!("[untagged] {line}")};
                        let parsed = parse_command(&command).ok();
                        let native_xml = parsed.as_ref().is_some_and(|command| {
                            command.body.split_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case("DBGETXML"))
                        });
                        let tagged_hash_comment = tagged
                            && parsed
                                .as_ref()
                                .is_some_and(|command| command.body.trim_start().starts_with('#'));
                        let close = parsed.as_ref().is_some_and(|c| {
                            let words: Vec<_> = c.body.split_whitespace().collect();
                            words.first().is_some_and(|word| matches!(word.to_ascii_uppercase().as_str(), "QUIT" | "EXIT"))
                        });
                        let mut response = if let Some(c) = parsed.as_ref().filter(|c| c.body.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("EVENT") || w.eq_ignore_ascii_case("EVENTS"))) {
                            let words: Vec<_> = c.body.split_whitespace().collect();
                            client.pending_exit = None;
                            if client.recovery_only {
                                // EVENT is handled here for connection-local mode state,
                                // before `handle` applies the restricted-session gate.
                                err(&c.tag, 420, "420 LOGIN required")
                            }
                            else if self.ensure_access_level(&mut client).await < CgateAccessLevel::Monitor {
                                err(&c.tag, 420, "420 Access denied.")
                            }
                            else if words.len() == 1 { Response {tag:c.tag.clone(), lines:vec![], final_text:format!("306 {}", mode), status:306} }
                            else {
                                match mode.apply_native(words[1]) {
                                    Ok(()) => ok(&c.tag, vec![], "200 OK."),
                                    Err(reason) => err(&c.tag, 408, &format!("408 Operation failed: {reason}")),
                                }
                            }
                        } else if parsed.as_ref().is_some_and(|c| c.body.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case("EVENT_CHANNEL"))) {
                            // These local subscription mutations retain their
                            // existing receipt-before-new-filter boundary.
                            self.handle(&mut client, &command).await
                        } else {
                            let delivery = CommandEventDelivery::new(self, mode, &client, command_session);
                            delivery.wait(self.handle(&mut client, &command), &mut writer, &mut events).await?
                        };
                        // Retained C-Gate 3.4 has one oddity: a tagged hash
                        // marker is rejected with an untagged syntax error,
                        // while a tagged double-slash marker echoes its tag.
                        if !tagged || tagged_hash_comment { response.tag.clear(); }
                        let wire = if native_xml {
                            format_native_dbgetxml_wire_response(&response)
                        } else {
                            None
                        }
                        .unwrap_or_else(|| format_response(&response).replace('\n', "\r\n"));
                        tokio::time::timeout(Duration::from_secs(10), writer.write_all(wire.as_bytes())).await
                            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut,"C-Gate client is not reading"))??;
                        for event in self.publish_command_responses(&client, &wire, &command) {
                            write_own_command_event(&mut writer, mode, self.global_event_level, self.event_display_oids, &event).await?;
                        }
                        if let Some(event) = self.publish_command_time(&client, &response.tag, started) {
                            write_own_command_event(&mut writer, mode, self.global_event_level, self.event_display_oids, &event).await?;
                        }
                        if close && response.status == 204 {
                            // `write_all` only guarantees that the plaintext
                            // was accepted by the AsyncWrite implementation.
                            // In particular, rustls may still hold the final
                            // TLS record, so flush it before dropping the
                            // connection and making the 204 observable.
                            tokio::time::timeout(Duration::from_secs(10), writer.flush()).await
                                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut,"C-Gate closing reply did not flush"))??;
                            graceful_close = true;
                            return Ok(());
                        }
                    }
                    event = events.recv() => match event {
                        Ok(event) => {
                            CommandEventDelivery::new(self, mode, &client, command_session)
                                .write(&mut writer, &event).await?;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) if !mode.is_off() || !client.event_channels.is_empty() => return Err(io::Error::other("C-Gate event queue overflow")),
                        _ => {},
                    },
                    event = config_events.recv() => match event {
                        Ok(event) => {
                            CommandEventDelivery::new(self, mode, &client, command_session)
                                .write(&mut writer, &event).await?;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) if !mode.is_off() || !client.event_channels.is_empty() => return Err(io::Error::other("C-Gate config event queue overflow")),
                        _ => {},
                    }
                }
            }
        }.await;
        self.command_sessions
            .lock()
            .await
            .sessions
            .remove(&command_session);
        self.release_advisory_locks(&mut client).await;
        let mut model = self.model.lock().await;
        for name in client.sessions.take() {
            model.sessions.remove(&name);
        }
        for name in client.locks.take() {
            model.locks.remove(&name);
        }
        drop(model);
        let _ = self.events.send(format!(
            "#e# {} 804 cmd{command_session} - Host:/{remote_address} closed command interface from port: {remote_port}",
            self.event_timestamp()
        ));
        if graceful_close {
            tokio::time::timeout(Duration::from_secs(10), writer.shutdown())
                .await
                .map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        "C-Gate connection did not close cleanly",
                    )
                })??;
        }
        result
    }
}

async fn write_own_command_event<W>(
    writer: &mut W,
    mode: EventMode,
    default: u8,
    display_oids: bool,
    event: &str,
) -> io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    if let Some(delivery) = cgate_event_delivery(mode, default, event) {
        let delivery = event_oid_column(delivery, display_oids);
        tokio::time::timeout(
            Duration::from_secs(10),
            writer.write_all(format!("{delivery}\r\n").as_bytes()),
        )
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "C-Gate event client is not reading",
            )
        })??;
    }
    Ok(())
}

/// Apply only the native levels established for timestamped event families.
/// e+ also removes their #e# prefix, as captured on the owned command port.
/// Other model events keep their existing wire shape and delivery behavior.
fn cgate_event_delivery(mode: EventMode, default: u8, event: &str) -> Option<&str> {
    if !mode.delivers_line_with_default(event, default) {
        return None;
    }
    if matches!(mode.events, crate::EventLevel::Plus)
        && crate::captured_global_event_level(event).is_some()
    {
        Some(event.strip_prefix("#e# ").unwrap_or(event))
    } else {
        Some(event)
    }
}

/// Native rows for one attributed Lighting level change.
///
/// Build 2001 group class `bq` logs level-7 event 730 with the group's OID
/// column (`-` without one), then load-change formatter `BL` writes the
/// status row `lighting <action> <address> <arguments> #sourceunit=N OID=`.
/// The action is derived from the level and ramp time: an instant 255 is
/// `on` and an instant 0 is `off`, whichever SAL carried it; every other
/// level is `ramp LEVEL SECONDS`. `native_cgate_lighting_events.json` pins
/// each form, including the double space left by an empty argument field.
fn lighting_change_events(
    timestamp: &str,
    tag: &str,
    address: &str,
    oid: Option<&str>,
    level: u8,
    ramptime: u32,
    source: u8,
) -> [String; 2] {
    let (action, arguments) = match (ramptime, level) {
        (0, 255) => ("on", String::new()),
        (0, 0) => ("off", String::new()),
        _ => ("ramp", format!("{level} {ramptime}")),
    };
    [
        format!(
            "#e# {timestamp} 730 {address} {} new level={level} sourceunit={source} ramptime={ramptime}",
            oid.unwrap_or("-")
        ),
        format!(
            "#s# {tag} {action} {address} {arguments} #sourceunit={source} OID={}",
            oid.unwrap_or("")
        ),
    ]
}

/// Native `event.display-oids=no` omits the OID column that follows an event
/// source (`-` when the object has no OID), as captured in
/// `native_cgate_config_event_display_oids.json`. `sys` rows have no column.
/// cmqttd's native-shaped rows only carry the `-` placeholder, so only that
/// token is removed. Events keep the column internally; delivery strips it.
fn event_oid_column(line: &str, display_oids: bool) -> std::borrow::Cow<'_, str> {
    if display_oids {
        return std::borrow::Cow::Borrowed(line);
    }
    let body = line.strip_prefix("#e# ").unwrap_or(line);
    let prefix = &line[..line.len() - body.len()];
    let mut parts = body.splitn(4, ' ');
    if let (Some(stamp), Some(code), Some(source), Some(rest)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    {
        let stamp_bytes = stamp.as_bytes();
        let timestamped = stamp_bytes.len() >= 15
            && stamp_bytes[8] == b'-'
            && stamp_bytes[..8].iter().all(u8::is_ascii_digit)
            && stamp_bytes[9..15].iter().all(u8::is_ascii_digit);
        if timestamped && code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_digit()) {
            if let Some(text) = rest.strip_prefix("- ") {
                return std::borrow::Cow::Owned(format!("{prefix}{stamp} {code} {source} {text}"));
            }
            // A database-defined Lighting group carries its OID in the
            // event-730 column instead of the placeholder. The same OID
            // column is present on network-sourced 704/733/829 rows.
            if matches!(code, "730" | "704" | "733" | "829") && source.starts_with("//") {
                if let Some((_, text)) = rest.split_once(' ') {
                    return std::borrow::Cow::Owned(format!(
                        "{prefix}{stamp} {code} {source} {text}"
                    ));
                }
            }
        }
    }
    std::borrow::Cow::Borrowed(line)
}

fn is_own_command_trace(event: &str, session: u64) -> bool {
    let marker = format!(" cmd{session} - ");
    event.split_once(&marker).is_some_and(|(prefix, _)| {
        prefix.ends_with(" 761") || prefix.ends_with(" 766") || prefix.ends_with(" 767")
    })
}

enum DocumentLine {
    Line(String),
    Exceeded,
    Eof,
}

enum DocumentRead {
    Complete(String),
    Exceeded,
    Truncated,
}

/// Collect a normalized LF-separated here-document without allocating an
/// unbounded line. Once a limit is exceeded the rest of the document is still
/// drained through its delimiter, keeping the command stream synchronized.
async fn bounded_document<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    delimiter: &str,
) -> io::Result<DocumentRead> {
    let mut document = String::new();
    let mut exceeded = false;
    loop {
        match bounded_document_line(reader).await? {
            DocumentLine::Line(line) if line == delimiter => {
                return Ok(if exceeded {
                    DocumentRead::Exceeded
                } else {
                    DocumentRead::Complete(document)
                });
            }
            DocumentLine::Line(line) => {
                if exceeded || document.len() + line.len() + 1 > MAX_DOCUMENT {
                    exceeded = true;
                } else {
                    document.push_str(&line);
                    document.push('\n');
                }
            }
            DocumentLine::Exceeded => exceeded = true,
            DocumentLine::Eof => return Ok(DocumentRead::Truncated),
        }
    }
}

async fn bounded_document_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> io::Result<DocumentLine> {
    let mut line = Vec::new();
    let mut exceeded = false;
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return Ok(DocumentLine::Eof);
        }
        let count = buf
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(buf.len(), |position| position + 1);
        if !exceeded && line.len() + count <= MAX_LINE {
            line.extend_from_slice(&buf[..count]);
        } else {
            exceeded = true;
        }
        let done = buf[count - 1] == b'\n';
        reader.consume(count);
        if !done {
            continue;
        }
        if exceeded {
            return Ok(DocumentLine::Exceeded);
        }
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        return String::from_utf8(line)
            .map(DocumentLine::Line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
    }
}

/// Split a native `[tag] COMMAND << DELIMITER` header. Delimiters are short,
/// visible, single tokens; malformed headers remain ordinary commands and are
/// rejected by their command handler.
fn split_heredoc(line: &str) -> Option<(String, String)> {
    let (head, delimiter) = line.split_once(" << ")?;
    let delimiter = delimiter.trim();
    if delimiter.is_empty() || delimiter.len() > 128 || delimiter.contains([' ', '\t', '\r', '\n'])
    {
        return None;
    }
    Some((head.to_string(), delimiter.to_string()))
}

fn is_cgate_comment(line: &str) -> bool {
    let body = line.trim_start();
    body.starts_with('#') || body.starts_with("//")
}

// Literal registrations outside the maintained routing matrix. Keep them
// visible until real implementations replace these gaps (see discovery test).
const JAVA_UNIMPLEMENTED_ROOTS: &[&str] = &[];

/// Native `Command.sendCommandEvent` logs event 761 and the 766 response
/// rows only when the top-level command's handler floor is Debug or lower
/// (`canAccess(6)`). The Clipsal-floor roots ACCESS, LOG, PP, SAVE_TO_NVM and
/// START_BACKGROUND_JOB therefore leave no command trace
/// (native_cgate_secondary_authorization_probe.json `command_events`).
fn native_hides_command_trace(line: &str) -> bool {
    let body = line
        .strip_prefix('[')
        .and_then(|tagged| tagged.split_once(']'))
        .map_or(line, |(_, body)| body.trim_start());
    body.split_whitespace().next().is_some_and(|root| {
        ["ACCESS", "LOG", "PP", "SAVE_TO_NVM", "START_BACKGROUND_JOB"]
            .iter()
            .any(|hidden| root.eq_ignore_ascii_case(hidden))
    })
}

fn command_has_credential(line: &str) -> bool {
    let body = line
        .strip_prefix('[')
        .and_then(|tagged| tagged.split_once(']'))
        .map_or(line, |(_, body)| body.trim_start());
    let words: Vec<_> = body.split_whitespace().collect();
    let first = words.first().copied().unwrap_or_default();
    let second = words.get(1).copied().unwrap_or_default();
    if first.eq_ignore_ascii_case("LOGIN")
        || (first.eq_ignore_ascii_case("ACCESS") && second.eq_ignore_ascii_case("ADD"))
    {
        return true;
    }
    if !first.eq_ignore_ascii_case("CONFIG") {
        return false;
    }
    let key = if second.eq_ignore_ascii_case("OBGET") || second.eq_ignore_ascii_case("OBSET") {
        words.get(3)
    } else if second.eq_ignore_ascii_case("GET") || second.eq_ignore_ascii_case("SET") {
        words.get(2)
    } else {
        None
    };
    key.is_some_and(|key| {
        let key = key.to_ascii_lowercase();
        ["pass", "token", "secret", "credential", "private-key"]
            .iter()
            .any(|part| key.contains(part))
    })
}

fn redact_command_event(line: &str) -> String {
    if !command_has_credential(line) {
        return line.to_string();
    }
    let prefix = line
        .strip_prefix('[')
        .and_then(|tagged| tagged.split_once(']'))
        .map_or("", |(tag, _)| &line[..tag.len() + 2]);
    if prefix.is_empty() {
        "<redacted command>".to_string()
    } else {
        format!("{prefix} <redacted command>")
    }
}

fn preserve_physical_state(before: &Server, model: &mut Server) {
    for (project_name, project) in &mut model.projects {
        for (network_address, network) in &mut project.networks {
            network.physical = before
                .projects
                .get(project_name)
                .and_then(|project| project.networks.get(network_address))
                .map(|network| network.physical.clone())
                .unwrap_or_default();
        }
    }
}

fn clear_project_runtime(project: &mut Project) {
    Server::reset_project_retries(project);
    for network in project.networks.values_mut() {
        network.state = NetworkState::Closed;
        network.physical.clear();
        network.levels.clear();
    }
}

fn valid_internal_archive_key(value: &str) -> bool {
    value
        .strip_prefix("cmqttd:")
        .is_some_and(|key| !key.is_empty() && !key.contains('#'))
}

async fn bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
) -> io::Result<Option<String>> {
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::other("unterminated C-Gate line"))
            };
        }
        let count = buf
            .iter()
            .position(|b| *b == b'\n')
            .map_or(buf.len(), |p| p + 1);
        if line.len() + count > MAX_LINE {
            return Err(io::Error::other("C-Gate line exceeds 1 MiB"));
        }
        let done = buf[count - 1] == b'\n';
        line.extend_from_slice(&buf[..count]);
        reader.consume(count);
        if done {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return String::from_utf8(std::mem::take(line))
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
        }
    }
}

fn is_aircon_subcommand(sub: &str) -> bool {
    matches!(
        sub,
        "REFRESH"
            | "SET_WARD_OFF"
            | "SET_WARD_ON"
            | "SET_ZONE_HVAC_MODE"
            | "SET_ZONE_HUMIDITY_MODE"
            | "SET_HVAC_UPPER_GUARD_LIMIT"
            | "SET_HVAC_LOWER_GUARD_LIMIT"
            | "SET_HVAC_SETBACK_LIMIT"
            | "SET_HUMIDITY_UPPER_GUARD_LIMIT"
            | "SET_HUMIDITY_LOWER_GUARD_LIMIT"
            | "SET_HUMIDITY_SETBACK_LIMIT"
    )
}

fn is_audio_subcommand(sub: &str) -> bool {
    matches!(
        sub,
        "CURRENT_FEED"
            | "DYNAMIC_1"
            | "DYNAMIC_2"
            | "HIGH_PRIORITY"
            | "MUTE"
            | "NEXT_FEED"
            | "NEXT_LANGUAGE"
            | "OFF"
            | "ON"
            | "OUTPUT_COMMON_CONTROL"
            | "OUTPUT_DEVICE_STATUS_REQUEST"
            | "OUTPUT_ERROR_CODE"
            | "PREVIOUS_FEED"
            | "RAMP"
            | "REQUEST_CURRENT_FEED"
            | "SET_FEED"
            | "TERMINATERAMP"
            | "ZONE_DESCRIPTOR_REQUEST"
            | "ZONE_FEED_LABEL_REQUEST"
    )
}

fn audio_help(tag: &str) -> Response {
    let mut rows = AUDIO_HELP
        .iter()
        .map(|row| (*row).to_string())
        .collect::<Vec<_>>();
    let final_text = format!("101 {}", rows.pop().expect("AUDIO help is nonempty"));
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text,
        status: 101,
    }
}

fn parse_audio_integer(tag: &str, value: &str, parameter: &str) -> Result<i32, Response> {
    let parsed = value
        .strip_prefix('$')
        .map_or_else(|| value.parse::<i32>(), |hex| i32::from_str_radix(hex, 16));
    parsed.map_err(|_| {
        err(
            tag,
            400,
            &format!("400 Syntax Error: Invalid integer parameter : <{parameter}>"),
        )
    })
}

fn parse_audio_bounded(
    tag: &str,
    value: &str,
    parameter: &str,
    minimum: i32,
    maximum: i32,
    _target: &str,
) -> Result<u8, Response> {
    match parse_audio_integer(tag, value, parameter)? {
        parsed if (minimum..=maximum).contains(&parsed) => Ok(parsed as u8),
        _ => Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Integer parameter is out of range : <{parameter}>"),
        )),
    }
}

fn parse_audio_sentinel(tag: &str, value: Option<&str>, parameter: &str) -> Result<u8, Response> {
    let Some(value) = value else {
        return Ok(255);
    };
    match parse_audio_integer(tag, value, parameter)? {
        -1 => Ok(255),
        0 => Ok(0),
        _ => Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Integer parameter is out of range : <{parameter}>"),
        )),
    }
}

fn audio_missing_parameter(sub: &str, words: &[&str]) -> &'static str {
    let z_form = words
        .get(3)
        .is_some_and(|value| value.eq_ignore_ascii_case("Z"));
    let parameters: &[&str] = match sub {
        "CURRENT_FEED" => {
            if z_form {
                &["multiplexer", "zone code", "gain"]
            } else {
                &["multiplexer", "zone", "feed", "gain"]
            }
        }
        "DYNAMIC_1"
        | "DYNAMIC_2"
        | "NEXT_FEED"
        | "NEXT_LANGUAGE"
        | "PREVIOUS_FEED"
        | "REQUEST_CURRENT_FEED"
        | "ZONE_DESCRIPTOR_REQUEST"
        | "ZONE_FEED_LABEL_REQUEST" => {
            if z_form {
                &["multiplexer", "zone code"]
            } else {
                &["multiplexer", "zone"]
            }
        }
        "HIGH_PRIORITY" => &["multiplexer", "level", "feed"],
        "MUTE" => {
            if z_form {
                &["multiplexer", "zone code", "mode"]
            } else {
                &["multiplexer", "zone", "mode"]
            }
        }
        "OFF" | "ON" | "TERMINATERAMP" => {
            if z_form {
                &["multiplexer", "zone code"]
            } else {
                &["multiplexer", "zone", "function code"]
            }
        }
        "OUTPUT_ERROR_CODE" => &["multiplexer", "zone", "error code"],
        "RAMP" => {
            if z_form {
                &["multiplexer", "zone code", "level", "rate"]
            } else {
                &["multiplexer", "zone", "function code", "level", "rate"]
            }
        }
        "SET_FEED" => {
            if z_form {
                &["multiplexer", "zone code", "option"]
            } else {
                &["multiplexer", "zone", "feed", "option"]
            }
        }
        _ => &["parameter"],
    };
    parameters
        .get(words.len().saturating_sub(3))
        .copied()
        .unwrap_or("parameter")
}

fn parse_audio_address(
    tag: &str,
    words: &[&str],
    coded: bool,
    code_parameter: &str,
) -> Result<AudioAddress, Response> {
    let target = words[2];
    if words[3].eq_ignore_ascii_case("Z") {
        return parse_audio_bounded(tag, words[4], "zone code", 0, 255, target)
            .map(AudioAddress::Function);
    }
    let multiplexer = parse_audio_bounded(tag, words[3], "multiplexer", 0, 2, target)?;
    let zone = parse_audio_bounded(tag, words[4], "zone", 0, 7, target)?;
    let function = if coded {
        parse_audio_bounded(tag, words[5], code_parameter, 0, 7, target)?
    } else {
        0
    };
    AudioAddress::zone(multiplexer, zone, function).map_err(|_| {
        err(
            tag,
            400,
            "400 Syntax Error: Integer parameter is out of range : <audio address>",
        )
    })
}

fn aircon_help(tag: &str) -> Response {
    let mut rows = AIRCON_HELP
        .iter()
        .map(|row| (*row).to_string())
        .collect::<Vec<_>>();
    let final_text = format!("101 {}", rows.pop().expect("AIRCON help is nonempty"));
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text,
        status: 101,
    }
}

fn is_security_subcommand(sub: &str) -> bool {
    matches!(
        sub,
        "STATUS_REQUEST"
            | "ARM"
            | "TAMPER"
            | "RAISE_ALARM"
            | "EMULATE_KEYPAD"
            | "DISPLAY_MESSAGE"
            | "REQUEST_ZONE_NAME"
    )
}

fn is_identify_subcommand(sub: &str) -> bool {
    matches!(sub, "ON" | "OFF" | "RAMP" | "TERMINATERAMP")
}

fn is_shortmessage_subcommand(sub: &str) -> bool {
    matches!(sub, "REFRESH" | "SEND")
}

fn parse_application_integer(
    tag: &str,
    value: &str,
    parameter: &str,
    minimum: i32,
    maximum: i32,
) -> Result<i32, Response> {
    let prefixed = |prefix: &str| {
        value
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    let parsed = if prefixed("0b") {
        i32::from_str_radix(&value[2..], 2)
    } else if prefixed("0x") {
        i32::from_str_radix(&value[2..], 16)
    } else if let Some(hex) = value.strip_prefix('$') {
        i32::from_str_radix(hex, 16)
    } else {
        value.parse::<i32>()
    };
    match parsed {
        Ok(value) if (minimum..=maximum).contains(&value) => Ok(value),
        _ => Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Integer parameter is out of range : <{parameter}>"),
        )),
    }
}

fn parse_application_boolean(tag: &str, value: &str, parameter: &str) -> Result<bool, Response> {
    match value.to_ascii_lowercase().as_str() {
        "y" | "1" => Ok(true),
        "n" | "0" => Ok(false),
        _ => Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Invalid boolean parameter : <{parameter}>"),
        )),
    }
}

fn parse_identify_duration(value: &str) -> Option<u32> {
    let (number, multiplier, maximum) =
        if let Some(seconds) = value.strip_suffix('s').or_else(|| value.strip_suffix('S')) {
            (seconds, 1, i32::MAX as u32)
        } else if let Some(minutes) = value.strip_suffix('m').or_else(|| value.strip_suffix('M')) {
            (minutes, 60, 0x0222_2222)
        } else {
            (value, 1, i32::MAX as u32)
        };
    let number = number.parse::<u32>().ok()?;
    (number <= maximum)
        .then(|| number.checked_mul(multiplier))
        .flatten()
}

fn parse_identify_level(value: &str) -> Option<u8> {
    if let Some(percent) = value.strip_suffix('%') {
        let percent = percent.parse::<u16>().ok()?;
        return (percent <= 100).then_some((percent * 255 / 100) as u8);
    }
    value.parse::<u8>().ok()
}

fn security_help(tag: &str) -> Response {
    let mut rows = SECURITY_HELP
        .iter()
        .map(|row| (*row).to_string())
        .collect::<Vec<_>>();
    let final_text = format!("101 {}", rows.pop().expect("SECURITY help is nonempty"));
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text,
        status: 101,
    }
}

fn measurement_help(tag: &str) -> Response {
    let mut rows = MEASUREMENT_HELP
        .iter()
        .map(|line| (*line).to_string())
        .collect::<Vec<_>>();
    let final_text = format!("101 {}", rows.pop().expect("MEASUREMENT help is nonempty"));
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text,
        status: 101,
    }
}

fn is_telephony_subcommand(sub: &str) -> bool {
    matches!(
        sub,
        "CLEAR_DIVERSION"
            | "DIVERT"
            | "ISOLATE_SECONDARY_OUTLET"
            | "RECALL_LAST_NUMBER_REQUEST"
            | "REJECT_INCOMING_CALL"
    )
}

fn telephony_help(tag: &str) -> Response {
    let mut rows = TELEPHONY_HELP
        .iter()
        .map(|row| (*row).to_string())
        .collect::<Vec<_>>();
    let final_text = format!("101 {}", rows.pop().expect("TELEPHONY help is nonempty"));
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text,
        status: 101,
    }
}

#[derive(Clone, Copy)]
enum MeasurementObjectPath<'a> {
    Application {
        project: &'a str,
        network: u8,
    },
    Device {
        project: &'a str,
        network: u8,
        device: u8,
    },
    Channel {
        project: &'a str,
        network: u8,
        device: u8,
        channel: u8,
    },
}

impl<'a> MeasurementObjectPath<'a> {
    fn project_network(self) -> (&'a str, u8) {
        match self {
            Self::Application { project, network }
            | Self::Device {
                project, network, ..
            }
            | Self::Channel {
                project, network, ..
            } => (project, network),
        }
    }

    fn canonical(self) -> String {
        match self {
            Self::Application { project, network } => format!("//{project}/{network}/228"),
            Self::Device {
                project,
                network,
                device,
            } => format!("//{project}/{network}/228/{device}"),
            Self::Channel {
                project,
                network,
                device,
                channel,
            } => format!("//{project}/{network}/228/{device}/{channel}"),
        }
    }
}

fn measurement_object_path<'a>(
    address: &'a str,
    default_project: &'a str,
) -> Option<MeasurementObjectPath<'a>> {
    let fully_qualified = address.starts_with("//");
    let parts: Vec<_> = address
        .trim_start_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let (project, rest) = if fully_qualified {
        match parts.as_slice() {
            [project, _, _] | [project, _, _, _] | [project, _, _, _, _] => (*project, &parts[1..]),
            _ => return None,
        }
    } else {
        match parts.as_slice() {
            [_, _] | [_, _, _] | [_, _, _, _] => (default_project, &parts[..]),
            _ => return None,
        }
    };
    let network = parse_application(rest[0])?;
    (parse_application(rest[1]) == Some(228)).then_some(())?;
    match rest {
        [_, _] => Some(MeasurementObjectPath::Application { project, network }),
        [_, _, device] => Some(MeasurementObjectPath::Device {
            project,
            network,
            device: parse_application(device)?,
        }),
        [_, _, device, channel] => Some(MeasurementObjectPath::Channel {
            project,
            network,
            device: parse_application(device)?,
            channel: parse_application(channel)?,
        }),
        _ => None,
    }
}

fn parse_measurement_integer(
    tag: &str,
    value: &str,
    parameter: &str,
    minimum: i32,
    maximum: i32,
) -> Result<i32, Response> {
    let parsed = value
        .strip_prefix('$')
        .map_or_else(|| value.parse::<i32>(), |hex| i32::from_str_radix(hex, 16));
    let parsed = parsed.map_err(|_| {
        err(
            tag,
            400,
            &format!("400 Syntax Error: Invalid integer parameter : <{parameter}>"),
        )
    })?;
    if !(minimum..=maximum).contains(&parsed) {
        return Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Integer parameter is out of range : <{parameter}>"),
        ));
    }
    Ok(parsed)
}

fn is_mediatransport_subcommand(sub: &str) -> bool {
    matches!(
        sub,
        "CATEGORY_NAME"
            | "ENUMERATE"
            | "ENUMERATION_SIZE"
            | "FORWARD"
            | "NEXT_CATEGORY"
            | "NEXT_SELECTION"
            | "NEXT_TRACK"
            | "PAUSE"
            | "PLAY"
            | "REPEAT"
            | "REWIND"
            | "SELECTION_NAME"
            | "SET_CATEGORY"
            | "SET_SELECTION"
            | "SET_TRACK"
            | "SHUFFLE"
            | "SOURCE_POWER"
            | "STATUS_REQUEST"
            | "STOP"
            | "TOTAL_TRACKS"
            | "TRACK_NAME"
    )
}

fn mediatransport_help(tag: &str) -> Response {
    let mut rows = MEDIATRANSPORT_HELP
        .iter()
        .map(|row| (*row).to_string())
        .collect::<Vec<_>>();
    let final_text = format!(
        "101 {}",
        rows.pop().expect("MEDIATRANSPORT help is nonempty")
    );
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text,
        status: 101,
    }
}

fn parse_media_integer(tag: &str, value: &str, parameter: &str) -> Result<i32, Response> {
    let prefixed = |prefix: &str| {
        value
            .get(..prefix.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(prefix))
    };
    let parsed = if prefixed("0b") {
        i32::from_str_radix(&value[2..], 2)
    } else if prefixed("0x") {
        i32::from_str_radix(&value[2..], 16)
    } else if let Some(hex) = value.strip_prefix('$') {
        i32::from_str_radix(hex, 16)
    } else {
        value.parse::<i32>()
    };
    parsed.map_err(|_| {
        err(
            tag,
            400,
            &format!("400 Syntax Error: Invalid integer parameter : <{parameter}>"),
        )
    })
}

fn parse_media_ranged(
    tag: &str,
    value: &str,
    parameter: &str,
    minimum: i32,
    maximum: i32,
) -> Result<i32, Response> {
    let value = parse_media_integer(tag, value, parameter)?;
    if !(minimum..=maximum).contains(&value) {
        return Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Integer parameter is out of range : <{parameter}>"),
        ));
    }
    Ok(value)
}

fn media_reserved(tag: &str, parameter: &str, value: i32) -> Response {
    err(
        tag,
        400,
        &format!("400 Syntax Error: Integer parameter <{parameter}> is a reserved value {value}"),
    )
}

fn media_text(words: &[&str]) -> String {
    let mut text = words.join(" ").trim().to_owned();
    if text.starts_with('"') {
        if let Some(last_quote) = text.rfind('"').filter(|index| *index > 0) {
            text.remove(last_quote);
        }
        text.remove(0);
        text = text
            .replace("\\ ", " ")
            .replace("\\\"", "\"")
            .replace("\\\\", "\\");
    }
    text
}

fn parse_security_integer(tag: &str, value: &str, parameter: &str) -> Result<i32, Response> {
    let parsed = value
        .strip_prefix('$')
        .map_or_else(|| value.parse::<i32>(), |hex| i32::from_str_radix(hex, 16));
    parsed.map_err(|_| {
        err(
            tag,
            400,
            &format!("400 Syntax Error: Invalid integer parameter : <{parameter}>"),
        )
    })
}

fn parse_security_message(value: &str) -> Result<Vec<u8>, String> {
    let mut output = Vec::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            if !ch.is_ascii() {
                return Err("Message must contain ASCII or escaped byte values".to_string());
            }
            output.push(ch as u8);
            continue;
        }
        match chars.next() {
            Some('\\') => output.push(b'\\'),
            Some('n') => output.push(b'\n'),
            Some('r') => output.push(b'\r'),
            Some('t') => output.push(b'\t'),
            Some('x') => {
                let Some(high) = chars.next() else {
                    return Err("Bad escaped character".to_string());
                };
                let Some(low) = chars.next() else {
                    return Err("Bad escaped character".to_string());
                };
                let pair = format!("{high}{low}");
                output.push(
                    u8::from_str_radix(&pair, 16)
                        .map_err(|_| format!("For input string: \"{pair}\""))?,
                );
            }
            _ => return Err("Bad escaped character".to_string()),
        }
    }
    Ok(output)
}

fn parse_aircon_ward(tag: &str, target: &str, value: &str) -> Result<u8, Response> {
    match value.parse::<i32>() {
        Ok(value) => u8::try_from(value).map_err(|_| {
            err(
                tag,
                408,
                &format!("408 Operation failed: {target} (bad ward number: {value})"),
            )
        }),
        Err(_) => Err(err(
            tag,
            405,
            &format!("405 Parameter out of range: {target} (For input string: \"{value}\")"),
        )),
    }
}

fn parse_aircon_zones(tag: &str, target: &str, value: &str) -> Result<u8, Response> {
    let mut zones = 0u8;
    for token in value.split(',').filter(|token| !token.is_empty()) {
        let zone = token.parse::<i32>().map_err(|_| {
            err(
                tag,
                408,
                &format!(
                    "408 Operation failed: {target} (Zone List token is not a valid integer: {token})"
                ),
            )
        })?;
        if !(0..=6).contains(&zone) {
            return Err(err(
                tag,
                408,
                &format!("408 Operation failed: {target} (Zone index is out of range: {token})"),
            ));
        }
        zones |= 1 << zone;
    }
    Ok(zones)
}

fn parse_aircon_integer(
    tag: &str,
    value: &str,
    parameter: &str,
    range: Option<(i32, i32)>,
) -> Result<i32, Response> {
    let parsed = value.parse::<i32>().map_err(|_| {
        err(
            tag,
            400,
            &format!("400 Syntax Error: Invalid integer parameter : <{parameter}>"),
        )
    })?;
    if range.is_some_and(|(minimum, maximum)| !(minimum..=maximum).contains(&parsed)) {
        return Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Integer parameter is out of range : <{parameter}>"),
        ));
    }
    Ok(parsed)
}

fn parse_aircon_boolean(tag: &str, value: &str, parameter: &str) -> Result<bool, Response> {
    match value {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(err(
            tag,
            400,
            &format!("400 Syntax Error: Invalid boolean parameter : <{parameter}>"),
        )),
    }
}

/// Session-gate predicate for the optional shared-secret LOGIN gate: true
/// when the (verb, sub) path mutates durable state, unit memory, or the
/// session/lock tables, and therefore needs the per-connection LOGIN flag
/// while the gate is armed. Read-only verbs (GET/INFO/LIST/QUICKGET/scans/
/// serials/observed-label reads), most bus-control verbs (lighting/trigger/enable/clock/
/// temperature/label writes, DO methods, NET scans) and session-local
/// LOGIN/LOGOUT stay open.
///
/// Gated set, chosen against Service::handle dispatch + local_command:
/// - PP mutating verbs: LOCK/UNLOCK/CANCEL_LOCK/START/END/NEW/LOAD/
///   LOAD_FROM_FILE/SAVE/SAVE_TO_SOURCE/SET/RESET(_TO_DEFAULTS)/COPY.
///   Open: GET/INFO/LIST/LIST_LOCK/UNITS/QUICKGET/LIST_CATALOG_NUMBERS.
///   The check runs before dispatch, so the physical PP LOAD/SAVE/
///   SAVE_TO_SOURCE pre-gate branches are covered before any PCI I/O.
/// - PROJECT lifecycle verbs: NEW/LOAD/SAVE/CLOSE/DELETE/COPY/RENAME/
///   ARCHIVE/RESTORE/REPAIR. Open: LIST/USE/DIR. (Verbs outside the
///   local_command PROJECT arm already 502 when dormant; gating them keeps
///   the armed reading uniform.)
/// - DB mutating verbs: legacy DBADD/DBCOPY/DBCREATE/DBNEW/DBRENAMENET/
///   DBSET/DBUPDATE plus DBSETSAFE/DBSETXML/DBADDSAFE/DBCOPYSAFE/DBDELETE/
///   DBSAVE/DBLOAD/DBCREATE*/DBRENAMENETSAFE. Open: DBGET*/DBTAGLIST/
///   DBVALIDATE/DBVERIFY.
///   DB verbs mutate the same durable database PP SAVE persists to, so
///   leaving them open would bypass the gate.
/// - SET in all forms (unit readdress via the pre-gate Address branch and
///   scalar database sets via the model): every form mutates.
/// - LABEL CLEAR/CLEAREDLT (clear label caches/unit labels) and LABEL
///   KFIGET/KFISET. KFIGET is
///   operational rather than read-only: native C-Gate sends three parameter-
///   `0xFF` writes before its IDENTIFY. LIGHTING/TRIGGER/ENABLE label
///   writes stay open: they are bus-control SAL traffic with MQTT
///   equivalents, like lighting ON/OFF — gating them without gating MQTT
///   would be theater, while programming verbs have no MQTT equivalent.
/// - The ten state-changing AIRCON subcommands. HVAC control has no MQTT
///   equivalent in cmqttd. REFRESH is a read/state request and remains open,
///   as do the parent help endpoint and unknown syntax.
/// - The thirteen state-changing AUDIO subcommands. Audio control has no MQTT
///   equivalent in cmqttd. The six request/report forms remain open, as do
///   the parent help endpoint and unknown syntax.
/// - Security ARM/TAMPER/RAISE_ALARM/EMULATE_KEYPAD/DISPLAY_MESSAGE. These
///   controls have no MQTT equivalent. STATUS_REQUEST, REQUEST_ZONE_NAME,
///   parent help and unknown syntax remain open.
/// - Media Transport requests STATUS_REQUEST and ENUMERATE remain open.
///   Controls and bus-report injection have no MQTT equivalent and require
///   LOGIN while the optional gate is armed.
/// - Telephony CLEAR_DIVERSION/DIVERT/ISOLATE_SECONDARY_OUTLET/
///   REJECT_INCOMING_CALL. RECALL_LAST_NUMBER_REQUEST remains open as a
///   read/request operation, as do parent help and unknown syntax.
/// - SCENE RECORD (persists snapshots to the state file). SCENE PLAY stays
///   open (snapshot read plus bus control).
/// - CONFIG SET/LOAD/SAVE/OBSET/OBRESET mutate active values or durable
///   repository snapshots. Root help, GET, INFO and OBGET remain open.
/// - FILE UPLOAD/DELETE/MKDIR mutate the durable virtual FILE root. DIR/LS,
///   DOWNLOAD and SHA256 remain open.
/// - DO ... FactoryDefault (destructive KEYGL5 OEM programming control).
///   Other DO methods remain ordinary bus-control operations.
/// - DALI device-changing core/emergency commands when they execute, run in
///   AUTO mode, or cancel work. POLL/STATUS observations and group help stay
///   open. This gate is evaluated before the exact-once extended-CAL branch.
///
/// NET LOAD/SAVE need no entry: the local_command NET arm admits only
/// LIST|LIST_ALL|STATE, so they already fail closed with 502.
fn command_help(tag: &str, rows: &[&str]) -> Response {
    let mut rows = rows
        .iter()
        .map(|row| (*row).to_string())
        .collect::<Vec<_>>();
    let final_text = rows.pop().unwrap_or_else(|| "Help: ACCESS".to_string());
    Response {
        tag: tag.to_string(),
        lines: rows,
        final_text: format!("101 {final_text}"),
        status: 101,
    }
}

fn json_document(tag: &str, json: String) -> Response {
    Response {
        tag: tag.to_string(),
        lines: vec!["345-Begin of JSON".to_string(), format!("346-{json}")],
        final_text: "347 End of JSON".to_string(),
        status: 347,
    }
}

fn resolve_database_unit(
    model: &Server,
    current: Option<&str>,
    address: &str,
) -> Result<(String, u8, u8), (u16, String)> {
    let canonical = if address.starts_with("//") {
        address.to_string()
    } else {
        let Some(project) = current else {
            return Err((
                401,
                format!("401 Bad object or device ID: {address} (Project not found)"),
            ));
        };
        format!("//{project}/{}", address.trim_start_matches('/'))
    };
    if canonical.trim_start_matches('/').split('/').count() != 4 {
        return Err((400, "400 Syntax Error.".to_string()));
    }
    let Some((project, network, unit)) = Server::split_unit(&canonical) else {
        return Err((400, "400 Syntax Error.".to_string()));
    };
    let Some(network_model) = model
        .projects
        .get(&project)
        .and_then(|project| project.networks.get(&network))
    else {
        return Err((
            401,
            format!("401 Bad object or device ID: {address} (Network not found)"),
        ));
    };
    if !network_model.units.contains_key(&unit) {
        return Err((
            401,
            format!("401 Bad object or device ID: {address} (Unit not found)"),
        ));
    }
    Ok((project, network, unit))
}

fn nac_application_supported(application: u8) -> bool {
    (48..=127).contains(&application) || matches!(application, 202 | 203 | 206 | 228 | 238)
}

fn nac_tagmap_rows(
    model: &Server,
    project: &str,
    network: u8,
    network_name: &str,
) -> Vec<NacTagRow> {
    let mut rows = vec![NacTagRow {
        address: "0".to_string(),
        cbustagmap: NacTagMap {
            node: None,
            group: None,
            network: Some(network_name.to_string()),
            subgroup: None,
            application: None,
            levels: None,
        },
    }];
    let prefix = format!("//{project}/{network}/");
    let mut applications = BTreeMap::<u8, String>::new();
    let mut groups = BTreeMap::<(u8, u8), String>::new();
    for (path, value) in &model.db_fields {
        let Some(relative) = path
            .strip_prefix(&prefix)
            .and_then(|path| path.strip_suffix("/TagName"))
        else {
            continue;
        };
        let parts = relative.split('/').collect::<Vec<_>>();
        match parts.as_slice() {
            [application] => {
                if let Ok(application) = application.parse::<u8>() {
                    if nac_application_supported(application) {
                        applications.insert(application, value.clone());
                    }
                }
            }
            [application, group] => {
                if let (Ok(application), Ok(group)) =
                    (application.parse::<u8>(), group.parse::<u8>())
                {
                    if nac_application_supported(application) {
                        groups.insert((application, group), value.clone());
                    }
                }
            }
            _ => {}
        }
    }
    for (application, name) in &applications {
        rows.push(NacTagRow {
            address: format!("0/{application}"),
            cbustagmap: NacTagMap {
                node: None,
                group: None,
                network: Some(network_name.to_string()),
                subgroup: None,
                application: Some(name.clone()),
                levels: None,
            },
        });
    }
    for ((application, group), name) in groups {
        let parent = format!("//{project}/{network}/{application}/{group}");
        let mut levels = model
            .db_levels
            .values()
            .filter(|level| level.parent == parent)
            .map(|level| NacLevelRow {
                value: level.address,
                text: level.tag.clone(),
            })
            .collect::<Vec<_>>();
        levels.sort_by_key(|level| level.value);
        rows.push(NacTagRow {
            address: format!("0/{application}/{group}"),
            cbustagmap: NacTagMap {
                node: None,
                group: Some(name),
                network: Some(network_name.to_string()),
                subgroup: None,
                application: applications.get(&application).cloned(),
                levels: Some(levels),
            },
        });
    }
    rows.sort_by(|left, right| {
        let left_parts = left.address.split('/').count();
        let right_parts = right.address.split('/').count();
        left_parts
            .cmp(&right_parts)
            .then_with(|| compare_nac_address(&left.address, &right.address))
    });
    rows
}

fn compare_nac_address(left: &str, right: &str) -> std::cmp::Ordering {
    left.split('/')
        .filter_map(|part| part.parse::<u16>().ok())
        .cmp(right.split('/').filter_map(|part| part.parse::<u16>().ok()))
}

fn resolve_advisory_object(
    model: &Server,
    current: Option<&str>,
    address: &str,
) -> Result<String, (u16, String)> {
    if address.is_empty() || address.chars().any(char::is_whitespace) {
        return Err((400, "400 Syntax Error.".to_string()));
    }
    if let Some(oid) = address.strip_prefix('!') {
        let Some(project_name) = current else {
            return Err((401, format!("401 {address} (Object not found)")));
        };
        if let Some(project) = model.projects.get(project_name) {
            for (network_address, network) in &project.networks {
                if network.oid == oid {
                    return Ok(format!("//{project_name}/{network_address}"));
                }
                if let Some((unit_address, _)) =
                    network.units.iter().find(|(_, unit)| unit.oid == oid)
                {
                    return Ok(format!(
                        "//{project_name}/{network_address}/p/{unit_address}"
                    ));
                }
            }
        }
        if model.known_oids.contains(oid) && model.oid_in_current_project(oid) {
            return Ok(address.to_string());
        }
        return Err((401, format!("401 {address} (Object not found)")));
    }
    let canonical = if address.starts_with("//") {
        address.to_string()
    } else {
        let Some(project) = current else {
            return Err((401, format!("401 {address} (Project not found)")));
        };
        format!("//{project}/{}", address.trim_start_matches('/'))
    };
    let parts = canonical
        .trim_start_matches('/')
        .split('/')
        .collect::<Vec<_>>();
    let exists = match parts.as_slice() {
        [project] => model.projects.contains_key(*project),
        [project, network] => network.parse::<u8>().ok().is_some_and(|network| {
            model
                .projects
                .get(*project)
                .is_some_and(|project| project.networks.contains_key(&network))
        }),
        [project, network, kind, unit] if kind.eq_ignore_ascii_case("p") => {
            match (network.parse::<u8>(), unit.parse::<u8>()) {
                (Ok(network), Ok(unit)) => model
                    .projects
                    .get(*project)
                    .and_then(|project| project.networks.get(&network))
                    .is_some_and(|network| network.units.contains_key(&unit)),
                _ => false,
            }
        }
        _ => {
            model.objects.contains(&canonical)
                || model.db_fields.contains_key(&canonical)
                || model
                    .db_fields
                    .keys()
                    .any(|path| path.starts_with(&format!("{canonical}/")))
                || model
                    .db_levels
                    .values()
                    .any(|level| level.parent == canonical)
        }
    };
    exists
        .then_some(canonical)
        .ok_or_else(|| (401, format!("401 {address} (Object not found)")))
}

fn advisory_owner_name(owner: u64) -> String {
    if owner > u64::MAX / 2 {
        format!("direct{}", u64::MAX - owner)
    } else {
        format!("cmd{owner}")
    }
}

fn access_snapshot_name(model: &Server, words: &[&str]) -> String {
    words.get(2).map_or_else(
        || {
            config_parameter("access-control-file").map_or_else(
                || "access.txt".to_string(),
                |parameter| config_global_value(model, parameter),
            )
        },
        |name| (*name).to_string(),
    )
}

fn valid_access_snapshot_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with(['/', '\\', '~'])
        && !name.contains("..")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

async fn resolve_access_address(address: &str) -> Result<Vec<std::net::IpAddr>, ()> {
    if address.is_empty()
        || address.len() > 253
        || address.chars().any(char::is_control)
        || address.to_ascii_lowercase().ends_with(".invalid")
    {
        return Err(());
    }
    if let Ok(address) = address.parse() {
        return Ok(vec![address]);
    }
    let result = tokio::time::timeout(Duration::from_secs(2), lookup_host((address, 0)))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    let mut addresses = result.map(|socket| socket.ip()).collect::<Vec<_>>();
    addresses.sort();
    addresses.dedup();
    if addresses.is_empty() {
        Err(())
    } else {
        Ok(addresses)
    }
}

fn connection_access_level(model: &Server, client: &ClientState) -> CgateAccessLevel {
    // ACCESS did not exist in older cmqttd state. Keep those repositories and
    // fresh installs reachable through Docker/NAT until an operator explicitly
    // adds, deletes, or loads address policy. A user-only policy does not alter
    // connection admission.
    if !model.access_admission_enforced {
        return CgateAccessLevel::Clipsal;
    }
    // Direct Service::handle callers have no socket metadata. Treat them as
    // the historical loopback administrator used by embedded/unit callers.
    let (Some(local), Some(remote)) = (client.local_address, client.remote_address) else {
        return CgateAccessLevel::Clipsal;
    };
    let matched = peer_access_level(model, local, remote);
    // cmqttd's default listener is loopback-only. Keep that recovery path
    // available even after an empty LOAD/DELETE sequence; unlike the vendor
    // daemon, a bad access row must never poison or permanently brick the
    // command listener.
    if matched == CgateAccessLevel::None && local.is_loopback() && remote.is_loopback() {
        CgateAccessLevel::Clipsal
    } else {
        matched
    }
}

/// Highest live interface/remote ACCESS row matching one socket, as native
/// `u.a(Socket)` computes it for every new command or event peer. Existing
/// sessions keep the level captured at connect until LOGIN/LOGOUT.
fn peer_access_level(
    model: &Server,
    local: std::net::IpAddr,
    remote: std::net::IpAddr,
) -> CgateAccessLevel {
    if !model.access_admission_enforced {
        return CgateAccessLevel::Clipsal;
    }
    model
        .access_entries
        .iter()
        .filter(|entry| entry.matches_interface(local) || entry.matches_remote(remote))
        .map(AccessEntry::level)
        .max()
        .unwrap_or(CgateAccessLevel::None)
}

fn requires_programming_auth(verb: &str, sub: &str, words: &[String]) -> bool {
    if legacy::minimum(verb).is_some() {
        return true;
    }
    match verb {
        "ACCESSCONTROL" | "ACCESS_CONTROL" => matches!(sub, "CLOSE" | "LOCK"),
        "RECALL" | "GETSTATUS" | "ID" | "SEND" | "START_BACKGROUND_JOB" => true,
        "SHUTDOWN" | "RESTART" | "CONFIRM" | "RUN" | "STOP" | "TEST_SPAM" => true,
        "LOG" => sub == "EXTRACT",
        "CONVERTUNIT" => sub == "CONVERT",
        "BROADCAST_EVENT" => true,
        "ACCESS" => matches!(sub, "ADD" | "DELETE" | "LOAD" | "SAVE"),
        "CONFIG" => matches!(sub, "SET" | "LOAD" | "SAVE" | "OBSET" | "OBRESET"),
        "FILE" => matches!(sub, "UPLOAD" | "DELETE" | "MKDIR"),
        "PORT" => matches!(sub, "CNISCAN" | "CNISCAN2" | "PROBE" | "REFRESH"),
        "MEASUREMENT" => sub == "DATA",
        "AIRCON" => is_aircon_subcommand(sub) && sub != "REFRESH",
        "AUDIO" => {
            is_audio_subcommand(sub)
                && !matches!(
                    sub,
                    "CURRENT_FEED"
                        | "OUTPUT_DEVICE_STATUS_REQUEST"
                        | "OUTPUT_ERROR_CODE"
                        | "REQUEST_CURRENT_FEED"
                        | "ZONE_DESCRIPTOR_REQUEST"
                        | "ZONE_FEED_LABEL_REQUEST"
                )
        }
        "SECURITY" => {
            is_security_subcommand(sub) && !matches!(sub, "STATUS_REQUEST" | "REQUEST_ZONE_NAME")
        }
        "MEDIATRANSPORT" => {
            is_mediatransport_subcommand(sub) && !matches!(sub, "STATUS_REQUEST" | "ENUMERATE")
        }
        "TELEPHONY" => is_telephony_subcommand(sub) && sub != "RECALL_LAST_NUMBER_REQUEST",
        "IDENTIFY" => is_identify_subcommand(sub),
        "SHORTMESSAGE" => sub == "SEND",
        "EREPORT" => sub == "MESSAGE",
        "DALI" => dali_requires_programming_auth(words),
        "PP" => matches!(
            sub,
            "LOCK"
                | "UNLOCK"
                | "CANCEL_LOCK"
                | "START"
                | "END"
                | "NEW"
                | "LOAD"
                | "LOAD_FROM_FILE"
                | "SAVE"
                | "SAVE_TO_SOURCE"
                | "SET"
                | "RESET"
                | "RESET_TO_DEFAULTS"
                | "COPY"
                | "WRITE_PATCH"
                | "SET_RAW_DATA"
                | "RELOAD_CATALOG"
        ),
        "PROGRAMMER" => matches!(
            sub,
            "CREATE" | "DELETE" | "ADD_INSTRUCTION" | "CANCEL_INSTRUCTION" | "TEST" | "TRIGGER"
        ),
        "DEPLOY_QUEUE" => matches!(sub, "ADD" | "DELETE" | "DELETE_ALL" | "RETRY"),
        "PROJECT" => matches!(
            sub,
            "NEW"
                | "LOAD"
                | "SAVE"
                | "START"
                | "STOP"
                | "CLOSE"
                | "DELETE"
                | "COPY"
                | "RENAME"
                | "ARCHIVE"
                | "RESTORE"
                | "REPAIR"
        ),
        "EVENT_CHANNEL" => matches!(sub, "SUB" | "UNSUB"),
        "LOCK" | "UNLOCK" => true,
        "CMQTT" => {
            sub == "MOVE-JOURNAL"
                && words
                    .get(2)
                    .is_some_and(|action| matches!(action.as_str(), "VERIFY" | "CLEAR"))
        }
        "CGL" => sub == "IMPORT",
        "REPOSITORY" => sub == "USE",
        "SET" | "NEW" => true,
        "NET" => matches!(
            sub,
            "CREATE"
                | "DELETE"
                | "FLUSH"
                | "LEARN"
                | "LOAD"
                | "OPEN"
                | "CLOSE"
                | "RENAME"
                | "SAVE"
                | "SET_PROJECT_IDENTIFY"
                | "UNRAVEL"
                | "UNRAVELUNIT"
        ),
        "NETWORK" => sub == "LOCATE",
        "LABEL" => matches!(sub, "CLEAR" | "CLEAREDLT" | "KFIGET" | "KFISET"),
        "SCENE" => sub == "RECORD",
        "DO" => words
            .get(2)
            .is_some_and(|method| matches!(method.as_str(), "FACTORYDEFAULT" | "UNRAVEL")),
        "DBADD" | "DBCOPY" | "DBCREATE" | "DBNEW" | "DBRENAMENET" | "DBRENAMENETSAFE" | "DBSET"
        | "DBSETSAFE" | "DBSETXML" | "DBUPDATE" | "DBADDSAFE" | "DBCOPYSAFE" | "DBDELETE"
        | "DBSAVE" | "DBLOAD" | "DBCREATENET" | "DBCREATEAPP" | "DBCREATEGROUP"
        | "DBCREATEUNIT" => true,
        _ => false,
    }
}

fn dali_requires_programming_auth(words: &[String]) -> bool {
    if let (Some(group), Some(command)) = (words.get(1), words.get(2)) {
        match group.as_str() {
            "CATALOG" => return command == "RELOAD",
            "ERROR_REPORTING" | "MEASUREMENT" => {
                return command.starts_with("SET_");
            }
            "GATEWAY" => {
                let mutating = matches!(
                    command.as_str(),
                    "FACTORY_RESET"
                        | "LOAD_PRESET"
                        | "RESTART"
                        | "SAVE_TO_NVM"
                        | "PAGED_STORE"
                        | "SET_EXTENDED_PARAMETERS"
                        | "WRITE_EXTENDED_PARAMETERS"
                        | "SET_PRIMARY_ADDRESS"
                        | "SET_VIRTUAL_GROUP"
                );
                if !mutating {
                    return false;
                }
                if matches!(
                    command.as_str(),
                    "FACTORY_RESET" | "LOAD_PRESET" | "RESTART" | "SAVE_TO_NVM"
                ) {
                    return !matches!(
                        words.get(3).map(String::as_str),
                        Some(
                            "POLL"
                                | "P"
                                | "PO"
                                | "POL"
                                | "STATUS"
                                | "S"
                                | "ST"
                                | "STA"
                                | "STAT"
                                | "STATU"
                        )
                    );
                }
                return true;
            }
            "SESSION" => {
                return !matches!(command.as_str(), "LIST" | "GET" | "MULTIGET");
            }
            _ => {}
        }
    }
    let (command_index, mode_index) = if words.get(1).is_some_and(|word| word == "EMERGENCY") {
        (2, 3)
    } else {
        (1, 2)
    };
    let Some(command) = words.get(command_index).map(String::as_str) else {
        return false;
    };
    let mutating = matches!(
        command,
        "FACTORY_RESET"
            | "ADDRESS_UNKNOWN"
            | "REASSIGN_ONE"
            | "SWAP_TWO"
            | "REPLACE_BAD"
            | "REMOVE_MANY"
            | "WINK_ECG_ON"
            | "WINK_ECG_OFF"
            | "RECALL_MAX"
            | "RECALL_MIN"
            | "RECALL_OFF"
            | "RECALL_MAX_MANY"
            | "RECALL_OFF_MANY"
            | "TRIGGER_SCENE"
            | "SET_SCENE_VALUES_LOW"
            | "SET_SCENE_VALUES_HIGH"
            | "SET_SCENE_LEVEL_MANY"
            | "SET_MIN_MANY"
            | "SET_MAX_MANY"
            | "SET_RECOVERY_MANY"
            | "SET_FAILURE_MANY"
            | "SET_GROUP_MANY"
            | "REMOVE_GROUP_MANY"
            | "SET_COMMON_PARAMS"
            | "SET_LED_PARAMS"
            | "SET_COLOUR_TEMPERATURE"
            | "SET_COLOUR_POWER_FAIL_PARAMS"
            | "SET_PARAMS"
            | "SET_LEVEL_MANY"
            | "SET_PROLONG_MANY"
            | "SET_TEST_TIMEOUT_MANY"
            | "START_FUNCTION_TEST"
            | "START_DURATION_TEST"
            | "STOP_TEST"
            | "REST"
            | "INHIBIT"
            | "RELIGHT"
            | "UPDATE_TEST_STATUS"
    );
    if !mutating {
        return false;
    }
    !matches!(
        words.get(mode_index).map(String::as_str),
        Some("POLL" | "P" | "PO" | "POL" | "STATUS" | "S" | "ST" | "STA" | "STAT" | "STATU")
    )
}

// Positions belong to address operands, never to payloads, option values or
// local event/session strings. Both qualified and admitted bare paths matter.
fn independent_network_target_index(verb: &str, sub: &str) -> Option<usize> {
    match verb {
        "GET" | "GETSTATE" | "SET" | "SHOW" | "TREE" | "TREEXML" | "TREEXMLDETAIL" | "DO"
        | "ON" | "OFF" | "RAMP" | "TERMINATERAMP" => Some(1),
        "LIGHTING" | "TRIGGER" | "ENABLE" | "LABEL" | "ACCESS_CONTROL" | "ACCESSCONTROL"
        | "AIRCON" | "AUDIO" | "CLOCK" | "TEMPERATURE" | "MEASUREMENT" | "MEDIATRANSPORT"
        | "SECURITY" | "SHORTMESSAGE" | "TELEPHONY" | "EREPORT" | "IDENTIFY" | "UNIT" => Some(2),
        "NET" | "NETWORK"
            if !matches!(
                sub,
                "CREATE" | "DELETE" | "RENAME" | "LOAD" | "SAVE" | "LIST" | "LIST_ALL" | "?"
            ) =>
        {
            Some(2)
        }
        "PP" if matches!(sub, "LOAD" | "SAVE" | "LOCK") => Some(3),
        _ => None,
    }
}

fn local_command(words: &[&str], upper: &[String], model: &Server) -> bool {
    let verb = upper.first().map(String::as_str).unwrap_or("");
    let sub = upper.get(1).map(String::as_str).unwrap_or("");
    match verb {
        "NOOP" | "APIVER" | "HELP" | "COMMANDS" | "BROADCAST_EVENT" | "NEW" | "OID" | "REPORT"
        | "SHOW" | "TREE" | "TREEXML" | "TREEXMLDETAIL" | "DBGET" | "DBGETXML" | "DBADD"
        | "DBCOPY" | "DBCREATE" | "DBNEW" | "DBUPDATE" | "DBVERIFY" | "DBNETWORKPATH"
        | "DBRENAMENET" | "DBRENAMENETSAFE" | "DBSET" | "DBTAGLIST" | "DBSETSAFE" | "DBSETXML"
        | "DBADDSAFE" | "DBCOPYSAFE" | "DBDELETE" | "DBVALIDATE" | "DBSAVE" | "DBLOAD"
        | "DBGETNET" | "DBGETAPP" | "DBGETGROUP" | "DBGETUNIT" | "DBCREATENET" | "DBCREATEAPP"
        | "DBCREATEGROUP" | "DBCREATEUNIT" => true,
        "CONVERTUNIT" => matches!(sub, "CHECK" | "CONVERT"),
        "PROJECT" => matches!(
            sub,
            "LIST"
                | "USE"
                | "LOAD"
                | "SAVE"
                | "DIR"
                | "NEW"
                | "CLOSE"
                | "COPY"
                | "DELETE"
                | "RENAME"
                | "ARCHIVE"
                | "RESTORE"
        ),
        // GET is read-only. Application and live-lighting special cases are
        // handled above; the model supplies cached network and unit fields.
        "GET" => words.len() >= 3,
        // Exact native-evidenced Toolkit preparation. Address mutation is
        // intercepted above and remains the only physical scalar SET form;
        // other non-Address SET fields stay fail-closed.
        "SET" => words
            .get(2)
            .is_some_and(|field| field.eq_ignore_ascii_case("Retries")),
        "NET" => matches!(sub, "LIST" | "LIST_ALL" | "STATE" | "TREE"),
        "REPOSITORY" => sub == "USE",
        "TRANSFORM" => matches!(
            sub,
            "MIGRATE_SQL" | "PROJECT" | "SQL_TO_XML" | "SQL_TO_XML_CGATE2" | "XML_TO_SQL"
        ),
        "FILE" => matches!(
            sub,
            "UPLOAD" | "DOWNLOAD" | "SHA256" | "DIR" | "LS" | "DELETE" | "MKDIR"
        ),
        "PP" => match sub {
            "LOAD" | "SAVE" => words.get(3).is_some_and(|p| p.starts_with("/db/")),
            "SAVE_TO_SOURCE" => words
                .get(2)
                .and_then(|s| model.sessions.get(*s))
                .and_then(|s| s.source.as_ref())
                .is_some_and(|p| p.starts_with("/db/")),
            ""
            | "?"
            | "LOCK"
            | "UNLOCK"
            | "CANCEL_LOCK"
            | "LIST_LOCK"
            | "UNITS"
            | "START"
            | "END"
            | "NEW"
            | "GET"
            | "SET"
            | "INFO"
            | "DEBUG"
            | "GET_RAW_DATA"
            | "SET_RAW_DATA"
            | "GET_UNIT_CATALOG"
            | "GET_UNIT_SPEC"
            | "CATALOG_INFO"
            | "LIST_CATALOG_NUMBERS"
            | "PATCH_VERSION"
            | "RELOAD_CATALOG"
            | "LOAD_FROM_FILE"
            | "RESET_TO_DEFAULTS"
            | "LIST"
            | "QUICKGET"
            | "COPY" => true,
            _ => false,
        },
        "PROGRAMMER" => matches!(
            sub,
            "" | "?"
                | "ADD_INSTRUCTION"
                | "CANCEL_INSTRUCTION"
                | "CREATE"
                | "DELETE"
                | "LIST"
                | "STATUS"
                | "TEST"
                | "TRIGGER"
        ),
        "DEPLOY_QUEUE" => matches!(
            sub,
            "" | "?" | "ADD" | "DELETE" | "DELETE_ALL" | "LIST" | "RETRY"
        ),
        _ => false,
    }
}

fn command_token(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'"' | b'\\'))
    {
        return value.to_string();
    }
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace(' ', "\\ ")
    )
}

fn internal_command(tag: &str, family: &str, operation: &str, arguments: &[String]) -> String {
    let tail = arguments
        .iter()
        .map(|argument| command_token(argument))
        .collect::<Vec<_>>()
        .join(" ");
    if tail.is_empty() {
        format!("[{tag}] {family} {operation}")
    } else {
        format!("[{tag}] {family} {operation} {tail}")
    }
}

fn database_refresh_target(raw: &str, project: &str, model: &Server) -> Option<u8> {
    let abbreviated_unit = raw.starts_with("p/");
    let qualified = if raw.starts_with("//") {
        raw.trim_end_matches('/').to_string()
    } else if let Some(rest) = raw.strip_prefix("p/") {
        // Manual spelling for a unit target: p/NETWORK/UNIT.
        format!("//{project}/{rest}")
    } else {
        format!("//{project}/{}", raw.trim_matches('/'))
    };
    let parts = qualified.strip_prefix("//")?.split('/').collect::<Vec<_>>();
    let record = model.projects.get(project)?;
    let resolve = |value: &str| {
        value.parse::<u8>().ok().or_else(|| {
            record
                .networks
                .iter()
                .find(|(_, network)| network.name.eq_ignore_ascii_case(value))
                .map(|(address, _)| *address)
        })
    };
    let resolves_unit = |network: u8, value: &str| {
        value.parse::<u8>().is_ok()
            || record.networks.get(&network).is_some_and(|record| {
                record.units.values().any(|unit| {
                    unit.fields
                        .get("TagName")
                        .or_else(|| unit.fields.get("UnitName"))
                        .is_some_and(|name| name.eq_ignore_ascii_case(value))
                })
            })
    };
    match parts.as_slice() {
        [target_project, network] if *target_project == project => {
            let network = resolve(network)?;
            record.networks.contains_key(&network).then_some(network)
        }
        [target_project, network, marker, unit]
            if *target_project == project && marker.eq_ignore_ascii_case("p") =>
        {
            let network = resolve(network)?;
            (record.networks.contains_key(&network) && resolves_unit(network, unit))
                .then_some(network)
        }
        // Normalized p/NETWORK/UNIT becomes //PROJECT/NETWORK/UNIT; retain
        // the manual's unusual spelling without accepting arbitrary triples.
        [target_project, network, unit] if *target_project == project && abbreviated_unit => {
            let network = resolve(network)?;
            (record.networks.contains_key(&network) && resolves_unit(network, unit))
                .then_some(network)
        }
        _ => None,
    }
}

fn parse_application(value: &str) -> Option<u8> {
    value.strip_prefix('$').map_or_else(
        || value.parse().ok(),
        |hex| u8::from_str_radix(hex, 16).ok(),
    )
}

fn open_reachable_networks(model: &mut Server, project_name: &str, root: u8) {
    let Some(project) = model.projects.get(project_name) else {
        return;
    };
    let reachable = project
        .networks
        .keys()
        .copied()
        .filter(|target| network_path(project, root, *target).is_ok())
        .collect::<Vec<_>>();
    if let Some(project) = model.projects.get_mut(project_name) {
        for address in reachable {
            if let Some(network) = project.networks.get_mut(&address) {
                network.state = NetworkState::Open;
            }
        }
    }
}

fn parse_temperature(value: &str) -> Option<f64> {
    let unsigned = value.strip_prefix('+').unwrap_or(value);
    let mut parts = unsigned.split('.');
    let whole = parts.next()?;
    let fraction = parts.next();
    if parts.next().is_some()
        || whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || fraction
            .is_some_and(|part| part.len() != 1 || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let temperature = value.parse::<f64>().ok()?;
    (temperature.is_finite() && (0.0..=63.75).contains(&temperature)).then_some(temperature)
}

fn format_temperature(value: f64) -> String {
    let mut value = format!("{value:.2}");
    while value.contains('.') && value.ends_with('0') {
        value.pop();
    }
    if value.ends_with('.') {
        value.pop();
    }
    value
}

fn identity_text(data: &[u8], field: &str) -> io::Result<String> {
    let value = std::str::from_utf8(data)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("invalid {field}")))?
        .trim_matches([' ', '\0'])
        .to_string();
    if value.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("empty {field}"),
        ));
    }
    Ok(value)
}

fn serial_number(data: &[u8]) -> io::Result<Option<String>> {
    if data.len() != 12 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IDENTIFY4 reply must contain exactly twelve bytes",
        ));
    }
    let packed = u32::from_be_bytes(data[5..9].try_into().unwrap());
    if matches!(packed, 0 | u32::MAX) {
        return Ok(None);
    }
    Ok(Some(format!("{}.{}", packed >> 12, packed & 0xfff)))
}

/// Native C-Gate 3.4.0.2001 `NetVoltage` text for one twelve-byte IDENTIFY4
/// extended diagnostic summary: CBus2Unit.a() truncates
/// `byte9 * 0.15904 + 0.5 + 0.05` to one decimal place. The value is what the
/// unit reports; cmqttd adds no electrical model.
fn net_voltage_text(data: &[u8]) -> Option<String> {
    if data.len() != 12 {
        return None;
    }
    let tenths = ((f64::from(data[9]) * 0.15904 + 0.5 + 0.05) * 10.0) as u32;
    Some(format!("{}.{}", tenths / 10, tenths % 10))
}

fn known_serials(replies: &[Vec<u8>]) -> io::Result<HashSet<String>> {
    replies
        .iter()
        .filter_map(|reply| serial_number(reply).transpose())
        .collect()
}

fn mmi_state_is_present_non_error(state: u8) -> bool {
    matches!(state, 1 | 2)
}

fn parse_interface_spec(specification: &str) -> Option<(&str, &str)> {
    let (interface_type, address) = specification.split_once('@')?;
    if interface_type.is_empty() || address.is_empty() || address.contains('@') {
        return None;
    }
    Some((interface_type, address))
}

async fn project_identify_candidate(pci: &Arc<PciClient>, address: u8) -> io::Result<()> {
    pci.identify_first(address, 1)
        .await?
        .ok_or_else(|| io::Error::other("unit type did not reply"))
        .and_then(|data| identity_text(&data, "unit type"))?;
    pci.identify_first(address, 2)
        .await?
        .ok_or_else(|| io::Error::other("firmware version did not reply"))
        .and_then(|data| identity_text(&data, "firmware version"))?;
    let _applications = pci.recall_parameter(address, 33, 2).await?;
    Ok(())
}

async fn syncnew_identity(pci: &Arc<PciClient>, address: u8) -> io::Result<Unit> {
    syncnew_identity_routed(pci, &[], address).await
}

async fn syncnew_identity_routed(
    pci: &Arc<PciClient>,
    route: &[u8],
    address: u8,
) -> io::Result<Unit> {
    let unit_type = if route.is_empty() {
        pci.identify_first(address, 1).await
    } else {
        pci.identify_first_routed(route, address, 1).await
    }?
    .ok_or_else(|| io::Error::other("unit type did not reply"))
    .and_then(|data| identity_text(&data, "unit type"))?;
    let firmware = if route.is_empty() {
        pci.identify_first(address, 2).await
    } else {
        pci.identify_first_routed(route, address, 2).await
    }?
    .ok_or_else(|| io::Error::other("firmware version did not reply"))
    .and_then(|data| identity_text(&data, "firmware version"))?;
    let replies = if route.is_empty() {
        pci.identify_all(address, 4).await
    } else {
        pci.identify_all_routed(route, address, 4).await
    }?;
    if replies.len() > 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "multiple serial identity replies",
        ));
    }
    let serial = replies
        .first()
        .map(|reply| serial_number(reply))
        .transpose()?
        .flatten()
        .unwrap_or_default();
    let mut unit = Unit::blank(address, "");
    unit.unit_type = unit_type;
    unit.firmware = firmware;
    unit.serial = serial;
    Ok(unit)
}

fn syncnew_unit_detail(unit: &Unit) -> String {
    let serial = if unit.serial.is_empty() {
        "{none}"
    } else {
        &unit.serial
    };
    format!(
        "New Unit Found: address={} type={} version={} serial={serial}",
        unit.address, unit.unit_type, unit.firmware
    )
}

fn syncnew_response(tag: &str, mut statuses: Vec<(u16, String)>) -> Response {
    let (status, detail) = statuses
        .pop()
        .expect("NET SYNCNEW always emits a final status");
    let lines = statuses
        .into_iter()
        .map(|(code, detail)| format!("{code}-{}", syncnew_status_text(code, &detail)))
        .collect();
    Response {
        tag: tag.to_string(),
        lines,
        final_text: format!("{status} {}", syncnew_status_text(status, &detail)),
        status,
    }
}

fn syncnew_status_text(status: u16, detail: &str) -> String {
    if status == 408 {
        format!("Operation failed: {detail}")
    } else {
        detail.to_string()
    }
}

async fn physical_serial_inventory(
    pci: &Arc<PciClient>,
    states: &[u8],
    route: &[u8],
) -> io::Result<BTreeMap<u8, Vec<String>>> {
    if states.len() != 256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "installation MMI must cover all 256 addresses",
        ));
    }
    let mut inventory = BTreeMap::new();
    for (address, state) in states.iter().enumerate() {
        if *state == 0 {
            continue;
        }
        let address = address as u8;
        let replies = identify_all_for_route(pci, route, address, 4).await?;
        let mut serials = replies
            .iter()
            .map(|reply| {
                serial_number(reply)?.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("address {address} returned an unknown serial"),
                    )
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        serials.sort();
        if serials.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("address {address} did not return a serial"),
            ));
        }
        if serials.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("address {address} returned a duplicate serial response"),
            ));
        }
        inventory.insert(address, serials);
    }
    Ok(inventory)
}

async fn install_mmi_for_route(pci: &Arc<PciClient>, route: &[u8]) -> io::Result<Vec<u8>> {
    if route.is_empty() {
        pci.install_mmi().await
    } else {
        pci.install_mmi_routed(route).await
    }
}

async fn identify_all_for_route(
    pci: &Arc<PciClient>,
    route: &[u8],
    address: u8,
    attribute: u8,
) -> io::Result<Vec<Vec<u8>>> {
    if route.is_empty() {
        pci.identify_all(address, attribute).await
    } else {
        pci.identify_all_routed(route, address, attribute).await
    }
}

/// Admit the configured project's already-saved XML into the modeled database.
/// The original importer kept PP values but lost the PP element shape and all
/// Application/Group DLT tags. Both omissions made a read-only DBGETXML
/// network response unsuitable for project-label enumeration. This seeding is
/// done once for old durable state; subsequent database state is authoritative.
fn seed_project_xml_metadata(model: &mut Server, xml: &str, project_name: &str) -> io::Result<()> {
    const MAX_OBJECTS: usize = 4096;
    const MAX_UNIT_XML: usize = 256 * 1024;
    const MAX_DLT_XML: usize = 64 * 1024;
    let document = roxmltree::Document::parse(xml)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let field = |node: roxmltree::Node<'_, '_>, name: &str| -> String {
        node.children()
            .find(|child| child.has_tag_name(name))
            .and_then(|child| child.text())
            .or_else(|| node.attribute(name))
            .unwrap_or("")
            .to_string()
    };
    let project = document
        .descendants()
        .find(|node| {
            node.has_tag_name("Project")
                && if node.children().any(|child| child.has_tag_name("TagName")) {
                    field(*node, "TagName") == project_name
                } else {
                    field(*node, "Address") == project_name
                }
        })
        .ok_or_else(|| io::Error::other("configured project absent from project XML"))?;
    let mut object_count = 0;
    let mut complete = true;
    for network in project
        .children()
        .filter(|node| node.has_tag_name("Network"))
    {
        let key = field(network, "Address");
        if model
            .projects
            .get(project_name)
            .is_some_and(|project| project.tag_networks.contains_key(&key))
        {
            continue;
        }
        let address = key.parse::<u8>().map_err(io::Error::other)?;
        let Some(stored_network) = model
            .projects
            .get(project_name)
            .and_then(|project| project.networks.get(&address))
        else {
            continue;
        };
        let units = stored_network.units.clone();
        let network_path = format!("//{project_name}/{address}");
        for unit in network.children().filter(|node| node.has_tag_name("Unit")) {
            let unit_address = field(unit, "Address")
                .parse::<u8>()
                .map_err(io::Error::other)?;
            let Some(stored_unit) = units.get(&unit_address) else {
                continue;
            };
            if stored_unit.unit_type != field(unit, "UnitType")
                || stored_unit.firmware != field(unit, "FirmwareVersion")
            {
                continue;
            }
            let template =
                xml_fragment_with_inherited_namespaces(unit, xml).map_err(io::Error::other)?;
            if template.len() > MAX_UNIT_XML {
                return Err(io::Error::other("imported Unit XML exceeds 256 KiB"));
            }
            let key = Server::unit_document_key(project_name, &stored_unit.oid);
            model.unit_documents.entry(key.clone()).or_insert(template);
            let pp = unit
                .children()
                .filter(|child| child.has_tag_name("PP"))
                .filter_map(|child| child.attribute("Name").map(str::to_string))
                .collect();
            model.unit_pp_fields.entry(key.clone()).or_insert(pp);
            let values = unit
                .children()
                .filter(|child| child.has_tag_name("PP"))
                .filter_map(|child| {
                    Some((
                        child.attribute("Name")?.to_string(),
                        child.attribute("Value")?.to_string(),
                    ))
                })
                .collect();
            model.unit_pp_values.entry(key).or_insert(values);
        }
        for application in network
            .children()
            .filter(|node| node.has_tag_name("Application"))
        {
            object_count += 1;
            if object_count > MAX_OBJECTS {
                return Err(io::Error::other(
                    "configured application/group count exceeds 4096",
                ));
            }
            let application_address = field(application, "Address")
                .parse::<u8>()
                .map_err(io::Error::other)?;
            let application_path = format!("{network_path}/{application_address}");
            seed_imported_object(
                model,
                project_name,
                &network_path,
                &application_path,
                "Application",
                application_address,
            );
            for group in application
                .children()
                .filter(|node| node.has_tag_name("Group"))
            {
                object_count += 1;
                if object_count > MAX_OBJECTS {
                    return Err(io::Error::other(
                        "configured application/group count exceeds 4096",
                    ));
                }
                let group_address = field(group, "Address")
                    .parse::<u8>()
                    .map_err(io::Error::other)?;
                let group_path = format!("{application_path}/{group_address}");
                let created = seed_imported_object(
                    model,
                    project_name,
                    &application_path,
                    &group_path,
                    "Group",
                    group_address,
                );
                if group.children().any(|node| {
                    node.is_element()
                        && node.tag_name().name() == "TagsDLT"
                        && node.tag_name().namespace().is_some()
                }) {
                    return Err(io::Error::other(
                        "imported TagsDLT has an unsupported default namespace",
                    ));
                }
                let tags = group
                    .children()
                    .filter(|node| node.has_tag_name("TagsDLT"))
                    .collect::<Vec<_>>();
                if tags.len() > 1 {
                    return Err(io::Error::other(
                        "imported Group has duplicate TagsDLT collections",
                    ));
                }
                if let Some(tags) = tags.first() {
                    if tags.descendants().any(|node| {
                        node.is_element()
                            && node.tag_name().name() == "TagDLT"
                            && node.tag_name().namespace().is_some()
                    }) {
                        return Err(io::Error::other(
                            "imported TagDLT has an unsupported default namespace",
                        ));
                    }
                    if let Some(oid) = created {
                        let snippet = xml_fragment_with_inherited_namespaces(*tags, xml)
                            .map_err(io::Error::other)?;
                        if snippet.len() > MAX_DLT_XML {
                            return Err(io::Error::other("imported TagsDLT XML exceeds 64 KiB"));
                        }
                        let key = Server::unit_document_key(project_name, &oid);
                        model
                            .db_xml_extras
                            .entry(key)
                            .or_default()
                            .children
                            .push(snippet);
                    } else if tags.children().any(|node| node.has_tag_name("TagDLT")) {
                        // A legacy durable Group may have been edited after
                        // import, including an intentional DLT clear. Preserve
                        // it, but do not certify the resulting snapshot as a
                        // complete import when no explicit TagsDLT survived.
                        let has_durable_tags = model
                            .db_pending
                            .values()
                            .find(|object| {
                                object.project == project_name
                                    && object.path.as_deref() == Some(group_path.as_str())
                            })
                            .and_then(|object| {
                                model
                                    .db_xml_extras
                                    .get(&Server::unit_document_key(project_name, &object.oid))
                            })
                            .is_some_and(|extras| {
                                extras.children.iter().any(|child| {
                                    roxmltree::Document::parse(child).is_ok_and(|document| {
                                        document.root_element().has_tag_name("TagsDLT")
                                    })
                                })
                            });
                        if !has_durable_tags {
                            complete = false;
                        }
                    }
                }
            }
        }
    }
    model.saved_project_group_dlt_labels_complete = complete;
    Ok(())
}

/// Return a new OID only when the imported addressable object was absent.
/// Existing durable Group edits are never replaced by configured XML.
fn seed_imported_object(
    model: &mut Server,
    project: &str,
    parent: &str,
    path: &str,
    element: &str,
    address: u8,
) -> Option<String> {
    let tag = model.db_fields.get(&format!("{path}/TagName"))?.clone();
    if model
        .db_pending
        .values()
        .any(|object| object.project == project && object.path.as_deref() == Some(path))
    {
        return None;
    }
    let oid = loop {
        let candidate = fresh_oid();
        if model.known_oids.insert(candidate.clone()) {
            break candidate;
        }
    };
    model.objects.insert(path.to_string());
    model.objects.insert(format!("!{oid}"));
    model.db_pending.insert(
        Server::unit_document_key(project, &oid),
        DbPendingObject {
            oid: oid.clone(),
            project: project.to_string(),
            parent: parent.to_string(),
            element: element.to_string(),
            fields: HashMap::from([
                ("Address".to_string(), address.to_string()),
                ("TagName".to_string(), tag),
            ]),
            path: Some(path.to_string()),
            xml_order: None,
        },
    );
    Some(oid)
}

fn import_project(xml: &str, network_name: Option<&str>) -> io::Result<(Server, String, u8)> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let field = |n: roxmltree::Node<'_, '_>, name: &str| -> String {
        n.children()
            .find(|c| c.has_tag_name(name))
            .and_then(|c| c.text())
            .or_else(|| n.attribute(name))
            .unwrap_or("")
            .to_string()
    };
    let p = doc
        .descendants()
        .find(|n| n.has_tag_name("Project"))
        .ok_or_else(|| io::Error::other("project XML has no Project"))?;
    let name = if p.children().any(|n| n.has_tag_name("TagName")) {
        field(p, "TagName")
    } else {
        field(p, "Address")
    };
    if !valid_name(&name) {
        return Err(io::Error::other("invalid project name"));
    }
    let native_tag_schema = field(doc.root_element(), "DBVersion") == "2.3";
    let physical_candidate = |n: roxmltree::Node<'_, '_>| {
        let address = field(n, "Address");
        let number = field(n, "NetworkNumber");
        address
            .parse::<u8>()
            .is_ok_and(|a| a.to_string() == address)
            && (!native_tag_schema || number.is_empty() || number == address)
    };
    let selected = p
        .children()
        .filter(|n| n.has_tag_name("Network") && physical_candidate(*n))
        .find(|n| network_name.is_none_or(|wanted| field(*n, "TagName") == wanted))
        .ok_or_else(|| io::Error::other("configured network absent from project"))?;
    let address = field(selected, "Address")
        .parse::<u8>()
        .map_err(io::Error::other)?;
    let mut model = Server::new(AccessLevel::Program).with_programming(true);
    let mut networks = HashMap::new();
    let mut tag_networks = BTreeMap::new();
    for (network_index, node) in p
        .children()
        .filter(|n| n.has_tag_name("Network"))
        .enumerate()
    {
        if !physical_candidate(node) {
            let document =
                crate::native_archive::with_generated_oids(node, xml).map_err(io::Error::other)?;
            let record = crate::TagNetwork::parse(&document, None, network_index as u64 + 1)
                .map_err(io::Error::other)?;
            let key = record
                .root
                .field("Address")
                .expect("validated Address")
                .to_string();
            if tag_networks.insert(key.clone(), record).is_some() {
                return Err(io::Error::other(format!("Duplicate Network Address {key}")));
            }
            continue;
        }
        let net = field(node, "Address")
            .parse::<u8>()
            .map_err(io::Error::other)?;
        let mut units = HashMap::new();
        for u in node.children().filter(|n| n.has_tag_name("Unit")) {
            let addr = field(u, "Address")
                .parse::<u8>()
                .map_err(io::Error::other)?;
            let mut fields = HashMap::new();
            let mut pp_values = std::collections::BTreeMap::new();
            for child in u.children().filter(|c| c.is_element()) {
                if child.has_tag_name("PP") {
                    if let (Some(key), Some(value)) =
                        (child.attribute("Name"), child.attribute("Value"))
                    {
                        pp_values.insert(key.to_string(), value.to_string());
                        if !DB_XML_UNIT_SCALARS.contains(&key) && !matches!(key, "Type" | "Version")
                        {
                            fields.insert(key.to_string(), value.to_string());
                        }
                    }
                } else if child.children().all(|c| !c.is_element()) {
                    fields.insert(
                        child.tag_name().name().to_string(),
                        child.text().unwrap_or("").to_string(),
                    );
                }
            }
            let oid = u
                .attribute("oid")
                .map(str::to_string)
                .or_else(|| {
                    let value = field(u, "OID");
                    (!value.is_empty()).then_some(value)
                })
                .unwrap_or_else(fresh_oid);
            let document_key = Server::unit_document_key(&name, &oid);
            model
                .unit_pp_fields
                .insert(document_key.clone(), pp_values.keys().cloned().collect());
            model.unit_pp_values.insert(document_key, pp_values);
            model.known_oids.insert(oid.clone());
            model.objects.insert(format!("//{name}/{net}/p/{addr}"));
            units.insert(
                addr,
                Unit {
                    address: addr,
                    unit_type: field(u, "UnitType"),
                    serial: field(u, "SerialNumber"),
                    serial_alternates: Vec::new(),
                    firmware: field(u, "FirmwareVersion"),
                    fields,
                    oid,
                    created_by_new: false,
                },
            );
        }
        for app in node.children().filter(|n| n.has_tag_name("Application")) {
            let a = field(app, "Address")
                .parse::<u8>()
                .map_err(io::Error::other)?;
            model
                .db_fields
                .insert(format!("//{name}/{net}/{a}/TagName"), field(app, "TagName"));
            for group in app.children().filter(|n| n.has_tag_name("Group")) {
                let g = field(group, "Address")
                    .parse::<u8>()
                    .map_err(io::Error::other)?;
                model.db_fields.insert(
                    format!("//{name}/{net}/{a}/{g}/TagName"),
                    field(group, "TagName"),
                );
            }
        }
        let interface = node.children().find(|n| n.has_tag_name("Interface"));
        let network_oid = node
            .attribute("oid")
            .map(str::to_string)
            .or_else(|| {
                let value = field(node, "OID");
                (!value.is_empty()).then_some(value)
            })
            .unwrap_or_else(fresh_oid);
        let interface_oid = interface
            .map(|node| {
                node.attribute("oid")
                    .map(str::to_string)
                    .unwrap_or_else(|| field(node, "OID"))
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(fresh_oid);
        model.known_oids.insert(network_oid.clone());
        model.known_oids.insert(interface_oid.clone());
        if native_tag_schema {
            let document =
                crate::native_archive::with_generated_oids(node, xml).map_err(io::Error::other)?;
            let record = crate::TagNetwork::parse(&document, Some(net), network_index as u64 + 1)
                .map_err(io::Error::other)?;
            tag_networks.insert(field(node, "Address"), record);
        } else {
            // Legacy startup XML has its own Unit admission. A language
            // collection must not re-admit unrelated incomplete Units or
            // require an Interface absent from an otherwise valid archive.
            let mut collections = node
                .children()
                .filter(|child| child.has_tag_name("Languages"));
            if let Some(collection) = collections.next() {
                if collections.next().is_some() {
                    return Err(io::Error::other("Duplicate Network Languages collection"));
                }
                let document = crate::native_archive::with_generated_oids(collection, xml)
                    .map_err(io::Error::other)?;
                let parsed = roxmltree::Document::parse(&document).map_err(io::Error::other)?;
                let language_xml =
                    crate::tag_network::parse_network_languages(parsed.root_element())
                        .map_err(io::Error::other)?;
                let extras = crate::DbXmlExtras {
                    children: vec![language_xml],
                    ..Default::default()
                };
                let mut oids = Vec::new();
                crate::db_xml_language_oids(&extras, &mut oids);
                for (oid, _) in oids {
                    let declared_count = p
                        .descendants()
                        .filter(|candidate| {
                            candidate.has_tag_name("OID") && candidate.text() == Some(oid.as_str())
                                || candidate.attribute("oid") == Some(oid.as_str())
                        })
                        .count();
                    if declared_count > 1 || !model.known_oids.insert(oid) {
                        return Err(io::Error::other("Conflicting Network Language OID"));
                    }
                }
                model
                    .db_xml_extras
                    .insert(Server::unit_document_key(&name, &network_oid), extras);
            }
        }
        networks.insert(
            net,
            Network {
                oid: network_oid,
                interface_oid,
                address: net,
                name: field(node, "TagName"),
                iface_type: interface
                    .map(|n| field(n, "InterfaceType"))
                    .unwrap_or_default(),
                iface_addr: interface
                    .map(|n| field(n, "InterfaceAddress"))
                    .unwrap_or_default(),
                state: NetworkState::Closed,
                retries: 2,
                units,
                unit_xml_order: Vec::new(),
                // File XML supplies list order, not prior creation history.
                application_creation_order: Default::default(),
                // The project file lists Networks in native list order.
                created_seq: network_index as u64 + 1,
                physical: HashMap::new(),
                levels: HashMap::new(),
            },
        );
    }
    model.projects.insert(
        name.clone(),
        Project {
            tag_networks: Default::default(),
            name: name.clone(),
            networks,
        },
    );
    model.current = Some(name.clone());
    for record in tag_networks.into_values() {
        if let Some(address) = record.database_network {
            let mut normalized = record.root.clone();
            normalized
                .fields
                .retain(|(field, _)| field != "Description");
            let interface = normalized
                .children
                .iter_mut()
                .find(|node| node.element == "Interface")
                .expect("Interface");
            interface.children.clear();
            let document = normalized.document();
            let parsed = roxmltree::Document::parse(&document).map_err(io::Error::other)?;
            let object =
                crate::parse_db_xml_object(parsed.root_element()).map_err(io::Error::other)?;
            let target = model
                .resolve_db_xml_target(&format!("//{name}/{address}"))
                .map_err(|(_, error)| io::Error::other(error))?;
            model
                .apply_db_xml_replacement(&target, &object)
                .map_err(|(_, error)| io::Error::other(error))?;
        }
        model.register_tag_network(&name, record);
    }

    model.current = Some(name.clone());
    Ok((model, name, address))
}

#[cfg(test)]
mod pp_namespace_state_tests {
    use super::*;

    #[test]
    fn durable_state_restores_explicit_pp_values_and_saved_images() {
        let mut original = crate::pp_namespace_tests::fixture();
        assert_eq!(original.handle("[test] PROJECT SAVE PPSTORE").status, 200);
        let encoded = serde_json::to_vec(&Database::from_server(&original)).unwrap();
        let database: Database = serde_json::from_slice(&encoded).unwrap();
        let mut restored = Server::new(AccessLevel::Program).with_programming(true);
        database.restore(&mut restored).unwrap();
        crate::pp_namespace_tests::assert_namespace(&restored, "PPSTORE", 20);
        assert_eq!(restored.handle("[test] PROJECT CLOSE PPSTORE").status, 200);
        assert_eq!(restored.handle("[test] PROJECT LOAD PPSTORE").status, 200);
        crate::pp_namespace_tests::assert_namespace(&restored, "PPSTORE", 20);
    }
    #[test]
    fn configured_project_import_keeps_scalar_and_pp_collisions_independent() {
        let xml = "<Project><TagName>IMPORTED</TagName><Network><TagName>Local</TagName><Address>254</Address><Unit><Address>20</Address><UnitType>SYNTH</UnitType><UnitName>Scalar label</UnitName><FirmwareVersion>1.0.00</FirmwareVersion><PP Name=\"UnitType\" Value=\"0x12 0x34\"/><PP Name=\"UnitName\" Value=\"PP label\"/><PP Name=\"UnknownParameter\" Value=\"retained\"/></Unit></Network></Project>";
        let (mut model, project, network) = import_project(xml, None).unwrap();
        assert_eq!(network, 254);
        seed_project_xml_metadata(&mut model, xml, &project).unwrap();
        let unit = &model.projects[&project].networks[&254].units[&20];
        assert_eq!(unit.field("UnitType"), "SYNTH");
        assert_eq!(unit.field("UnitName"), "Scalar label");
        assert_eq!(unit.field("UnknownParameter"), "retained");
        let pp = model.stored_unit_pp_values(&project, unit);
        assert_eq!(pp["UnitType"], "0x12 0x34");
        assert_eq!(pp["UnitName"], "PP label");
        let output = model.unit_xml_document(&project, unit);
        assert!(
            output.contains("<UnitName>Scalar label</UnitName>"),
            "{output}"
        );
        assert!(
            output.contains("<PP Name=\"UnitName\" Value=\"PP label\"/>"),
            "{output}"
        );
    }

    #[test]
    fn copied_and_renamed_project_pp_values_survive_durable_archive_reload() {
        let mut model = crate::pp_namespace_tests::fixture();
        assert_eq!(model.handle("[test] PROJECT COPY PPSTORE COPY").status, 200);
        assert_eq!(
            model.handle("[test] PROJECT RENAME COPY RENAMED").status,
            200
        );
        crate::pp_namespace_tests::assert_namespace(&model, "RENAMED", 20);
        assert_eq!(model.handle("[test] PROJECT SAVE RENAMED").status, 200);
        assert_eq!(
            model
                .handle("[test] PROJECT ARCHIVE RENAMED cmqttd:pp-namespace")
                .status,
            200
        );
        let database: Database =
            serde_json::from_slice(&serde_json::to_vec(&Database::from_server(&model)).unwrap())
                .unwrap();
        let mut restored = Server::new(AccessLevel::Program).with_programming(true);
        database.restore(&mut restored).unwrap();
        assert_eq!(
            restored
                .handle("[test] PROJECT RESTORE ARCHIVED cmqttd:pp-namespace")
                .status,
            200
        );
        crate::pp_namespace_tests::assert_namespace(&restored, "ARCHIVED", 20);
        assert_eq!(restored.handle("[test] PROJECT CLOSE RENAMED").status, 200);
        assert_eq!(restored.handle("[test] PROJECT LOAD RENAMED").status, 200);
        crate::pp_namespace_tests::assert_namespace(&restored, "RENAMED", 20);
    }
}

#[cfg(test)]
mod application_description_state_tests {
    use super::*;

    #[test]
    fn issued_application_and_group_description_survive_durable_service_restart() {
        let mut original = Server::new(AccessLevel::Program);
        for command in ["PROJECT NEW DESC", "DBCREATENET 254 Local Cni nowhere"] {
            assert_eq!(
                original.handle(&format!("[seed] {command}")).status,
                if command.contains("DBCREATENET") {
                    301
                } else {
                    200
                }
            );
        }
        let mut identities = Vec::new();
        for command in [
            "DBADDSAFE //DESC/254 Application 48 Fresh Application",
            "DBADDSAFE //DESC/254/48 Group 42 Fresh Group",
            "DBADDSAFE //DESC/254 Application 49 Empty Application",
        ] {
            let added = original.handle(&format!("[add] {command}"));
            assert_eq!(added.status, 301);
            identities.push(
                added
                    .final_text
                    .strip_prefix("301 OID=")
                    .unwrap()
                    .to_string(),
            );
        }
        for (oid, description) in identities
            .iter()
            .zip(["Application description", "Group description"])
        {
            assert_eq!(
                original
                    .handle(&format!("[set] DBSETSAFE !{oid}/Description {description}"))
                    .status,
                200
            );
        }
        assert_eq!(original.handle("[save] PROJECT SAVE DESC").status, 200);
        let xml = original.handle("[xml] DBGETXML //DESC").lines;
        let encoded = serde_json::to_vec(&Database::from_server(&original)).unwrap();
        let database: Database = serde_json::from_slice(&encoded).unwrap();
        // Exact-OID aliases must not be required by the durable getter.
        for oid in &identities {
            assert!(!database
                .db_fields
                .contains_key(&format!("!{oid}/Description")));
        }
        let mut restored = Server::new(AccessLevel::Program);
        database.restore(&mut restored).unwrap();
        assert_eq!(restored.handle("[use] PROJECT USE DESC").status, 200);
        for boundary in [false, true] {
            if boundary {
                assert_eq!(restored.handle("[close] PROJECT CLOSE DESC").status, 200);
                assert_eq!(restored.handle("[load] PROJECT LOAD DESC").status, 200);
                assert_eq!(restored.handle("[use] PROJECT USE DESC").status, 200);
            }
            for (oid, description) in identities
                .iter()
                .zip(["Application description", "Group description"])
            {
                let reply = restored.handle(&format!("[read] DBGET !{oid}/Description"));
                assert_eq!(
                    crate::format_response(&reply),
                    format!("[read] 342 !{oid}/Description={description}\n")
                );
            }
            let blank = restored.handle(&format!("[blank] DBGET !{}/Description", identities[2]));
            assert_eq!(
                crate::format_response(&blank),
                "[blank] 401 Bad object or device ID: Object is null\n"
            );
            assert_eq!(restored.handle("[xml] DBGETXML //DESC").lines, xml);
        }
    }
}

#[cfg(test)]
mod network_language_state_tests {
    use super::*;

    #[test]
    fn legacy_language_import_preserves_incomplete_units_without_interface_or_network_number() {
        let xml = "<Project><TagName>OLDLANG</TagName><Network><Address>254</Address><TagName>Local</TagName><OID>11000000-0000-4000-8000-000000000011</OID><Unit><Address>20</Address><OID>11000000-0000-4000-8000-000000000012</OID><PP Name=\"Kept\" Value=\"raw value\"/></Unit><Languages><OID>11000000-0000-4000-8000-000000000013</OID><Language><OID>11000000-0000-4000-8000-000000000014</OID><ID>-1</ID><TagValue>Unknown retained language</TagValue></Language></Languages></Network></Project>";
        let (mut model, project, network) = import_project(xml, None).unwrap();
        assert_eq!((&*project, network), ("OLDLANG", 254));
        seed_project_xml_metadata(&mut model, xml, &project).unwrap();
        let before = serde_json::to_value(&model.projects[&project].networks[&254].units).unwrap();
        let oid = "11000000-0000-4000-8000-000000000014";
        assert_eq!(
            model.handle(&format!("[read] DBGET !{oid}/ID")).final_text,
            format!("342 !{oid}/ID=-1")
        );
        // A language read must not materialize a tag overlay or modify the
        // legacy startup model. The first confirmed mutation owns its overlay.
        assert!(model.projects[&project].tag_networks.is_empty());
        assert_eq!(
            model
                .handle(&format!("[set] DBSET !{oid}/TagValue Updated unknown"))
                .status,
            200
        );
        assert_eq!(
            serde_json::to_value(&model.projects[&project].networks[&254].units).unwrap(),
            before
        );
        assert_eq!(model.handle("[save] PROJECT SAVE OLDLANG").status, 200);
        let output = model.handle("[xml] DBGETXML //OLDLANG").lines;
        let database: Database =
            serde_json::from_slice(&serde_json::to_vec(&Database::from_server(&model)).unwrap())
                .unwrap();
        let mut restored = Server::new(AccessLevel::Program);
        database.restore(&mut restored).unwrap();
        assert_eq!(restored.handle("[use] PROJECT USE OLDLANG").status, 200);
        assert_eq!(restored.handle("[xml] DBGETXML //OLDLANG").lines, output);
        assert_eq!(
            restored
                .handle(&format!("[read] DBGET !{oid}/TagValue"))
                .final_text,
            format!("342 !{oid}/TagValue=Updated unknown")
        );
        for invalid in [
            xml.replace("<ID>-1</ID>", "<ID>2147483648</ID>"),
            xml.replace("000000000014", "000000000012"),
        ] {
            assert!(import_project(&invalid, None).is_err());
        }
    }

    #[test]
    fn network_languages_survive_durable_restart_and_saved_reload() {
        let mut original = Server::new(AccessLevel::Program);
        for command in [
            "PROJECT NEW LANG",
            "DBCREATENET 254 Local Cni nowhere",
            "DBADDSAFE //LANG/254 Unit 20 Kept",
        ] {
            assert!(original.handle(&format!("[seed] {command}")).status < 400);
        }
        let oid = original.projects["LANG"].networks[&254].oid.clone();
        let before = original.projects["LANG"].networks[&254].clone();
        let collection = original.handle(&format!("[add] DBADD !{oid} Languages"));
        assert_eq!(collection.status, 301, "{collection:?}");
        let collection_oid = collection.final_text.strip_prefix("301 OID=").unwrap();
        let language = original.handle(&format!("[add] DBADD !{collection_oid} Language"));
        assert_eq!(language.status, 301, "{language:?}");
        let language_oid = language.final_text.strip_prefix("301 OID=").unwrap();
        for command in [
            format!("DBSET !{language_oid}/ID 1"),
            format!("DBSET !{language_oid}/TagValue English"),
            "PROJECT SAVE LANG".to_string(),
        ] {
            assert_eq!(original.handle(&format!("[set] {command}")).status, 200);
        }
        let after = &original.projects["LANG"].networks[&254];
        assert_eq!(after.oid, before.oid);
        assert_eq!(after.interface_oid, before.interface_oid);
        assert_eq!(after.state, before.state);
        assert_eq!(after.retries, before.retries);
        assert_eq!(
            serde_json::to_value(&after.units).unwrap(),
            serde_json::to_value(&before.units).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&after.physical).unwrap(),
            serde_json::to_value(&before.physical).unwrap()
        );
        assert_eq!(after.levels, before.levels);
        let xml = original.handle("[xml] DBGETXML //LANG").lines;
        let encoded = serde_json::to_vec(&Database::from_server(&original)).unwrap();
        let database: Database = serde_json::from_slice(&encoded).unwrap();
        let mut restored = Server::new(AccessLevel::Program);
        database.restore(&mut restored).unwrap();
        assert_eq!(restored.handle("[use] PROJECT USE LANG").status, 200);
        for boundary in [false, true] {
            if boundary {
                for command in [
                    "PROJECT CLOSE LANG",
                    "PROJECT LOAD LANG",
                    "PROJECT USE LANG",
                ] {
                    assert_eq!(restored.handle(&format!("[project] {command}")).status, 200);
                }
            }
            assert_eq!(restored.handle("[xml] DBGETXML //LANG").lines, xml);
            assert_eq!(
                restored
                    .handle(&format!("[id] DBGET !{language_oid}/ID"))
                    .final_text,
                format!("342 !{language_oid}/ID=1")
            );
            assert_eq!(
                restored
                    .handle(&format!("[name] DBGET !{language_oid}/TagValue"))
                    .final_text,
                format!("342 !{language_oid}/TagValue=English")
            );
        }
    }
}
