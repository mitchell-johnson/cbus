//! Per-setting runtime disposition for the native C-Gate 3.4 CONFIG catalogue.
//!
//! Every one of the 148 catalogued names has exactly one row. `native` names
//! where the pinned 3.4.0.2001 daemon reads the value: class and line in the
//! case-sensitive CFR 0.152 decompilation of `cgate.jar` (SHA-256
//! `3ec48394...d630`), plus any owned loopback capture. `pl.java` is the
//! catalogue registration itself, so a row citing only that line has no
//! native reader. For `live` and `restart` rows, `cmqttd` names the code that
//! applies the value and `tests` names the tests that demonstrate the effect;
//! the unit tests below check both against the source.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ConfigDisposition {
    /// SET/LOAD changes the running service for new work immediately.
    Live,
    /// The value is sampled when cmqttd starts.
    Restart,
    /// The value is applied when a network is closed and reopened.
    CloseOpen,
    /// Native effect belongs to host/process integration that the cmqttd
    /// deployment (container, CLI options, log collector) owns instead.
    External,
    /// No native effect exists for cmqttd to reproduce: the native reader is
    /// absent or the feature is outside cmqttd's scope.
    NotApplicable,
    /// cmqttd deliberately does not let CONFIG steer this effect.
    SecureDeviation,
    /// Native has an effect that cmqttd does not apply yet.
    Unimplemented,
}

impl ConfigDisposition {
    pub(crate) const ALL: [Self; 7] = [
        Self::Live,
        Self::Restart,
        Self::CloseOpen,
        Self::External,
        Self::NotApplicable,
        Self::SecureDeviation,
        Self::Unimplemented,
    ];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Restart => "restart",
            Self::CloseOpen => "closeopen",
            Self::External => "external",
            Self::NotApplicable => "not_applicable",
            Self::SecureDeviation => "secure_deviation",
            Self::Unimplemented => "unimplemented",
        }
    }
}

/// Evidence fields are rendered into the generated documentation table and
/// checked by tests; `CMQTT CAPABILITIES` reports only the disposition.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ConfigDispositionEntry {
    pub(crate) name: &'static str,
    pub(crate) disposition: ConfigDisposition,
    pub(crate) native: &'static str,
    pub(crate) cmqttd: &'static str,
    pub(crate) tests: &'static [&'static str],
    pub(crate) note: &'static str,
}

use ConfigDisposition::{CloseOpen, External, Live, NotApplicable, Restart, SecureDeviation};

const fn row(
    name: &'static str,
    disposition: ConfigDisposition,
    native: &'static str,
    note: &'static str,
) -> ConfigDispositionEntry {
    ConfigDispositionEntry {
        name,
        disposition,
        native,
        cmqttd: "",
        tests: &[],
        note,
    }
}

const fn effect(
    name: &'static str,
    disposition: ConfigDisposition,
    native: &'static str,
    cmqttd: &'static str,
    tests: &'static [&'static str],
    note: &'static str,
) -> ConfigDispositionEntry {
    ConfigDispositionEntry {
        name,
        disposition,
        native,
        cmqttd,
        tests,
        note,
    }
}

const NET: &str = "Native network driver setting; cmqttd's PCI/CNI transport uses its own fixed policy and does not read it.";
const EVENT_FILE: &str = "Native host event-log file; cmqttd logs through tracing to stdout/stderr for the container runtime.";
const SMARTINSPECT: &str =
    "SmartInspect diagnostic sink of the vendor JVM service; not part of the cmqttd deployment.";
const SYNC: &str = "Native background sync tuning policy; cmqttd's scheduler uses fixed policy and does not read this setting.";
const UNITSPEC: &str = "cmqttd reads unit specifications and catalogues from the --cgate-unitspec deployment directory; CONFIG does not relocate it.";
const NO_READER: &str = "Catalogue registration only; the pinned native jar never reads it, so stored-only behavior matches native.";
const OBSOLETE_SECURE: &str = "Obsolete registration with no native reader (native hard-codes key/cis.ks in Ba.java); cmqttd TLS material comes from --cgate-tls-* options.";
const EVENT_TRANSPORT: &[&str] = &["cmqttd/tests/system_cgate_event_transport.rs::config_event_server_and_outbound_socket_stream_without_interrupting_mqtt"];

pub(crate) const CONFIG_DISPOSITIONS: &[ConfigDispositionEntry] = &[
    effect("accept-connections-from", Live, "oG.java:53 (read per accepted connection); native_cgate_config_connection_admission.json; native_cgate_config_hostname_tls_admission.json", "service.rs Service::accepts_command_peer", &["cmqttd/tests/system_cgate_config_admission.rs::config_admission_changes_new_sessions_and_preserves_mqtt_pci"], "Native INFO says restart, but captured SET/LOAD effects on new command connections are immediate."),
    effect("access-control-file", Live, "u.java:107,359 (read per default ACCESS LOAD/SAVE); native_cgate_access.json", "service.rs access_snapshot_name", &["cbus-cgate/src/service/tests.rs::config_access_control_file_selects_default_access_snapshot_immediately"], "The name selects a bounded cmqttd-json snapshot, never a host file under config-path."),
    row("allow-fast-start", NotApplicable, "CBusBaseNetwork.java:555", "Database fast-start on network open is not modeled."),
    effect("allow-recall-write", Live, "nx.java:376 (CI SET); nN.java:25 (STORE), read per command", "service.rs Service::recall_write_enabled", &["cbus-cgate/src/service/tests.rs::native_write_policy"], "Both raw write paths consult this setting before PCI traffic."),
    row("allow-v3-pci", SecureDeviation, "CBusPCILocal.java:29,38; CBus2PCILocalable.java:23,29", NET),
    row("application.catalog.directory", External, "R.java:42", UNITSPEC),
    row("application.catalog.filename", External, "R.java:40", UNITSPEC),
    row("application.model-change-events", NotApplicable, "bq.java:75", "Sync-process model-update events are not emitted."),
    row("application.show-command-failure", NotApplicable, "CBusBaseApplication.java:249", "SAL command-failure event suppression is not modeled."),
    row("auto-reopen", SecureDeviation, "CBusBaseNetwork.java:525", NET),
    row("cbus-application", SecureDeviation, "CBusBaseNetwork.java:477", NET),
    row("cbus-tx-delay", SecureDeviation, "CBusBaseNetwork.java:517", NET),
    row("cbus.tx-cache", SecureDeviation, "cl.java:50", NET),
    row("cbus.tx-compress", SecureDeviation, "cl.java:42", NET),
    effect("ccp.display-oids", Restart, "BA.java:79", "service.rs Service::new startup_change_ports; publish_config_state/publish_config_interface_state", &["cbus-cgate/src/service/tests.rs::config_change_ports_and_background_settings_sample_at_startup"], "Static native BA initializer sampled at startup."),
    effect("ccp.display-state", Restart, "BA.java:80", "service.rs Service::new startup_change_ports; publish_config_state", &["cbus-cgate/src/service/tests.rs::config_change_ports_and_background_settings_sample_at_startup"], "Static native BA initializer sampled at startup."),
    row("cgate-name", NotApplicable, "pl.java:78 (catalogue only)", NO_READER),
    row("cgroups-file", NotApplicable, "CGate.java:188; CGateManager.java:251,280", "C-Groups are not modeled."),
    effect("clock.master", CloseOpen, "CBusClockApplication.java:80,451", "service.rs Service::new startup_background; start_background_tasks; emit_clock_master_update", &["cbus-cgate/src/service/tests.rs::clock_master_settings_sample_at_startup_and_emit_updates"], "Native master-mode Clock application broadcasts time and date while enabled."),
    effect("clock.mastermode", CloseOpen, "CBusClockApplication.java:65 (application-prefixed read)", "service.rs Service::new startup_background", &["cbus-cgate/src/service/tests.rs::clock_master_settings_sample_at_startup_and_emit_updates"], "Primary mode schedules the first master update; secondary waits two intervals."),
    effect("clock.update-interval", CloseOpen, "CBusClockApplication.java:541 (application-prefixed read)", "service.rs Service::new startup_background; start_background_tasks", &["cbus-cgate/src/service/tests.rs::clock_master_settings_sample_at_startup_and_emit_updates"], "Values below 30 minutes clamp to the native 30-minute minimum."),
    row("command-local-address", External, "Ba.java:37-38", "cmqttd binds its command listener from the --cgate-bind deployment option."),
    row("command-port", External, "oG.java:38", "cmqttd binds its command listener from the --cgate-bind deployment option."),
    row("command.encoding", SecureDeviation, "BB.java:21; BF.java:32; BM.java:32", "cmqttd always uses UTF-8, the native default."),
    effect("command.show-responses", Restart, "Response.java:688; native_cgate_config_command_show_responses.json", "service.rs Service::new command_show_responses", &["cbus-cgate/src/service/tests.rs::config_command_show_responses_uses_native_multiline_events_and_restart_boundary"], ""),
    effect("command.show-time", Restart, "Response.java:687; native_cgate_config_command_show_time.json", "service.rs Service::new command_show_time", &["cbus-cgate/src/service/tests.rs::config_command_show_time_activates_only_after_restart_and_preserves_running_state"], ""),
    row("comms-debug", SecureDeviation, "CBusBaseNetwork.java:538", "Per-network comms debug log under the project directory is not written."),
    effect("config-change-port", Restart, "CGateManager.java:233,497", "service.rs Service::new startup_change_ports; serve_config_change_server; cmqttd main listener", &["cbus-cgate/src/service/tests.rs::config_change_ports_and_background_settings_sample_at_startup", "cmqttd/tests/system_cgate_event_transport.rs::load_and_config_change_ports_stream_native_rows"], ""),
    row("config-path", SecureDeviation, "bW.java:113,405; BJ.java:245,251; DV.java:21; kR.java:69", "CONFIG, snapshots and ACCESS persist in the deployment-selected cmqttd-json state file; CONFIG cannot redirect host file I/O."),
    row("console.enable-commands", External, "CGate.java:128; CGateManager.java:167,264", "cmqttd runs as a daemon without an interactive console."),
    row("dali.catalogue.dir.sys", SecureDeviation, "gk.java:69-70", "DALI CATALOG serves durable cmqttd-json entries; catalogue directories are not loaded."),
    row("dali.catalogue.dir.user", SecureDeviation, "gk.java:78-79", "DALI CATALOG serves durable cmqttd-json entries; catalogue directories are not loaded."),
    row("default-tag-db", NotApplicable, "pl.java:87 (catalogue only; deprecated)", NO_READER),
    row("enable-xml-to-sql-background-job", NotApplicable, "CGateManager.java:517", "Native XML-to-SQLite migration job; cmqttd's repository is cmqttd-json."),
    effect("enable.save-state", CloseOpen, "CBusEnableControlApplication.java:420", "service.rs restore_enable_state/persist_enable_state; Service::new/net_lifecycle restore", &["cbus-cgate/src/service/tests.rs::config_enable_save_state_persists_and_restores_enable_levels"], "Saved Enable Control values persist in cmqttd-json and restore on network open."),
    row("event-file.asynchronous", External, "SysEvent.java:288,405", EVENT_FILE),
    row("event-file.buffer-size", External, "BC.java:73; CGateManager.java:417", EVENT_FILE),
    row("event-file.event-level", External, "SysEvent.java:293,410", EVENT_FILE),
    row("event-file.keep-days", External, "SysEvent.java:346,463", EVENT_FILE),
    row("event-file.split", External, "BC.java:21; CGateManager.java:365", EVENT_FILE),
    row("event-file.split-count", External, "BC.java:35; CGateManager.java:379", EVENT_FILE),
    row("event-file.split-size", External, "BC.java:28; SysEvent.java:340,457; CGateManager.java:372", EVENT_FILE),
    row("event-file.startup-dump", External, "CGate.java:195; CGateManager.java:258", EVENT_FILE),
    row("event-filename", External, "CGateManager.java:132,362,618", EVENT_FILE),
    effect("event-host", Restart, "CGateManager.java:135,428; native_cgate_config_event_transport.json", "service.rs Service::new startup_event_transport", EVENT_TRANSPORT, ""),
    effect("event-millis", Restart, "SysEvent.java:394; native_cgate_config_event_millis.json", "service.rs Service::new event_millis", &["cbus-cgate/src/service/tests.rs::config_event_millis_follows_native_restart_precision_for_traces_and_broadcast", "cmqttd/tests/system_cgate_config.rs::event_millis_changes_only_after_daemon_restart"], ""),
    effect("event-mode", Restart, "CGateManager.java:134,427; native_cgate_config_event_transport.json", "service.rs Service::new startup_event_transport", EVENT_TRANSPORT, ""),
    effect("event-port", Restart, "CGateManager.java:137,430; native_cgate_config_event_transport.json", "service.rs Service::new startup_event_transport", EVENT_TRANSPORT, ""),
    row("event-printer", External, "CGateManager.java:150,454", "Host event printer device; not part of the cmqttd deployment."),
    row("event-sink.buffer-size", SecureDeviation, "BG.java:46", "Per-sink native event buffer sizing is not applied."),
    effect(
        "event.display-oids",
        Restart,
        "SysEvent.java:110,395; native_cgate_config_event_display_oids.json",
        "service.rs Service::new event_display_oids; event_oid_column",
        &["cbus-cgate/src/service/tests.rs::config_event_display_oids_drops_oid_column_only_after_restart"],
        "Startup `no` removes the `-` OID column after the event source on command-socket and event-server delivery; `sys` rows have none.",
    ),
    row("file.base", SecureDeviation, "pM.java:50,91 (read per FILE command)", "FILE uses a sandboxed virtual filesystem in cmqttd-json; CONFIG cannot re-root it onto the host."),
    effect("global-event-level", Restart, "CGate.java:112; native_cgate_config_global_event_level.json", "service.rs Service::new global_event_level", &["cbus-cgate/src/service/tests.rs::config_global_event_level_samples_native_boundaries_only_at_startup", "cmqttd/tests/system_cgate_config.rs::config_global_event_level_filters_only_cgate_delivery_after_restart"], "Native INFO says immediate, but captured delivery is sampled at startup."),
    effect("heartbeat-time", Restart, "CGateManager.java:156,467; native_cgate_config_heartbeat.json", "service.rs Service::new heartbeat_interval; Service::start_heartbeat", &["cbus-cgate/src/service/tests.rs::config_heartbeat_time_is_snapshot_at_start_and_bounded", "cmqttd/tests/system_cgate_config.rs::heartbeat_time_uses_native_envelope_and_changes_only_on_restart"], "Values outside 1..86400 seconds disable the timer."),
    row("hide-project-names", NotApplicable, "ObjectSignature.java:173", "Address rendering option is not applied."),
    row("instance.lock-file", External, "q.java:19,45; s.java:15", "Single-instance ownership belongs to the container or service manager."),
    row("instance.lock-timeout", External, "q.java:22,48", "Single-instance ownership belongs to the container or service manager."),
    row("lighting.auto-phantom-groups", SecureDeviation, "CBusLightingApplication.java:774", "Observed groups are cached unconditionally; the switch is not applied."),
    row("lighting.learn-update", NotApplicable, "CBusLightingApplication.java:532 (application-prefixed read)", "Learn-mode database updates are not modeled."),
    effect("load-change-port", Restart, "CGateManager.java:220,482", "service.rs Service::new startup_change_ports; serve_load_change_server; cmqttd main listener", &["cbus-cgate/src/service/tests.rs::config_change_ports_and_background_settings_sample_at_startup", "cmqttd/tests/system_cgate_event_transport.rs::load_and_config_change_ports_stream_native_rows"], ""),
    effect("load-change.buffer-size", Restart, "BL.java:15", "service.rs Service::new startup_change_ports; change_stream", &["cbus-cgate/src/service/tests.rs::config_change_ports_and_background_settings_sample_at_startup", "cbus-cgate/src/service/tests.rs::config_change_ports_fall_back_or_disable_from_startup_config"], "Bounds the per-client load-change send queue."),
    row("local-flow-control", SecureDeviation, "CBusBaseNetwork.java:536", NET),
    row("macro-path", SecureDeviation, "pc.java:47-48", "Macros are read from the sandboxed virtual FILE namespace; CONFIG cannot relocate them to a host directory."),
    row("memory-report", External, "BK.java:19", "JVM memory report written with heartbeats; cmqttd has no JVM."),
    row("network.application-connect", SecureDeviation, "CBusBaseNetwork.java:556", NET),
    row("network.auto-phantom-bridge", SecureDeviation, "CBusBaseNetwork.java:3532", NET),
    row("network.bridge.mmi-failure-ceiling", SecureDeviation, "dk.java:42", "Bridge check_unravel MMI policy is fixed in cmqttd."),
    row("network.bridge.mmi-fallback-delay", SecureDeviation, "dk.java:36", "Bridge check_unravel MMI policy is fixed in cmqttd."),
    row("network.error.commands-failed", SecureDeviation, "CBusBaseNetwork.java:501", NET),
    row("network.error.units-failed", SecureDeviation, "nb.java:91; bO.java:31", SYNC),
    row("network.error.units-failed-hysteresis", SecureDeviation, "nb.java:99", SYNC),
    row("network.pci.poll-interval", SecureDeviation, "CBusBaseNetwork.java:571", NET),
    row("network.retries", SecureDeviation, "CBusBaseNetwork.java:493", NET),
    row("network.retries.pci-check", SecureDeviation, "CBusBaseNetwork.java:509", NET),
    row("network.simultaneous-identifies", SecureDeviation, "CBusBaseNetwork.java:558", NET),
    row("network.source", SecureDeviation, "bW.java:352", "Project network definitions always come from the cmqttd-json model."),
    effect("network.state-interval", Restart, "qf.java:52,99; CBusBaseNetwork.java:4695 (level-3 704 event)", "service.rs Service::new startup_background; start_background_tasks; emit_network_state_events", &["cbus-cgate/src/service/tests.rs::report_new_objects_and_state_interval_events_follow_startup_settings", "cmqttd/tests/system_cgate_event_transport.rs::state_interval_emits_native_704_events_after_restart"], ""),
    row("networks-file", SecureDeviation, "Project.java:139", "NET SAVE/LOAD FILE snapshots live in cmqttd-json; no host networks file is opened."),
    row("patchset.file", NotApplicable, "me.java:103", "The proprietary patchset.zip is not shipped; cmqttd uses its own %P%/patchsets manifest."),
    row("pci-flow-control", SecureDeviation, "CBusBaseNetwork.java:535; CBusPCILocal.java:30,39; CBus2PCILocalable.java:24,30", NET),
    row("pci.local-sal", SecureDeviation, "CBus2PCILocalable.java:45; CBusLoraxPciUnit.java:75; CBusOEMDazzaUnit.java:77", NET),
    row("pp.spec-base-directory", External, "md.java:73; lY.java:37; me.java:107; pv.java:306; CBusNetworkUnraveller.java:1660", UNITSPEC),
    row("prerelease.custom-version", NotApplicable, "DX.java:29", "Native prerelease-build option only."),
    row("prerelease.use-api-file", NotApplicable, "DW.java:14 (gated by prerelease build)", "Native prerelease-build option only."),
    effect("project.default", Restart, "Bk.java:109,276; qf.java:49,96; native_cgate_config_project_default.json", "service.rs Service::new startup_project_default", &["cmqttd/tests/system_cgate_config.rs::project_default_selects_loaded_project_only_after_restart_without_interrupting_mqtt"], ""),
    row("project.default.archive-dir", SecureDeviation, "Ag.java:260; dD.java:623; AT.java:569; AS.java:196; Ah.java:35; native_cgate_project_archive.json", "Relative PROJECT ARCHIVE/RESTORE names resolve under the native default Projects/archived/ inside the sandboxed virtual FILE namespace; CONFIG cannot relocate it to a host directory. cmqttd:KEY tokens address cmqttd-json snapshots instead."),
    row("project.default.dir", SecureDeviation, "dD.java:615; AT.java:561; Ah.java:31; ql.java:22,40,58; CBusBaseNetwork.java:542", "Schneider project-file repository directory is not used; projects live in cmqttd-json."),
    effect("project.start", Restart, "qf.java:50,97; native_cgate_config_project_start.json", "service.rs Service::new startup_projects", &["cbus-cgate/src/service/tests.rs::config_project_start_samples_durable_names_and_runtime_lifecycle_at_restart", "cmqttd/tests/system_cgate_config.rs::project_start_samples_valid_durable_names_at_restart_and_keeps_mqtt_live"], "Only projects already in the cmqttd-json repository can be started."),
    row("reopen-delay", SecureDeviation, "CBusBaseNetwork.java:527", NET),
    effect("report-new-objects", Restart, "CBusBaseNetwork.java:524", "service.rs Service::new startup_background; publish_new_unit_events; commit_syncnew_changes", &["cbus-cgate/src/service/tests.rs::report_new_objects_and_state_interval_events_follow_startup_settings"], "Emits native level-3 829 events for newly discovered units."),
    row("response-delay", SecureDeviation, "CBusBaseNetwork.java:485", NET),
    row("scene-base", SecureDeviation, "AZ.java:25; CGateManager.java:335", "Named scenes persist in cmqttd-json; CONFIG cannot open a host scene directory."),
    row("secure.bind-address", SecureDeviation, "Ba.java:40-41", "cmqttd's TLS command listener uses --cgate-bind and operator-supplied --cgate-tls-* certificates, never a CONFIG-selected listener with the vendor keystore."),
    row("secure.client-auth", NotApplicable, "pl.java:139 (catalogue only; obsolete)", OBSOLETE_SECURE),
    row("secure.enable", NotApplicable, "pl.java:134 (catalogue only; obsolete)", OBSOLETE_SECURE),
    row("secure.key-password", NotApplicable, "pl.java:137 (catalogue only; obsolete)", OBSOLETE_SECURE),
    row("secure.keystore-dir", NotApplicable, "pl.java:132 (catalogue only; obsolete)", OBSOLETE_SECURE),
    row("secure.keystore-file", NotApplicable, "pl.java:133 (catalogue only; obsolete)", OBSOLETE_SECURE),
    row("secure.keystore-password", NotApplicable, "pl.java:136 (catalogue only; obsolete)", OBSOLETE_SECURE),
    row("secure.port-base", SecureDeviation, "Ba.java:29-30", "cmqttd's TLS command listener uses --cgate-bind and operator-supplied --cgate-tls-* certificates, never a CONFIG-selected listener with the vendor keystore."),
    row("serial.fixbaud", SecureDeviation, "CBusSerialNetwork.java:96", NET),
    row("serial.plugin-id", External, "lg.java:49", "Java serial plugin library selection; cmqttd has its own serial transport."),
    row("smartinspect-file", External, "Bc.java:38", SMARTINSPECT),
    row("smartinspect-file-max", External, "Bc.java:39", SMARTINSPECT),
    row("smartinspect-file-rotate", External, "Bc.java:40", SMARTINSPECT),
    row("smartinspect-mode", External, "Bc.java:18", SMARTINSPECT),
    row("smartinspect-tcp-host", External, "Bc.java:27", SMARTINSPECT),
    row("smartinspect-tcp-port", External, "Bc.java:22", SMARTINSPECT),
    row("speed-write", SecureDeviation, "CBusBaseNetwork.java:534", NET),
    row("startup-delay", SecureDeviation, "CBusBaseNetwork.java:469", NET),
    row("sweep-timeout", SecureDeviation, "aZ.java:19", NET),
    row("sync-fast-pci", SecureDeviation, "CBusBaseNetwork.java:537", NET),
    effect("sync-time", Restart, "Project.java:400; mY.java:176,247,303,408; CBusBaseNetwork.java:461", "service.rs Service::new startup_background; start_background_tasks; run_background_sync", &["cbus-cgate/src/service/tests.rs::config_change_ports_and_background_settings_sample_at_startup"], "Schedules background NET SYNC at the startup interval."),
    row("sync.app-stage.psync", SecureDeviation, "nb.java:333,588,754,798", SYNC),
    row("sync.gateway-pool-size", SecureDeviation, "mW.java:57-58", SYNC),
    row("sync.global-pool-size", SecureDeviation, "mW.java:50-51", SYNC),
    row("sync.padding.enabled", SecureDeviation, "Project.java:405; mY.java:164,235,292,396", SYNC),
    row("sync.padding.maximum", SecureDeviation, "Project.java:427; mY.java:192,263,319,424", SYNC),
    row("sync.padding.minimum", SecureDeviation, "Project.java:422; mY.java:189,260,316,421", SYNC),
    row("sync.padding.sync-time-factor", SecureDeviation, "Project.java:411; mY.java:179,250,306,411", SYNC),
    row("sync.sync-free.periods", SecureDeviation, "bN.java:94; mY.java:149,220,381", SYNC),
    row("sync.unit-parameter.areaaddress", SecureDeviation, "CBusBaseNetwork.java:597", SYNC),
    row("sync.unit-parameter.currentsenselevels", SecureDeviation, "CBusBaseNetwork.java:613", SYNC),
    row("sync.unit-parameter.patchversion", SecureDeviation, "CBusBaseNetwork.java:605", SYNC),
    row("sync.unit-parameter.physicaloutputlevels", SecureDeviation, "CBusBaseNetwork.java:629", SYNC),
    row("sync.unit-parameter.project", SecureDeviation, "CBusBaseNetwork.java:589", SYNC),
    row("sync.unit-parameter.targetlevels", SecureDeviation, "CBusBaseNetwork.java:637", SYNC),
    row("sync.unit-parameter.unitsummary", SecureDeviation, "CBusBaseNetwork.java:621", SYNC),
    row("tag-autosave", NotApplicable, "Dc.java:123", "Learn-mode tag database autosave is not modeled."),
    row("tag-name-output", NotApplicable, "ObjectSignature.java:175", "Address rendering option is not applied."),
    row("tag-use-zip", NotApplicable, "pl.java:85 (catalogue only)", "Catalogue registration only; the pinned native jar never reads it, and native_cgate_project_archive.json shows identical PROJECT ARCHIVE payloads for yes and no, so stored-only behavior matches native."),
    row("tag-validate-db", NotApplicable, "CI.java:79; Dt.java:228; pw.java:99; dg.java:124; Dh.java:119,221; Cz.java:55", "Tag-database XML schema validation switch is not applied."),
    row("tagname-prefix", NotApplicable, "CT.java:143", "Tag-name address prefix rule is not applied."),
    row("transform.base", SecureDeviation, "Dk.java:26-27", "TRANSFORM resolves inside the sandboxed virtual FILE namespace; CONFIG cannot expose a host directory."),
    row("unit-auto-delete", NotApplicable, "CBusUnit.java:325", "Automatic unit deletion after sync is not modeled."),
    row("unit-auto-update-db", NotApplicable, "nb.java:1158", SYNC),
    row("unit.template.default.dir", SecureDeviation, "Dt.java:468-469", "Host device template directory is not used."),
    row("unitcatalog.directory", External, "CBusUnitSpecification.java:107", UNITSPEC),
    row("unitcatalog.filename", External, "CBusUnitSpecification.java:105", UNITSPEC),
    row("unravel.readdress-bridge", SecureDeviation, "CBusBaseNetwork.java:665", "Unravel bridge readdress switch is not applied."),
    row("use-1.0-addressing", NotApplicable, "ObjectSignature.java:174", "Address rendering option is not applied."),
    row("use-cgroups", NotApplicable, "CGate.java:186; CGateManager.java:249,276", "C-Groups are not modeled."),
    effect("use-config-change-port", Restart, "CGateManager.java:230,494", "service.rs Service::new startup_change_ports", &["cbus-cgate/src/service/tests.rs::config_change_ports_fall_back_or_disable_from_startup_config"], ""),
    row("use-event-file", External, "SysEvent.java:280,401; CGateManager.java:130,359", EVENT_FILE),
    effect("use-load-change-port", Restart, "CGateManager.java:217,479", "service.rs Service::new startup_change_ports", &["cbus-cgate/src/service/tests.rs::config_change_ports_fall_back_or_disable_from_startup_config"], ""),
    row("use-queue-sweeper", SecureDeviation, "CBusBaseNetwork.java:554", NET),
    row("use-scenes", SecureDeviation, "CGate.java:191; CGateManager.java:254,331", "cmqttd's named scene extension is always enabled; host scene files are not loaded."),
    row("use-tags", SecureDeviation, "CGate.java:171; CGateManager.java:210,509", "Tag databases are always enabled."),
];

/// Names whose disposition is `disposition`, in catalogue order.
pub(crate) fn names_with(disposition: ConfigDisposition) -> Vec<&'static str> {
    CONFIG_DISPOSITIONS
        .iter()
        .filter(|entry| entry.disposition == disposition)
        .map(|entry| entry.name)
        .collect()
}

/// Render the generated Markdown table kept in `docs/cmqttd-cgate.md`.
#[cfg(test)]
pub(crate) fn markdown_table() -> String {
    let mut out = String::from(
        "| Setting | Disposition | Native reader (3.4.0.2001) | cmqttd effect and tests | Note |\n|---|---|---|---|---|\n",
    );
    for entry in CONFIG_DISPOSITIONS {
        let mut effect = entry.cmqttd.to_string();
        for test in entry.tests {
            if !effect.is_empty() {
                effect.push_str("; ");
            }
            effect.push_str(test);
        }
        let cells = [
            format!("`{}`", entry.name),
            entry.disposition.as_str().to_string(),
            entry.native.to_string(),
            effect,
            entry.note.to_string(),
        ];
        out.push_str("| ");
        out.push_str(
            &cells
                .iter()
                .map(|cell| cell.replace('|', "\\|"))
                .collect::<Vec<_>>()
                .join(" | "),
        );
        out.push_str(" |\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CONFIG_PARAMETERS;
    use std::collections::BTreeSet;

    const TEST_SOURCES: &[(&str, &str)] = &[
        (
            "cbus-cgate/src/service/tests.rs",
            include_str!("../service/tests.rs"),
        ),
        (
            "cmqttd/tests/system_cgate_config.rs",
            include_str!("../../../cmqttd/tests/system_cgate_config.rs"),
        ),
        (
            "cmqttd/tests/system_cgate_config_admission.rs",
            include_str!("../../../cmqttd/tests/system_cgate_config_admission.rs"),
        ),
        (
            "cmqttd/tests/system_cgate_event_transport.rs",
            include_str!("../../../cmqttd/tests/system_cgate_event_transport.rs"),
        ),
    ];
    const SERVICE_SOURCE: &str = include_str!("../service.rs");
    const DOC: &str = include_str!("../../../../docs/cmqttd-cgate.md");
    const DOC_BEGIN: &str = "<!-- BEGIN GENERATED CONFIG DISPOSITIONS -->\n";
    const DOC_END: &str = "<!-- END GENERATED CONFIG DISPOSITIONS -->";

    #[test]
    fn config_dispositions_cover_every_catalogue_name_exactly_once() {
        assert_eq!(CONFIG_DISPOSITIONS.len(), 148);
        assert_eq!(CONFIG_DISPOSITIONS.len(), CONFIG_PARAMETERS.len());
        for (entry, parameter) in CONFIG_DISPOSITIONS.iter().zip(CONFIG_PARAMETERS) {
            assert_eq!(entry.name, parameter.name, "catalogue order");
        }
        let unique = CONFIG_DISPOSITIONS
            .iter()
            .map(|entry| entry.name)
            .collect::<BTreeSet<_>>();
        assert_eq!(unique.len(), 148);
        let total = ConfigDisposition::ALL
            .iter()
            .map(|disposition| names_with(*disposition).len())
            .sum::<usize>();
        assert_eq!(total, 148, "each row has exactly one disposition");
    }

    #[test]
    fn config_dispositions_carry_native_evidence_and_reasons() {
        for entry in CONFIG_DISPOSITIONS {
            assert!(!entry.native.trim().is_empty(), "{} native", entry.name);
            let catalogue_only = entry.native.contains("catalogue only");
            assert_eq!(
                catalogue_only,
                entry.native.starts_with("pl.java:"),
                "{} catalogue-only rows cite only the registration",
                entry.name
            );
            if catalogue_only {
                assert_eq!(entry.disposition, NotApplicable, "{}", entry.name);
            }
            match entry.disposition {
                Live | Restart | CloseOpen => {
                    assert!(!entry.cmqttd.is_empty(), "{} cmqttd location", entry.name);
                    assert!(!entry.tests.is_empty(), "{} effect test", entry.name);
                }
                _ => {
                    assert!(entry.cmqttd.is_empty(), "{} claims no effect", entry.name);
                    assert!(entry.tests.is_empty(), "{} claims no effect", entry.name);
                    assert!(!entry.note.is_empty(), "{} needs a reason", entry.name);
                }
            }
        }
    }

    #[test]
    fn config_disposition_effect_claims_are_backed_by_code_and_existing_tests() {
        for entry in CONFIG_DISPOSITIONS
            .iter()
            .filter(|entry| matches!(entry.disposition, Live | Restart | CloseOpen))
        {
            assert!(
                SERVICE_SOURCE.contains(&format!("config_parameter(\"{}\")", entry.name)),
                "{} is not read by service.rs",
                entry.name
            );
            for test in entry.tests {
                let (file, function) = test.split_once("::").expect("file::function");
                let (_, source) = TEST_SOURCES
                    .iter()
                    .find(|(path, _)| *path == file)
                    .unwrap_or_else(|| panic!("{test}: unknown test source"));
                assert!(
                    source.contains(&format!("async fn {function}("))
                        || source.contains(&format!("fn {function}(")),
                    "{test}: test function is missing"
                );
                assert!(
                    source.contains(entry.name),
                    "{test}: source never mentions {}",
                    entry.name
                );
            }
        }
    }

    #[test]
    fn config_disposition_doc_table_is_generated() {
        let expected = markdown_table();
        let start = DOC.find(DOC_BEGIN).expect("doc begin marker") + DOC_BEGIN.len();
        let end = DOC.find(DOC_END).expect("doc end marker");
        if std::env::var_os("CBUS_UPDATE_CONFIG_DISPOSITIONS").is_some() {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/cmqttd-cgate.md");
            let updated = format!("{}{expected}{}", &DOC[..start], &DOC[end..]);
            std::fs::write(path, updated).unwrap();
            return;
        }
        assert_eq!(
            &DOC[start..end],
            expected,
            "regenerate with CBUS_UPDATE_CONFIG_DISPOSITIONS=1 cargo test -p cbus-cgate config_disposition_doc"
        );
    }
}
