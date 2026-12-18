# Local verification battery for the Python C-Bus Toolkit CLI.
#
# This is not the release wheel gate: it runs everything provisionable on
# this machine and reports the completion gate status (expected nonzero while
# parity work remains). The fresh-wheel run with all 14 native gates is
# separate; see docs/implementation-status.md for the recipe and the
# remaining provisions (owned TEST_HOST server, Windows/mono, Toolkit EXE,
# CSV admission).
#
#   make check          full source-tree suite (provision-gated tests report skips)
#   make check-offline  source-tree suite without Rust interop modules
#   make check-native   strict owned-process C-Gate + original-instruction gate
#                       (fails on a stale skip census, missing provision or
#                       any skipped test)
#   make check-hardware strict private-manifest hardware gate
#   make check-interop  Python-to-Rust interop against cgate-mock and cmqttd
#                       (rebuilds both binaries, runs the native SESSION_ID
#                       differential, then exercises both server suites)
#   make check-session-differential
#                       nine original-vs-Rust SESSION_ID cases on each binary
#   make check-tagged-session-differential
#                       eleven exact numeric-tag wire cases on each binary
#   make check-dbsetxml-unit-differential
#                       twelve exact-wire Unit mapper cases plus two full Network reads
#   make check-dbgetxml-wire-interop
#                       Python client and pipelined XML reads on both Rust servers
#   make check-wheel    build a fresh wheel with test/research/serial/usb
#                       extras in an isolated Python 3.13 venv, and run the
#                       full offline suite without importing from src/
#   make check-wheel-interop
#                       require an explicit retained output directory and both
#                       existing Rust executables; install a fresh wheel and run
#                       complete maintained interop selections with import guards
#   make check-thermostat-temperature-owner
#                       focused temperature load/save owner and preserved settings
#                       checks using explicitly supplied existing Rust executables
#   make check-parity-register  verify generated scope/evidence accounting
#   make refresh-parity-receipts
#                       rebuild both servers, re-run every source-bound
#                       differential into research/fixtures, then regenerate
#                       the contract inventory, applicability and register
#   make coverage       print the evidence-derived completion gate status
#   make require-complete
#                       enforce the evidence-derived gate (nonzero until parity)
#   make compile        byte-compile the package

VENV = .venv
PY = $(VENV)/bin/python
RUST_DIR = ../rust
WHEEL_PY ?= python3.13
WHEEL_INTEROP_BACKEND ?=
WHEEL_INTEROP_TIMEOUT ?= 7200
PYTEST_EXTRA ?= -ra
CGATE_INTEROP_PYTEST_EXTRA ?= $(PYTEST_EXTRA)
CMQTT_INTEROP_PYTEST_EXTRA ?= $(PYTEST_EXTRA)
CGATE_MOCK_BIN ?= $(abspath $(RUST_DIR)/target/debug/cgate-mock)
CMQTTD_BIN ?= $(abspath $(RUST_DIR)/target/debug/cmqttd)
NATIVE_GATE_MANIFEST ?= research/release-gates/native.json
NATIVE_GATE_JUNIT ?= research/runtime/release-gates/native.xml
NATIVE_GATE_OUTPUT ?= research/runtime/release-gates/native.json
HARDWARE_GATE_JUNIT ?= research/runtime/release-gates/hardware.xml
HARDWARE_GATE_OUTPUT ?= research/runtime/release-gates/hardware.json
export PYTHONPATH = src:tests

check: compile check-parity-register
	$(PY) -m pytest tests/ -q -p no:cacheprovider $(PYTEST_EXTRA)

check-offline: compile check-parity-register
	$(PY) -m pytest tests/ -q -p no:cacheprovider \
		--ignore=tests/test_rust_cgate_interop.py \
		--ignore=tests/test_cmqtt_interop.py \
		--ignore=tests/test_cmqtt_programming_methods_interop.py \
		--ignore=tests/test_cmqtt_dali_commissioning_interop.py \
		$(PYTEST_EXTRA)

check-thermostat-temperature-owner:
	: $${CBUS_CGATE_MOCK_BIN:?Set CBUS_CGATE_MOCK_BIN to an existing owned cgate-mock executable}
	: $${CBUS_CMQTTD_BIN:?Set CBUS_CMQTTD_BIN to an existing owned cmqttd executable}
	test -x "$${CBUS_CGATE_MOCK_BIN}"
	test -x "$${CBUS_CMQTTD_BIN}"
	PYTHONDONTWRITEBYTECODE=1 $(PY) -m pytest \
		tests/test_thermostat_temperature_model.py \
		tests/test_thermostat_temperature_owner.py \
		tests/test_thermostat_temperature_owner_backends.py \
		tests/test_thermostat_temperature.py \
		tests/test_thermostat_settings_temperature_vectors.py \
		tests/test_thermostat_quick_zone_controls.py \
		tests/test_thermostat_settings.py \
		tests/test_thermostat_settings_guard.py \
		tests/test_thermostat_remote_references.py \
		tests/test_thermostat_quick_zone_controls_backends.py \
		tests/test_ci_test_results.py \
		-q -p no:cacheprovider $(PYTEST_EXTRA)

check-conversion-xml-preservation:
	: $${CBUS_CGATE_MOCK_BIN:?Select an existing owned cgate-mock executable}
	: $${CBUS_CMQTTD_BIN:?Select an existing owned cmqttd executable}
	test -x "$${CBUS_CGATE_MOCK_BIN}"
	test -x "$${CBUS_CMQTTD_BIN}"
	PYTHONDONTWRITEBYTECODE=1 $(PY) -m pytest \
		tests/test_conversion_xml_preservation.py \
		tests/test_conversion_xml_preservation_backends.py \
		tests/test_conversion_xml_restart_backends.py \
		-q -p no:cacheprovider $(PYTEST_EXTRA)

check-thermostat-zone-controls:
	: $${CBUS_CGATE_MOCK_BIN:?Select an existing owned cgate-mock executable}
	: $${CBUS_CMQTTD_BIN:?Select an existing owned cmqttd executable}
	test -x "$${CBUS_CGATE_MOCK_BIN}"
	test -x "$${CBUS_CMQTTD_BIN}"
	PYTHONDONTWRITEBYTECODE=1 $(PY) -m pytest \
		tests/test_thermostat_zone_controls.py \
		tests/test_thermostat_zone_controls_backends.py \
		-q -p no:cacheprovider $(PYTEST_EXTRA)

check-parity-register:
	$(PY) research/map_command_classes.py --validate
	$(PY) research/build_cgate_contract_inventory.py --check
	PYTHONPATH=src:research $(PY) research/toolkit_help_disposition.py --check
	$(PY) research/build_parity_register.py --check

check-native: compile
	$(PY) research/skip_census.py --check
	$(PY) research/release_gate.py $(NATIVE_GATE_MANIFEST) --gate native \
		--junit $(NATIVE_GATE_JUNIT) --output $(NATIVE_GATE_OUTPUT)

check-hardware: compile
	: $${CBUS_HARDWARE_GATE_MANIFEST:?Set CBUS_HARDWARE_GATE_MANIFEST to the private hardware test manifest}
	$(PY) research/release_gate.py "$${CBUS_HARDWARE_GATE_MANIFEST}" --gate hardware \
		--junit $(HARDWARE_GATE_JUNIT) --output $(HARDWARE_GATE_OUTPUT)

coverage:
	$(VENV)/bin/cbus-toolkit coverage --require-complete; \
	status=$$?; echo "coverage-gate-exit=$$status (1 while parity work remains)"; exit 0

require-complete:
	$(VENV)/bin/cbus-toolkit coverage --require-complete

build-interop:
	cd $(RUST_DIR) && cargo build -p cbus-cgate -p cmqttd
	test -x "$(CGATE_MOCK_BIN)"
	test -x "$(CMQTTD_BIN)"

check-cgate-interop: compile
	test -x "$(CGATE_MOCK_BIN)"
	CBUS_CGATE_MOCK_BIN="$(CGATE_MOCK_BIN)" $(PY) -m pytest \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN4-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN8-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN8B-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN12-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN4-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN4F-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN8-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN8F-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_controls_lost_successful_save_is_not_replayed[DIMDN8-mock]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_controls_lost_successful_save_is_not_replayed[RELDN8-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[neo-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[reflection-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[classic-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[saturn-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[decorator-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[avanti-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[catalogue-red-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_lost_successful_save_is_not_replayed[reflection-mock]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_lost_successful_save_is_not_replayed[saturn-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN4-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN8-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN8B-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN12-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN4-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN4F-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN8-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN8F-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_successful_save_lost_response_is_not_replayed[DIMDN8-mock]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_successful_save_lost_response_is_not_replayed[RELDN8-mock]' \
		tests/test_rust_cgate_interop.py \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_aircon_lowercase_method_surface_is_queued_for_sending' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_aircon_set_zone_hvac_mode_method_surface_is_queued_too' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_aircon_unknown_method_reports_the_recovered_text' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_aircon_uppercase_console_grammar_stays_native' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_apiver_reports_the_recovered_138_x_equals_a_b_fragments' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_calculator_test_failure_classifies_as_a_408_catalog_refusal' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_config_obget_refuses_an_unresolvable_object' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_config_obget_streams_a_value_row_and_finishes_on_303' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_config_obget_syntax_error_fails_the_recovered_way' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_config_obget_terminates_so_toolkit_sees_the_303_finish' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_config_obset_writes_the_value_and_finishes_on_303' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_dbrenamenet_refuses_non_numeric_sources' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_dbrenamenet_refuses_unknown_networks_as_recorded' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_dbrenamenet_success_reports_the_recovered_200_ok_text' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_event_genuinely_bad_mode_strings_keep_the_408_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_event_mode_words_accepted_by_toolkit_replay_200' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_every_dispatching_inventory_class_has_a_conformance_case' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_file_dir_lists_directory_rows_for_the_virtual_root' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_file_download_of_a_missing_file_reports_an_operation_failure' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_file_download_streams_the_345_envelope_after_an_upload' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_label_clear_reports_the_recorded_200_ok_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_label_clearedlt_reports_the_200_ok_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_label_kfiget_streams_kfi_continuation_rows_then_the_final_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_label_kfiget_syntax_refuses_when_the_group_is_missing' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_label_kfiget_without_dataset_replies_the_final_kfi_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_label_kfiset_replies_the_200_ok_success_class' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_checkunit_empty_network_selection_fails_closed' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_checkunit_final_row_matches_the_200_ok_text' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_clocks_streams_address_rows_and_finishes_on_200_ok' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_sync_rety_fragment_rows_are_stable_across_retries' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_sync_streams_the_recorded_rows_then_the_captured_200_end' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_syncnew_selected_unit_in_the_model_answers_in_the_model_record' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_unravel_completes_on_the_accepted_200_ok_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_net_unravelunit_completes_on_the_captured_200_ok_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_port_cniscan_streams_129_rows_and_finishes_on_the_130_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_port_list_streams_125_rows_and_finishes_on_the_125_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_port_probe_bare_name_replies_230_ok' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_get_after_sets_streams_315_rows_and_ends_on_the_315_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_get_missing_parameter_reports_the_recorded_no_such_parameter_text' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_get_single_value_completes_on_the_315_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_get_unit_catalog_without_catalogue_reports_the_recorded_408' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_list_lock_streams_the_121_rows' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_load_failures_of_the_new_session_fall_in_the_recovered_rows' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_load_from_file_keeps_the_recorded_missing_session_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_lock_second_lock_reports_the_recorded_425_text' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_lock_start_end_cancel_hold_the_recorded_200_rows' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_quickget_missing_parameter_reports_the_recorded_parameter_text' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_quickget_missing_unit_reports_the_recorded_401_element_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_quickget_streams_the_cached_database_row_until_the_315_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_reset_to_defaults_replies_the_recovered_rows' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_save_completes_on_the_save_family_200_rows' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_units_reports_121_rows_then_the_recorded_no_open_sessions_case' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_pp_unlock_missing_lock_reports_the_recorded_426_text' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_send_literal_completes_on_a_response_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_shutdown_and_confirm_reply_their_recorded_rows' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_start_background_job_known_job_replies_200_ok' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_start_background_job_unknown_job_refuses_the_recovered_syntax' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_explicit_stylesheet_save_records_the_accepted_run' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_explicit_stylesheet_test_plan_replies_the_recorded_rows' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_extra_tokens_keep_the_400_syntax_family_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_migrate_sql_streams_199_rows_then_200_ok' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_migrate_sql_uses_the_logged_transform_shape' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_missing_output_reports_the_recorded_no_write_permission_row' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_missing_stylesheet_reports_the_recorded_408_fragment' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_new_verb_replies_an_unknown_project_refusal' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_project_streams_199_rows_then_200_ok' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_project_success_bodies_avoid_upgrade_tokens' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_transform_project_without_test_flag_uses_the_same_shape' \
		'tests/test_cgate_mock_inventory_conformance.py::CgateMockInventoryConformance::test_treexml_completes_on_the_snippet_wrapper' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[primary-collision-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[secondary-collision-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[same-boolean-duplicate-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[missing-secondary-load-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[hidden-enable-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[ordered-return-to-retained-group-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[dual-join-lookup-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[pir-enable-lookup-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_lost_save_is_not_replayed[mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_refusal_is_read_only[missing-destination-mock]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_refusal_is_read_only[excluded-after-collision-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[area-before-refresh-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[area-select-not-reserved-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[scene-after-refresh-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[scene-select-not-reserved-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[scene-padding-walk-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-duplicate-first-level-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-duplicate-across-boundary-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-compatible-hole-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-compact-hole-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-single-scene-eleven-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-first-sentinel-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-odd-pointer-blocks-later-boundaries-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[flat-enabled-compatible-hole-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_refusal_before_staging[late-scene-cannot-help-refresh-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_refusal_before_staging[first-sentinel-suppresses-getter-mock]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_enabled_scene_lost_save_is_not_replayed[mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-0-legacy43-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-0-complete47-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-1-legacy43-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-1-complete47-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-2-legacy43-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-2-complete47-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-3-legacy43-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-3-complete47-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-255-legacy43-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-255-complete47-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[override-0-to-17-legacy43-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[override-0-to-17-complete47-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_invalid_override_is_read_only[legacy43-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_invalid_override_is_read_only[complete47-mock]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_lost_save_is_not_replayed[mock]' \
		'tests/test_cgate_named_database_interop.py::test_public_named_safe_graph_separate_project_selected_sessions[mock]' \
		'tests/test_cgate_named_database_interop.py::test_public_renamed_associated_level_cli_owner_and_wire[mock]' \
		'tests/test_cgate_named_database_interop.py::test_public_associated_empty_tags_copy_after_reload[mock]' \
		'tests/test_cgate_named_database_interop.py::test_public_associated_raw_level_value_literal_and_preservation[mock]' \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_named_unit_preservation_and_lifecycle[mock]' \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_numeric_unit_issued_identity[mock]' \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_guards_are_read_only[mock]' \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_failure_is_exact_once_without_rollback[mock]' \
		'tests/test_cgate_neopro_csv_interop.py::test_public_neopro_csv_project_network_selection_on_owned_backend[mock]' \
		'tests/test_cgate_neopro_csv_interop.py::test_public_neopro_csv_late_unsupported_profile_refuses_atomically[mock]' \
		'tests/test_cgate_neopro_csv_interop.py::test_public_neopro_csv_lost_snapshot_terminal_is_not_retried[mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[dimmer-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[relay-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[classic-key-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[coupler-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[input-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_stale_plan_and_alias_collision_refuse[mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_lost_receipt_retains_scaffold_without_replay[lost-add-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_lost_receipt_retains_scaffold_without_replay[lost-save-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_lost_receipt_retains_scaffold_without_replay[lost-set-mock]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_declared_assignment_failure_keeps_reviewed_plan[mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[dimmer-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[relay-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[classic-key-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[coupler-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[input-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[backup-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[add-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[set-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[pp-save-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[delete-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[readdress-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[project-save-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[close-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[load-mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_stale_plan_and_occupied_backup_no_write[mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_declared_assignment_refusal_preserves_source[mock]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_malformed_recovery_and_apply_guards_never_connect' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_project_network_selection_on_owned_backend[mock]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_late_refusal_on_owned_backend_is_atomic[bad-profile-mock]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_late_refusal_on_owned_backend_is_atomic[channel-tail-mock]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_late_refusal_on_owned_backend_is_atomic[secondary-owner-mock]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_lost_snapshot_is_not_retried[mock]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_exact_action_creation[mock]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_action_dialog_seed_and_save[mock]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_dialog_cancel_preserves_metadata[mock]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_trigger_then_action_dialog_order[mock]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_lost_save_never_replays[mock]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_dialog_name_guards_precede_mutation[mock]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_restored_display_name_is_not_retained[mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[classic-prefix-no-inherited-hook-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[classic-prefix-no-inherited-hook-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-standard-pa6-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-standard-pa6-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[saturn-pcx-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[saturn-pcx-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[reflection-pcx-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[reflection-pcx-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-classic-model-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-classic-model-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keye-shared-spec-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keye-shared-spec-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[dlt-source-retains-dlt-only-fields-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[dlt-source-retains-dlt-only-fields-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_unknown_receipt_never_replays[lost-create-save-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_unknown_receipt_never_replays[lost-replace-delete-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_stale_plan_and_source_firmware_refuse[mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-secondary-mask-removal-before-area-reshape-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-secondary-mask-removal-before-area-reshape-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-matching-application-object-removes-primary-too-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-matching-application-object-removes-primary-too-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-unused-secondary-keeps-lexical-application-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-unused-secondary-keeps-lexical-application-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-all-secondary-area-is-independent-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-all-secondary-area-is-independent-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-forward-swap-decimal-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-forward-swap-decimal-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-catalogue-alias-forward-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-catalogue-alias-forward-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-reverse-swap-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-reverse-swap-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-alias-reverse-swap-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-alias-reverse-swap-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-six-default-fields-and-polarity-aligned-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-six-default-fields-and-polarity-aligned-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-self-retains-fresh-learning-history-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-self-retains-fresh-learning-history-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-self-no-st7-lux-rewrite-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-self-no-st7-lux-rewrite-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-to-multisensor-rename-and-fresh-unassigned-groups-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-to-multisensor-rename-and-fresh-unassigned-groups-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-multisensor-self-input-flag-overridden-and-join-reset-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-multisensor-self-input-flag-overridden-and-join-reset-replace-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_lost_success_never_replays[create-PP SAVE_TO_SOURCE-mock]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_lost_success_never_replays[replace-DBDELETE-mock]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_all_templates_and_ordered_selection[mock]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_late_refusal_is_atomic[bad-profile-mock]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_late_refusal_is_atomic[missing-application-mock]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_lost_snapshot_is_not_retried[mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[corridor-and-activation-mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[cancel-repeat-mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[preceding-enable-mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[scene-interleave-mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[initial-scene-getter-mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[corridor-future-absence-mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[application-switch-future-absence-mock]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_lost_save_success_is_not_replayed[mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keybir2-literal-keyb2-catalogue-alias-create-mock]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keybir2-literal-keyb2-catalogue-alias-replace-mock]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_all_literals_and_ordered_selection[mock]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_lost_snapshot_is_terminal_without_replay[mock]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[bad-profile-mock]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[missing-application-mock]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[missing-secondary-input-group-mock]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[missing-unused-temperature-group-mock]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[bad-fan-route-mock]' \
		'tests/test_cgate_project_documentation_interop.py::test_public_database_document_snapshot_and_literal_bodies[mock]' \
		'tests/test_cgate_project_documentation_interop.py::test_public_database_document_absent_network_is_atomic[mock]' \
		'tests/test_cgate_project_documentation_interop.py::test_public_database_document_lost_snapshot_has_no_output_or_retry[mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[application-description-group-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[cancel-repeated-primary-secondary-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-application-group-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-cancelled-application-fresh-primary-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-initial-scene-before-action-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-application-scene-corridor-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[preceding-and-future-owner-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[expanded-reserved-confirmed-mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_lost_save_is_not_replayed[mock]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_add_guards_refuse_without_persistent_send[mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[default-repair-grid-before-widget-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[cancel-repeated-selected-list-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[absent-collection-chinese-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[zero-default-first-selected-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[allocated-widget-then-grid-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[language-parent-and-scene-add-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_lost_success_stops_without_replay[add-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_lost_success_stops_without_replay[set-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_lost_success_stops_without_replay[pp-save-mock]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_invalid_history_never_writes[mock]' \
		'tests/test_cgate_project_documentation_sensors_interop.py::test_public_database_document_sensor_families_preserves_snapshot[mock]' \
		'tests/test_cgate_project_documentation_wireless_interop.py::test_public_database_document_wireless_families_preserves_snapshot[mock]' \
		'tests/test_cgate_project_documentation_l1_interop.py::test_public_database_document_l1_preserves_snapshot_and_literal_body[mock]' \
		'tests/test_cgate_project_documentation_architectural_interop.py::test_public_database_document_architectural_families_preserves_snapshot[mock]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_history_preview_apply_and_preservation[cell-transactions-mock]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_history_preview_apply_and_preservation[cached-split-name-mock]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_history_preview_apply_and_preservation[malformed-preserved-mock]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_pending_cell_close_refuses_without_write[mock]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_lost_successful_save_is_not_replayed[mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[accept-both-new-groups-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[decline-both-preserve-opaque-existing-value-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[accept-setback-preserve-opaque-used-value-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[accept-setback-decline-schedule-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[decline-setback-accept-schedule-graph-only-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[decline-both-missing-levels-noop-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[basic-accept-complete-addresses-noop-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[basic-alias-accept-group-zero-skip-unused-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_lost_successful_level_set_never_deletes_or_replays[setback-value-mock]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_lost_successful_level_set_never_deletes_or_replays[schedule-tag-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[cancel-provisional-name-collision-noop-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[fan-adds-use-evolving-numeric-inventory-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[ordered-history-preserves-opaque-level-value-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[basic-interleaved-add-retained-after-reselection-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[basic-alias-shared-enable-and-accepted-levels-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[slave-damper-add-retains-group-and-normalizes-plant-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_history_refused_before_backup[later-add-sees-earlier-name-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_history_refused_before_backup[accepted-add-then-final-reference-collision-mock]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_lost_successful_creation_never_replays[mock]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[shared-object-repeated-quoted-edits-mock]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[nbsp-temporary-name-swap-mock]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[add-edit-issued-identity-and-reselect-original-mock]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[cancel-and-omitted-long-name-noop-mock]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[shared-object-edits-preserve-opaque-existing-value-mock]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_duplicate_refused_before_backup[mock]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_lost_successful_set_never_replays[mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[unique-ASCII-default-reuse-then-omitted-Edit-mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[missing-ASCII-default-create-amid-Unicode-mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[distinct-Unicode-Edits-after-ASCII-default-reuse-mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[programmable-damper-ASCII-default-reuse-amid-Unicode-mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_ambiguity_and_duplicate_Edit_refuse_before_backup[ambiguous-ASCII-default-still-refused-mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_ambiguity_and_duplicate_Edit_refuse_before_backup[ASCII-duplicate-Edit-still-refused-mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_snapshot_keeps_unrelated_opaque_Value_freshness[mock]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_then_lost_quoted_Unicode_Edit_never_replays[mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA-show-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA-relay-warnings-master-independent-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA5-show-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA5-relay-warnings-master-independent-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB-show-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB-relay-warnings-master-independent-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB5-show-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB5-relay-warnings-master-independent-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-mask-only-no-inferred-update-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[inactive-caches-before-unused-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[expansion-shrink-reexpand-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[bit-zero-not-a-damper-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-1-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-2-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-3-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-4-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[first-free-not-old-source-byte-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[four-first-free-source-order-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[same-generated-tag-existing-reuse-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[generated-tag-at-unused-no-create-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[slave-missing-remains-nil-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[slave-existing-stays-model-bound-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[reopen-does-not-clear-cache-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[after-show-help-only-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[click-true-alert-without-model-write-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[click-false-no-alert-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[setup-checked-does-not-click-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-0-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-1-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-2-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-3-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-6-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-10-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-and-click-separate-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[graph-only-created-zones-retained-without-pp-change-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_history_refuses_before_backup[group-callback-requires-form-show-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-binding-save-factor-6-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_lost_successful_save_never_replays[PROJECT SAVE-binding-save-factor-6-mock]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_opaque_level_stale_refuses_before_backup[mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[programmable-temporary-unused-fan-swap-mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[programmable-alias-shared-load-order-mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[basic-generated-peer-and-unused-damper-mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[basic-alias-create-prefix-and-reassign-mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[resolve-only-rename-without-pp-change-mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_refusal_before_backup[direct-excluded-fan-swap-mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_refusal_before_backup[ambiguous-generated-peer-mock]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_lost_successful_rename_never_replays[mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[programmable-joined-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[programmable-alias-cross-application-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[basic-lighting-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[basic-alias-one-unused-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[graph-only-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[already-present-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[disable-still-creates-enable-application-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_reference_collision_refused_before_mutation[mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_stale_snapshot_refused_before_backup[unrelated-graph-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_stale_snapshot_refused_before_backup[pp-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-mock]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_lost_successful_save_never_replays[PROJECT SAVE-mock]' \
		'tests/test_cgate_project_documentation_native_addresses_interop.py::test_public_native_report_exact_named_identity_and_physical_references[mock-thermostat]' \
		'tests/test_cgate_project_documentation_native_addresses_interop.py::test_public_native_report_exact_named_identity_and_physical_references[mock-wireless]' \
		'tests/test_cgate_project_documentation_st7_light_level_interop.py::test_public_database_document_st7_zero_timers_stored_scenes_and_direct_roles[mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[application-secondary-selector-one-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[trigger-callback-action-valid-in-both-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[action-selected-duplicate-name-exact-identity-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[null-current-retains-stale-action-binding-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[scene-two-rebinding-does-not-leak-first-labels-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[label-selection-3-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_refusals_precede_database_writes[cache-injection-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_refusals_precede_database_writes[future-parent-action-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_prior_parent_add_visible_later_add_excluded[mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_lost_successful_save_never_replayed[pp-save-mock]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_lost_successful_save_never_replayed[project-save-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[action-add-explicit-rebind-sees-new-generation-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[action-add-current-getter-view-new-old-binding-separate-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[canceled-action-add-keeps-bound-generation-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[trigger-add-then-explicit-callback-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[canceled-trigger-add-keeps-current-and-inventory-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[old42-choice-writes-current43-setter-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[old42-existing-choice-current43-existing-labels-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[trigger-callback-creates-missing-retained-action-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[missing-trigger-getter-requested-not-first-free-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[initial-loader-reserves-before-first-dialog-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[all-eight-loader-getters-reserve-before-first-dialog-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[later-initial-getter-keeps-earlier-label-generation-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_ordered_parent_add99_scene_add2_later_add100[mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[terminal-fallback-zero-not-borrowed-early-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_standalone_owner[action-add-explicit-rebind-sees-new-generation-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_standalone_owner[missing-trigger-getter-requested-not-first-free-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_standalone_owner[terminal-fallback-zero-not-borrowed-early-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_refusal_before_creation[new-choice-stale-bound-generation-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_refusal_before_creation[divergent-action-add-combo-target-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_refusal_before_creation[pending-name-wrong-bound-target-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_known_failure_rolls_back_created_graph[mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_lost_successful_save_never_replayed[pp-save-mock]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_lost_successful_save_never_replayed[project-save-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[dynamic-text-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[project-font-image-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[text-image-collision-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[decoded-dltp-icon-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[label-and-status-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[static-commit-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[language-current-rows-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[pending-refusal-mock]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_lost_successful_save_is_not_replayed[mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[enable-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[timer-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[shutter-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[multilevel-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[fan-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[room-courtesy-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[all-six-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[fan-four-status-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-select-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-cycle-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-name-before-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-name-timer-before-fan-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-name-timer-before-scene-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[pending-mock]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_controls_lost_successful_save_is_not_replayed[mock]' \
		'tests/test_cgate_edlt_global_images_interop.py::test_public_automatic_global_all_16_masks_preserve_two_divergent_targets[mock]' \
		'tests/test_cgate_edlt_global_images_interop.py::test_public_global_lost_first_target_save_stops_without_replay[mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[zone-control-readonly-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[source-select-readonly-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[source-control-readonly-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[zone-explicit-callbacks-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[select-hidden-status-allocation-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[control-opaque-fields-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[full-cached-name-cross-family-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[new-select-deferred-globals-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_pending_and_preconnection_refusals[pending-text-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_pending_and_preconnection_refusals[invalid-selector-preconnection-mock]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_lost_successful_save_is_not_replayed[mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[timer-readonly-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[timer-callbacks-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[shutter-readonly-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[shutter-callbacks-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[room-courtesy-readonly-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[room-courtesy-callbacks-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[mixed-three-callbacks-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[timer-default-then-callbacks-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[shutter-default-then-callbacks-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[room-courtesy-default-then-callbacks-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_preconnection_refusals[timer-injected-state-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_preconnection_refusals[room-courtesy-injected-state-mock]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_lost_successful_save_is_not_replayed[mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[retained-raw-readonly-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[functional-all-bindings-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-one-grow-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-four-grow-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-same-double-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-shrink-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-already-blank-neighbor-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[ordinary-conversion-then-display-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[scalar-grow-callback-shrink-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[source-setup-explicit-read-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[two-controls-same-global-value-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_preconnection_refusals[caller-state-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_preconnection_refusals[wrong-ordinal-mock]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_lost_successful_save_is_not_replayed[mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[action-new-retains-old-items-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[action-old-selected-trigger-new-raw-trigger-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[action-cancel-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[trigger-new-explicit-write-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[trigger-cancel-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-zero-address-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-one-address-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-two-address-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-secondary-zero-address-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-no-selected-row-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-multiple-selected-rows-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-valid-getter-retains-old-labels-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-explicit-setter-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-explicit-refresh-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-cancel-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-noop-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[later-language-cannot-enter-earlier-view-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-and-action-old-binding-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_known_failure_restores_source[action-new-retains-old-items-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_known_failure_restores_source[language-explicit-setter-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[pp-save-action-new-retains-old-items-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[pp-save-language-explicit-setter-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[project-save-action-new-retains-old-items-mock]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[project-save-language-explicit-setter-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[ascii64-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[multibyte64-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[split63-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[astral64-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[old63-reserved-new62-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[unicode-blank-clear-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[u001c-is-not-dotnet-blank-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[bom-is-not-dotnet-blank-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[u180e-with-known-nonblank-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[malformed-exact-reuse-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[ordered-grid-control-widget-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_pending_scene_name_and_cache_injection_refuse_without_write[pending-name-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_pending_scene_name_and_cache_injection_refuse_without_write[cache-injection-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_lost_successful_save_not_replayed[pp-save-mock]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_lost_successful_save_not_replayed[project-save-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-master-live-display-and-tail-pc_tsb-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-retained-disabled-flags-pc_tsb-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-slave-live-display-four-pc_tsb-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-master-live-display-and-tail-pc_tsb5-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-retained-disabled-flags-pc_tsb5-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-slave-live-display-four-pc_tsb5-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[programmable-include-exclude-live-pc_tsa-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-reuse-pc_tsa-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-allocate-pc_tsa-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[programmable-include-exclude-live-pc_tsa5-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-reuse-pc_tsa5-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-allocate-pc_tsa5-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[changed-loaded-role-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[pending-source-message-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[consumed-source-message-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[invalid-display-before-master-setup-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_lost_successful_save_never_replays[PROJECT SAVE-mock]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_opaque_level_stale_refuses[mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsa-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsa5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsb-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsb5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsa-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsa5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsb-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsb5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsa-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsa5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsb-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsb5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsa-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsa5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsb-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsb5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsa-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsa5-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsb-mock]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsb5-mock]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_retained_native_prefix_order_filters_and_routes[mock]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_saved_load_runtime_reannouncement_preserves_order[mock]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_typed_replace_readdress_copy_delete_recreate[mock]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_complete_network_replacement_retains_and_appends[mock]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_project_copy_native_archive_and_graph_isolation[mock]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_lost_import_success_is_not_replayed_or_rolled_back[mock]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_invalid_python_document_has_no_prefix_mutation[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_lost_301_no_replay_or_inverse_cleanup[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_lost_project_save_preserves_complete_copy[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_sibling_conflicts_do_not_mutate[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_unsaved_close_drops_only_destination[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_wrong_parent_and_raw_level_refuse[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_cross_project_copy_preserves_source[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_oid_copy_to_network_oid[mock]' \
		'tests/test_application_copy_safe_backends.py::test_public_numeric_application_copy_complete_save_reload_isolation[mock]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_lost_success_is_not_replayed[mock-lost-move]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_lost_success_is_not_replayed[mock-lost-save]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_move_preserves_full_graph[mock-numeric]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_move_preserves_full_graph[mock-oid]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_noop_rename_and_replacement_share_identity[mock]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-blank-name]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-hex]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-minus]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-name-collision]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-occupied]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-overflow]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-plus]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[mock-text]' \
		'tests/test_ordinary_level_value_backends.py::test_public_numeric_level_byte_edit_readbacks_save_reload[mock]' \
		'tests/test_ordinary_level_value_backends.py::test_public_invalid_numeric_level_bytes_refuse_atomically[mock]' \
		'tests/test_ordinary_level_value_backends.py::test_public_plain_and_copied_null_levels_become_bytes[mock]' \
		'tests/test_ordinary_level_value_backends.py::test_public_numeric_then_issued_oid_keeps_coherent_aliases[mock]' \
		'tests/test_ordinary_level_value_backends.py::test_public_selected_project_copy_retained_oid_bytes_are_isolated[mock]' \
		'tests/test_ordinary_level_value_backends.py::test_public_associated_raw_level_owner_keeps_its_lexemes[mock]' \
		'tests/test_ordinary_level_value_followon_backends.py::test_public_numeric_level_lost_success_is_not_replayed[mock-value]' \
		'tests/test_ordinary_level_value_followon_backends.py::test_public_numeric_level_lost_success_is_not_replayed[mock-save]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_creation_preserve_and_default_reset[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_replace_backup_reopen_and_recovery_preserve[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_creation_mixed_separator_loss_refuses[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_backup_preserved_separator_loss_stops_before_add[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_predelete_preserve_parent_tail_loss_keeps_source[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_reopen_cdata_loss_refuses_completed_receipt[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_recovery_current_or_backup_space_loss_read_only[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_save_refusal_retains_preserved_graph[mock]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_lost_save_200_retains_graph_without_replay[mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-UIAllocatedZones-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-InternalPlantZones-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-InternalPlantModes-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-MeasuredZones-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-CoolingPlantInstalledZones-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-VentingPlantInstalledZones-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-HeatingPlantInstalledZones-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[empty-heating-callback-chain-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[vent-mode-family-fan-save-tail-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[basic-operation-zone-tail-pc_tsb-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[basic-operation-zone-tail-pc_tsb5-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_refuses_before_backup[unsettled-profile-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_refuses_before_backup[pending-queue-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_failed_stage_never_saves_or_inverts[mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-mock]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_lost_successful_save_never_replays[PROJECT SAVE-mock]' \
		'tests/test_toolkit_client_inventory.py::test_mock_replies_fit_toolkit_parsers' \
		-q -p no:cacheprovider $(CGATE_INTEROP_PYTEST_EXTRA)

check-cmqtt-interop: compile
	test -x "$(CMQTTD_BIN)"
	CBUS_CMQTTD_BIN="$(CMQTTD_BIN)" $(PY) -m pytest \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[primary-collision-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[secondary-collision-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[same-boolean-duplicate-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[missing-secondary-load-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[hidden-enable-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[ordered-return-to-retained-group-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[dual-join-lookup-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_ordered_controls_save_and_reopen[pir-enable-lookup-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_lost_save_is_not_replayed[daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_refusal_is_read_only[missing-destination-daemon]' \
		'tests/test_cgate_senll_controls_interop.py::test_public_senll_refusal_is_read_only[excluded-after-collision-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[area-before-refresh-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[area-select-not-reserved-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[scene-after-refresh-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[scene-select-not-reserved-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[scene-padding-walk-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-duplicate-first-level-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-duplicate-across-boundary-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-compatible-hole-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-compact-hole-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-single-scene-eleven-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-first-sentinel-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[enabled-odd-pointer-blocks-later-boundaries-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_save_and_reopen[flat-enabled-compatible-hole-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_refusal_before_staging[late-scene-cannot-help-refresh-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_inventory_refusal_before_staging[first-sentinel-suppresses-getter-daemon]' \
		'tests/test_cgate_senll_inventory_interop.py::test_public_senll_enabled_scene_lost_save_is_not_replayed[daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-0-legacy43-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-0-complete47-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-1-legacy43-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-1-complete47-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-2-legacy43-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[stored-2-complete47-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-3-legacy43-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-3-complete47-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-255-legacy43-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[preserved-255-complete47-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[override-0-to-17-legacy43-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_save_and_reopen[override-0-to-17-complete47-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_invalid_override_is_read_only[legacy43-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_invalid_override_is_read_only[complete47-daemon]' \
		'tests/test_cgate_senll_global_interop.py::test_public_senll_global_lost_save_is_not_replayed[daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN4-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN8-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN8B-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[RELDN12-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN4-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN4F-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN8-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_ordered_controls_all_profiles[DIMDN8F-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_controls_lost_successful_save_is_not_replayed[DIMDN8-daemon]' \
		'tests/test_cgate_din_controls_interop.py::test_public_din_controls_lost_successful_save_is_not_replayed[RELDN8-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[neo-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[reflection-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[classic-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[saturn-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[decorator-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[avanti-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_all_contexts[catalogue-red-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_lost_successful_save_is_not_replayed[reflection-daemon]' \
		'tests/test_neo_indicator_editor_backends.py::test_public_neo_indicator_editor_lost_successful_save_is_not_replayed[saturn-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN4-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN8-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN8B-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[RELDN12-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN4-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN4F-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN8-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_toolkit_save_all_profiles[DIMDN8F-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_successful_save_lost_response_is_not_replayed[DIMDN8-daemon]' \
		'tests/test_cgate_din_save_interop.py::test_public_din_successful_save_lost_response_is_not_replayed[RELDN8-daemon]' \
		tests/test_cmqtt_interop.py tests/test_cmqtt_programming_methods_interop.py \
		tests/test_cmqtt_dali_commissioning_interop.py \
		tests/test_cmqtt_network_new_cli.py \
		tests/test_cmqtt_network_save_db_cli.py tests/test_cgate_file_upload.py \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_aircon_lowercase_method_surface_is_queued_for_sending' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_aircon_set_zone_hvac_mode_method_surface_is_queued_too' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_aircon_unknown_method_reports_the_recovered_text' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_aircon_uppercase_console_grammar_stays_native' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_apiver_reports_the_recovered_138_x_equals_a_b_fragments' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_calculator_test_failure_classifies_as_a_408_catalog_refusal' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_config_obget_refuses_an_unresolvable_object' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_config_obget_streams_a_value_row_and_finishes_on_303' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_config_obget_syntax_error_fails_the_recovered_way' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_config_obget_terminates_so_toolkit_sees_the_303_finish' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_config_obset_writes_the_value_and_finishes_on_303' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_dbrenamenet_refuses_non_numeric_sources' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_dbrenamenet_refuses_unknown_networks_as_recorded' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_dbrenamenet_success_reports_the_recovered_200_ok_text' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_event_genuinely_bad_mode_strings_keep_the_408_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_event_mode_words_accepted_by_toolkit_replay_200' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_every_dispatching_inventory_class_has_a_conformance_case' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_file_dir_lists_directory_rows_for_the_virtual_root' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_file_download_of_a_missing_file_reports_an_operation_failure' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_file_download_streams_the_345_envelope_after_an_upload' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_label_clear_reports_the_recorded_200_ok_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_label_clearedlt_reports_the_200_ok_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_label_kfiget_streams_kfi_continuation_rows_then_the_final_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_label_kfiget_syntax_refuses_when_the_group_is_missing' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_label_kfiget_without_dataset_replies_the_final_kfi_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_label_kfiset_replies_the_200_ok_success_class' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_label_kfiset_short_form_reports_cmqttd_grammar' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_managed_pp_get_462_rows_are_recorded_but_not_modelled_here' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_checkunit_empty_network_selection_fails_closed' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_checkunit_final_row_matches_the_200_ok_text' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_clocks_streams_address_rows_and_finishes_on_200_ok' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_sync_duplicate_marker_rows_stay_pci_peer_cases' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_sync_rety_fragment_rows_are_stable_across_retries' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_sync_streams_the_recorded_rows_then_the_captured_200_end' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_syncnew_selected_unit_in_the_model_answers_in_the_model_record' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_syncnew_staged_discovery_finishes_stay_service_cases' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_unravel_completes_on_the_accepted_200_ok_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_net_unravelunit_completes_on_the_captured_200_ok_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_port_cniscan_streams_129_rows_and_finishes_on_the_130_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_port_list_streams_125_rows_and_finishes_on_the_125_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_port_probe_bare_name_replies_230_ok' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_get_after_sets_streams_315_rows_and_ends_on_the_315_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_get_missing_parameter_reports_the_recorded_no_such_parameter_text' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_get_single_value_completes_on_the_315_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_get_unit_catalog_without_catalogue_reports_the_recorded_408' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_list_lock_streams_the_121_rows' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_load_failures_of_the_new_session_fall_in_the_recovered_rows' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_load_from_file_keeps_the_recorded_missing_session_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_load_save_progress_fragments_stay_physical_pp_cases' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_lock_second_lock_reports_the_recorded_425_text' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_lock_start_end_cancel_hold_the_recorded_200_rows' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_quickget_missing_parameter_reports_the_recorded_parameter_text' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_quickget_missing_unit_reports_the_recorded_401_element_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_quickget_streams_the_cached_database_row_until_the_315_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_reset_to_defaults_replies_the_recovered_rows' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_save_completes_on_the_save_family_200_rows' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_units_reports_121_rows_then_the_recorded_no_open_sessions_case' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_pp_unlock_missing_lock_reports_the_recorded_426_text' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_send_literal_completes_on_a_response_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_shutdown_and_confirm_reply_their_recorded_rows' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_start_background_job_known_job_replies_200_ok' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_start_background_job_unknown_job_refuses_the_recovered_syntax' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_explicit_stylesheet_save_records_the_accepted_run' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_explicit_stylesheet_test_plan_replies_the_recorded_rows' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_extra_tokens_keep_the_400_syntax_family_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_migrate_sql_streams_199_rows_then_200_ok' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_migrate_sql_uses_the_logged_transform_shape' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_missing_output_reports_the_recorded_no_write_permission_row' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_missing_stylesheet_reports_the_recorded_408_fragment' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_new_verb_replies_an_unknown_project_refusal' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_project_streams_199_rows_then_200_ok' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_project_success_bodies_avoid_upgrade_tokens' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_transform_project_without_test_flag_uses_the_same_shape' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_treexml_completes_on_the_snippet_wrapper' \
		'tests/test_cmqtt_inventory_conformance.py::CmqttInventoryConformance::test_unravel_progress_and_error_rows_are_pci_peer_cases' \
		'tests/test_cgate_named_database_interop.py::test_public_named_safe_graph_separate_project_selected_sessions[daemon]' \
		'tests/test_cgate_named_database_interop.py::test_public_renamed_associated_level_cli_owner_and_wire[daemon]' \
		tests/test_cgate_named_database_interop.py::test_public_renamed_associated_level_cli_auth_and_restart \
		'tests/test_cgate_named_database_interop.py::test_public_associated_empty_tags_copy_after_reload[daemon]' \
		tests/test_cgate_named_database_interop.py::test_public_associated_empty_tags_copy_auth_stops_before_initializer \
		'tests/test_cgate_named_database_interop.py::test_public_associated_raw_level_value_literal_and_preservation[daemon]' \
		tests/test_cgate_named_database_interop.py::test_public_associated_raw_level_value_auth_and_restart \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_named_unit_preservation_and_lifecycle[daemon]' \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_numeric_unit_issued_identity[daemon]' \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_guards_are_read_only[daemon]' \
		'tests/test_cgate_barcode_database_interop.py::test_public_barcode_failure_is_exact_once_without_rollback[daemon]' \
		'tests/test_cgate_neopro_csv_interop.py::test_public_neopro_csv_project_network_selection_on_owned_backend[daemon]' \
		'tests/test_cgate_neopro_csv_interop.py::test_public_neopro_csv_late_unsupported_profile_refuses_atomically[daemon]' \
		'tests/test_cgate_neopro_csv_interop.py::test_public_neopro_csv_lost_snapshot_terminal_is_not_retried[daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[dimmer-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[relay-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[classic-key-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[coupler-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_preview_apply_family[input-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_stale_plan_and_alias_collision_refuse[daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_lost_receipt_retains_scaffold_without_replay[lost-add-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_lost_receipt_retains_scaffold_without_replay[lost-save-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_lost_receipt_retains_scaffold_without_replay[lost-set-daemon]' \
		'tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_declared_assignment_failure_keeps_reviewed_plan[daemon]' \
		tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_authentication_refuses_before_planning_or_writes \
		tests/test_cgate_toolkit_tweaker_interop.py::test_public_toolkit_tweaker_local_guards_never_connect \
		tests/test_cgate_barcode_database_interop.py::test_public_barcode_owned_login_denial_and_positive_apply \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[dimmer-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[relay-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[classic-key-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[coupler-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_replace_full_family_lifecycle[input-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[backup-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[add-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[set-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[pp-save-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[delete-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[readdress-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[project-save-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[close-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_lost_receipt_never_replays[load-daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_stale_plan_and_occupied_backup_no_write[daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_declared_assignment_refusal_preserves_source[daemon]' \
		'tests/test_cgate_toolkit_tweaker_lifecycle_interop.py::test_public_tweaker_lifecycle_authentication_redacts_and_stops_before_write' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_project_network_selection_on_owned_backend[daemon]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_late_refusal_on_owned_backend_is_atomic[bad-profile-daemon]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_late_refusal_on_owned_backend_is_atomic[channel-tail-daemon]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_late_refusal_on_owned_backend_is_atomic[secondary-owner-daemon]' \
		'tests/test_cgate_csv_families_interop.py::test_public_csv_families_lost_snapshot_is_not_retried[daemon]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_exact_action_creation[daemon]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_action_dialog_seed_and_save[daemon]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_dialog_cancel_preserves_metadata[daemon]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_trigger_then_action_dialog_order[daemon]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_lost_save_never_replays[daemon]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_dialog_name_guards_precede_mutation[daemon]' \
		'tests/test_cgate_edlt_scene_add_dialog_interop.py::test_public_scene_manager_restored_display_name_is_not_retained[daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[classic-prefix-no-inherited-hook-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[classic-prefix-no-inherited-hook-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-standard-pa6-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-standard-pa6-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[saturn-pcx-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[saturn-pcx-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[reflection-pcx-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[reflection-pcx-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-classic-model-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[neo-classic-model-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keye-shared-spec-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keye-shared-spec-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[dlt-source-retains-dlt-only-fields-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[dlt-source-retains-dlt-only-fields-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_unknown_receipt_never_replays[lost-create-save-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_unknown_receipt_never_replays[lost-replace-delete-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_stale_plan_and_source_firmware_refuse[daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_auth_stops_before_selection_or_write[daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-secondary-mask-removal-before-area-reshape-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-secondary-mask-removal-before-area-reshape-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-matching-application-object-removes-primary-too-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-matching-application-object-removes-primary-too-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-unused-secondary-keeps-lexical-application-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-unused-secondary-keeps-lexical-application-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-all-secondary-area-is-independent-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[neo-all-secondary-area-is-independent-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-forward-swap-decimal-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-forward-swap-decimal-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-catalogue-alias-forward-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-catalogue-alias-forward-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-reverse-swap-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-reverse-swap-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-alias-reverse-swap-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[dali-alias-reverse-swap-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-six-default-fields-and-polarity-aligned-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-six-default-fields-and-polarity-aligned-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-self-retains-fresh-learning-history-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-pir-self-retains-fresh-learning-history-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-self-no-st7-lux-rewrite-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-self-no-st7-lux-rewrite-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-to-multisensor-rename-and-fresh-unassigned-groups-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-light-level-to-multisensor-rename-and-fresh-unassigned-groups-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-multisensor-self-input-flag-overridden-and-join-reset-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_literal_and_lifecycle[older-multisensor-self-input-flag-overridden-and-join-reset-replace-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_lost_success_never_replays[create-PP SAVE_TO_SOURCE-daemon]' \
		'tests/test_cgate_toolkit_tweaker_remaining_interop.py::test_public_remaining_conversion_lost_success_never_replays[replace-DBDELETE-daemon]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_all_templates_and_ordered_selection[daemon]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_late_refusal_is_atomic[bad-profile-daemon]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_late_refusal_is_atomic[missing-application-daemon]' \
		'tests/test_cgate_csv_completion_interop.py::test_public_csv_completion_lost_snapshot_is_not_retried[daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[corridor-and-activation-daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[cancel-repeat-daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[preceding-enable-daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[scene-interleave-daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[initial-scene-getter-daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[corridor-future-absence-daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_history_one_save_and_full_preservation[application-switch-future-absence-daemon]' \
		'tests/test_cgate_edlt_parent_add_dialog_interop.py::test_public_parent_add_lost_save_success_is_not_replayed[daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keybir2-literal-keyb2-catalogue-alias-create-daemon]' \
		'tests/test_cgate_toolkit_tweaker_dlt_interop.py::test_public_dlt_tweaker_profile_create_and_replace[keybir2-literal-keyb2-catalogue-alias-replace-daemon]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_all_literals_and_ordered_selection[daemon]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_lost_snapshot_is_terminal_without_replay[daemon]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[bad-profile-daemon]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[missing-application-daemon]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[missing-secondary-input-group-daemon]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[missing-unused-temperature-group-daemon]' \
		'tests/test_cgate_csv_last_profiles_interop.py::test_public_csv_last_profiles_refusal_is_atomic[bad-fan-route-daemon]' \
		'tests/test_cgate_project_documentation_interop.py::test_public_database_document_snapshot_and_literal_bodies[daemon]' \
		'tests/test_cgate_project_documentation_interop.py::test_public_database_document_absent_network_is_atomic[daemon]' \
		'tests/test_cgate_project_documentation_interop.py::test_public_database_document_lost_snapshot_has_no_output_or_retry[daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[application-description-group-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[cancel-repeated-primary-secondary-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-application-group-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-cancelled-application-fresh-primary-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-initial-scene-before-action-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[reset-application-scene-corridor-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[preceding-and-future-owner-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_complete_history[expanded-reserved-confirmed-daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_reset_add_lost_save_is_not_replayed[daemon]' \
		'tests/test_cgate_edlt_application_reset_add_interop.py::test_public_application_add_guards_refuse_without_persistent_send[daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[default-repair-grid-before-widget-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[cancel-repeated-selected-list-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[absent-collection-chinese-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[zero-default-first-selected-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[allocated-widget-then-grid-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_parent_complete_history[language-parent-and-scene-add-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_lost_success_stops_without_replay[add-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_lost_success_stops_without_replay[set-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_lost_success_stops_without_replay[pp-save-daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_invalid_history_never_writes[daemon]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_authentication_stops_before_write[missing]' \
		'tests/test_cgate_edlt_static_language_add_interop.py::test_public_static_language_authentication_stops_before_write[wrong]' \
		'tests/test_cgate_project_documentation_sensors_interop.py::test_public_database_document_sensor_families_preserves_snapshot[daemon]' \
		'tests/test_cgate_project_documentation_wireless_interop.py::test_public_database_document_wireless_families_preserves_snapshot[daemon]' \
		'tests/test_cgate_project_documentation_l1_interop.py::test_public_database_document_l1_preserves_snapshot_and_literal_body[daemon]' \
		'tests/test_cgate_project_documentation_architectural_interop.py::test_public_database_document_architectural_families_preserves_snapshot[daemon]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_history_preview_apply_and_preservation[cell-transactions-daemon]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_history_preview_apply_and_preservation[cached-split-name-daemon]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_history_preview_apply_and_preservation[malformed-preserved-daemon]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_pending_cell_close_refuses_without_write[daemon]' \
		'tests/test_cgate_edlt_static_grid_editor_interop.py::test_public_static_grid_lost_successful_save_is_not_replayed[daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[accept-both-new-groups-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[decline-both-preserve-opaque-existing-value-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[accept-setback-preserve-opaque-used-value-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[accept-setback-decline-schedule-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[decline-setback-accept-schedule-graph-only-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[decline-both-missing-levels-noop-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[basic-accept-complete-addresses-noop-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_accepted_remote_level_choices[basic-alias-accept-group-zero-skip-unused-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_lost_successful_level_set_never_deletes_or_replays[setback-value-daemon]' \
		'tests/test_thermostat_remote_levels_backends.py::test_public_lost_successful_level_set_never_deletes_or_replays[schedule-tag-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[cancel-provisional-name-collision-noop-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[fan-adds-use-evolving-numeric-inventory-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[ordered-history-preserves-opaque-level-value-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[basic-interleaved-add-retained-after-reselection-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[basic-alias-shared-enable-and-accepted-levels-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_histories_and_one_save[slave-damper-add-retains-group-and-normalizes-plant-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_history_refused_before_backup[later-add-sees-earlier-name-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_history_refused_before_backup[accepted-add-then-final-reference-collision-daemon]' \
		'tests/test_thermostat_output_add_backends.py::test_public_output_add_lost_successful_creation_never_replays[daemon]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[shared-object-repeated-quoted-edits-daemon]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[nbsp-temporary-name-swap-daemon]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[add-edit-issued-identity-and-reselect-original-daemon]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[cancel-and-omitted-long-name-noop-daemon]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_histories_preserve_identity_and_graph[shared-object-edits-preserve-opaque-existing-value-daemon]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_duplicate_refused_before_backup[daemon]' \
		'tests/test_thermostat_output_edit_backends.py::test_public_output_edit_lost_successful_set_never_replays[daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[unique-ASCII-default-reuse-then-omitted-Edit-daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[missing-ASCII-default-create-amid-Unicode-daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[distinct-Unicode-Edits-after-ASCII-default-reuse-daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_load_and_Edit_preserve_Unicode_and_opaque_Values[programmable-damper-ASCII-default-reuse-amid-Unicode-daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_ambiguity_and_duplicate_Edit_refuse_before_backup[ambiguous-ASCII-default-still-refused-daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_ambiguity_and_duplicate_Edit_refuse_before_backup[ASCII-duplicate-Edit-still-refused-daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_snapshot_keeps_unrelated_opaque_Value_freshness[daemon]' \
		'tests/test_thermostat_output_default_unicode_backends.py::test_public_ASCII_default_then_lost_quoted_Unicode_Edit_never_replays[daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA-show-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA-relay-warnings-master-independent-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA5-show-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSA5-relay-warnings-master-independent-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB-show-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB-relay-warnings-master-independent-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB5-show-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[PC_TSB5-relay-warnings-master-independent-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-mask-only-no-inferred-update-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[inactive-caches-before-unused-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[expansion-shrink-reexpand-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[bit-zero-not-a-damper-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-1-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-2-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-3-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[only-zone-4-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[first-free-not-old-source-byte-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[four-first-free-source-order-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[same-generated-tag-existing-reuse-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[generated-tag-at-unused-no-create-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[slave-missing-remains-nil-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[slave-existing-stays-model-bound-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[reopen-does-not-clear-cache-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[after-show-help-only-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[click-true-alert-without-model-write-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[click-false-no-alert-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[setup-checked-does-not-click-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-0-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-1-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-2-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-3-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-6-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-save-factor-10-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[binding-and-click-separate-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_explicit_damper_zone_history[graph-only-created-zones-retained-without-pp-change-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_history_refuses_before_backup[group-callback-requires-form-show-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-binding-save-factor-6-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_lost_successful_save_never_replays[PROJECT SAVE-binding-save-factor-6-daemon]' \
		'tests/test_thermostat_damper_controls_backends.py::test_public_damper_opaque_level_stale_refuses_before_backup[daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[programmable-temporary-unused-fan-swap-daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[programmable-alias-shared-load-order-daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[basic-generated-peer-and-unused-damper-daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[basic-alias-create-prefix-and-reassign-daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_load_and_ordered_selections[resolve-only-rename-without-pp-change-daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_refusal_before_backup[direct-excluded-fan-swap-daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_refusal_before_backup[ambiguous-generated-peer-daemon]' \
		'tests/test_thermostat_output_groups_backends.py::test_public_output_group_lost_successful_rename_never_replays[daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[programmable-joined-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[programmable-alias-cross-application-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[basic-lighting-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[basic-alias-one-unused-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[graph-only-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[already-present-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_settings_combined_save[disable-still-creates-enable-application-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_reference_collision_refused_before_mutation[daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_stale_snapshot_refused_before_backup[unrelated-graph-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_stale_snapshot_refused_before_backup[pp-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-daemon]' \
		'tests/test_thermostat_remote_references_backends.py::test_public_remote_lost_successful_save_never_replays[PROJECT SAVE-daemon]' \
		'tests/test_cgate_project_documentation_native_addresses_interop.py::test_public_native_report_exact_named_identity_and_physical_references[daemon-thermostat]' \
		'tests/test_cgate_project_documentation_native_addresses_interop.py::test_public_native_report_exact_named_identity_and_physical_references[daemon-wireless]' \
		'tests/test_cgate_project_documentation_st7_light_level_interop.py::test_public_database_document_st7_zero_timers_stored_scenes_and_direct_roles[daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[application-secondary-selector-one-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[trigger-callback-action-valid-in-both-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[action-selected-duplicate-name-exact-identity-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[null-current-retains-stale-action-binding-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[scene-two-rebinding-does-not-leak-first-labels-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selectors_preview_apply_fresh_complete_graph[label-selection-3-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_refusals_precede_database_writes[cache-injection-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_refusals_precede_database_writes[future-parent-action-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_prior_parent_add_visible_later_add_excluded[daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_lost_successful_save_never_replayed[pp-save-daemon]' \
		'tests/test_cgate_edlt_scene_selector_interop.py::test_public_selector_lost_successful_save_never_replayed[project-save-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[action-add-explicit-rebind-sees-new-generation-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[action-add-current-getter-view-new-old-binding-separate-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[canceled-action-add-keeps-bound-generation-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[trigger-add-then-explicit-callback-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[canceled-trigger-add-keeps-current-and-inventory-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[old42-choice-writes-current43-setter-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[old42-existing-choice-current43-existing-labels-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[trigger-callback-creates-missing-retained-action-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[missing-trigger-getter-requested-not-first-free-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[initial-loader-reserves-before-first-dialog-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[all-eight-loader-getters-reserve-before-first-dialog-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[later-initial-getter-keeps-earlier-label-generation-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_ordered_parent_add99_scene_add2_later_add100[daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_preview_apply_fresh_complete_graph[terminal-fallback-zero-not-borrowed-early-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_standalone_owner[action-add-explicit-rebind-sees-new-generation-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_standalone_owner[missing-trigger-getter-requested-not-first-free-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_standalone_owner[terminal-fallback-zero-not-borrowed-early-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_refusal_before_creation[new-choice-stale-bound-generation-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_refusal_before_creation[divergent-action-add-combo-target-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_refusal_before_creation[pending-name-wrong-bound-target-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_known_failure_rolls_back_created_graph[daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_lost_successful_save_never_replayed[pp-save-daemon]' \
		'tests/test_cgate_edlt_scene_inventory_interop.py::test_public_inventory_lost_successful_save_never_replayed[project-save-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[dynamic-text-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[project-font-image-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[text-image-collision-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[decoded-dltp-icon-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[label-and-status-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[static-commit-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[language-current-rows-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_and_lighting_callbacks[pending-refusal-daemon]' \
		'tests/test_cgate_edlt_lighting_images_interop.py::test_public_byte_images_lost_successful_save_is_not_replayed[daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[enable-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[timer-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[shutter-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[multilevel-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[fan-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[room-courtesy-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[all-six-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[fan-four-status-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-select-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-cycle-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-name-before-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-name-timer-before-fan-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[scene-name-timer-before-scene-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_control_histories_one_save_and_preservation[pending-daemon]' \
		'tests/test_cgate_edlt_widget_controls_interop.py::test_public_widget_controls_lost_successful_save_is_not_replayed[daemon]' \
		'tests/test_cgate_edlt_global_images_interop.py::test_public_automatic_global_all_16_masks_preserve_two_divergent_targets[daemon]' \
		'tests/test_cgate_edlt_global_images_interop.py::test_public_global_lost_first_target_save_stops_without_replay[daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[zone-control-readonly-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[source-select-readonly-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[source-control-readonly-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[zone-explicit-callbacks-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[select-hidden-status-allocation-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[control-opaque-fields-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[full-cached-name-cross-family-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_callbacks_one_save_and_preservation[new-select-deferred-globals-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_pending_and_preconnection_refusals[pending-text-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_pending_and_preconnection_refusals[invalid-selector-preconnection-daemon]' \
		'tests/test_cgate_edlt_mra_controls_interop.py::test_public_mra_lost_successful_save_is_not_replayed[daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[timer-readonly-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[timer-callbacks-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[shutter-readonly-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[shutter-callbacks-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[room-courtesy-readonly-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[room-courtesy-callbacks-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[mixed-three-callbacks-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[timer-default-then-callbacks-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[shutter-default-then-callbacks-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_callbacks_one_save_and_preservation[room-courtesy-default-then-callbacks-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_preconnection_refusals[timer-injected-state-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_preconnection_refusals[room-courtesy-injected-state-daemon]' \
		'tests/test_cgate_edlt_dual_key_controls_interop.py::test_public_dual_key_lost_successful_save_is_not_replayed[daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[retained-raw-readonly-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[functional-all-bindings-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-one-grow-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-four-grow-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-same-double-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-shrink-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[standby-already-blank-neighbor-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[ordinary-conversion-then-display-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[scalar-grow-callback-shrink-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[source-setup-explicit-read-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_callbacks_one_save_and_preservation[two-controls-same-global-value-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_preconnection_refusals[caller-state-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_preconnection_refusals[wrong-ordinal-daemon]' \
		'tests/test_cgate_edlt_time_date_controls_interop.py::test_public_time_date_lost_successful_save_is_not_replayed[daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[action-new-retains-old-items-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[action-old-selected-trigger-new-raw-trigger-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[action-cancel-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[trigger-new-explicit-write-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[trigger-cancel-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-zero-address-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-one-address-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-two-address-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-secondary-zero-address-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-no-selected-row-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[lighting-multiple-selected-rows-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-valid-getter-retains-old-labels-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-explicit-setter-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-explicit-refresh-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-cancel-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-noop-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[later-language-cannot-enter-earlier-view-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_preview_apply_fresh[language-and-action-old-binding-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_known_failure_restores_source[action-new-retains-old-items-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_known_failure_restores_source[language-explicit-setter-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[pp-save-action-new-retains-old-items-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[pp-save-language-explicit-setter-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[project-save-action-new-retains-old-items-daemon]' \
		'tests/test_cgate_edlt_scene_controls_language_interop.py::test_public_controls_language_lost_success_never_replayed[project-save-language-explicit-setter-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[ascii64-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[multibyte64-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[split63-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[astral64-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[old63-reserved-new62-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[unicode-blank-clear-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[u001c-is-not-dotnet-blank-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[bom-is-not-dotnet-blank-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[u180e-with-known-nonblank-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[malformed-exact-reuse-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_preview_apply_and_fresh_names[ordered-grid-control-widget-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_pending_scene_name_and_cache_injection_refuse_without_write[pending-name-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_pending_scene_name_and_cache_injection_refuse_without_write[cache-injection-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_lost_successful_save_not_replayed[pp-save-daemon]' \
		'tests/test_cgate_edlt_scene_name_control_interop.py::test_public_scene_name_control_lost_successful_save_not_replayed[project-save-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-master-live-display-and-tail-pc_tsb-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-retained-disabled-flags-pc_tsb-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-slave-live-display-four-pc_tsb-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-master-live-display-and-tail-pc_tsb5-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-retained-disabled-flags-pc_tsb5-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[basic-slave-live-display-four-pc_tsb5-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[programmable-include-exclude-live-pc_tsa-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-reuse-pc_tsa-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-allocate-pc_tsa-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[programmable-include-exclude-live-pc_tsa5-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-reuse-pc_tsa5-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_history[ordered-plant-one-allocate-pc_tsa5-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[changed-loaded-role-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[pending-source-message-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[consumed-source-message-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_refuses_before_backup[invalid-display-before-master-setup-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_lost_successful_save_never_replays[PROJECT SAVE-daemon]' \
		'tests/test_thermostat_quick_zone_controls_backends.py::test_public_full_owner_opaque_level_stale_refuses[daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsa-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsa5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsb-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_chained_saves[pc_tsb5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsa-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsa5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsb-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-pp-save-pc_tsb5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsa-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsa5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsb-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_lost_successful_save[lost-project-save-pc_tsb5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsa-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsa5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsb-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[raw-set-rewritten-pc_tsb5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsa-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsa5-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsb-daemon]' \
		'tests/test_thermostat_temperature_owner_backends.py::test_public_temperature_owner_refuses_before_backup[unsigned-overflow-pc_tsb5-daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_retained_native_prefix_order_filters_and_routes[daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_saved_load_runtime_reannouncement_preserves_order[daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_typed_replace_readdress_copy_delete_recreate[daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_complete_network_replacement_retains_and_appends[daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_project_copy_native_archive_and_graph_isolation[daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_lost_import_success_is_not_replayed_or_rolled_back[daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cgl_invalid_python_document_has_no_prefix_mutation[daemon]' \
		'tests/test_cgl_application_order_backends.py::test_public_cmqttd_cgl_durable_restart_and_explicit_legacy_fallback[recorded-restart]' \
		'tests/test_cgl_application_order_backends.py::test_public_cmqttd_cgl_durable_restart_and_explicit_legacy_fallback[legacy-missing-field]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_lost_301_no_replay_or_inverse_cleanup[daemon]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_lost_project_save_preserves_complete_copy[daemon]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_sibling_conflicts_do_not_mutate[daemon]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_unsaved_close_drops_only_destination[daemon]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_copy_wrong_parent_and_raw_level_refuse[daemon]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_cross_project_copy_preserves_source[daemon]' \
		'tests/test_application_copy_safe_backends.py::test_public_application_oid_copy_to_network_oid[daemon]' \
		'tests/test_application_copy_safe_backends.py::test_public_numeric_application_copy_complete_save_reload_isolation[daemon]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_cmqttd_restart_preserves_address_and_oid' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_lost_success_is_not_replayed[daemon-lost-move]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_lost_success_is_not_replayed[daemon-lost-save]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_move_preserves_full_graph[daemon-numeric]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_move_preserves_full_graph[daemon-oid]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_noop_rename_and_replacement_share_identity[daemon]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-blank-name]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-hex]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-minus]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-name-collision]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-occupied]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-overflow]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-plus]' \
		'tests/test_application_safe_set_backends.py::test_public_application_safe_refusal_is_atomic[daemon-text]' \
		'tests/test_ordinary_level_value_backends.py::test_public_numeric_level_byte_edit_readbacks_save_reload[daemon]' \
		'tests/test_ordinary_level_value_backends.py::test_public_invalid_numeric_level_bytes_refuse_atomically[daemon]' \
		'tests/test_ordinary_level_value_backends.py::test_public_plain_and_copied_null_levels_become_bytes[daemon]' \
		'tests/test_ordinary_level_value_backends.py::test_public_numeric_then_issued_oid_keeps_coherent_aliases[daemon]' \
		'tests/test_ordinary_level_value_backends.py::test_public_selected_project_copy_retained_oid_bytes_are_isolated[daemon]' \
		'tests/test_ordinary_level_value_backends.py::test_public_associated_raw_level_owner_keeps_its_lexemes[daemon]' \
		'tests/test_ordinary_level_value_followon_backends.py::test_public_numeric_level_lost_success_is_not_replayed[daemon-value]' \
		'tests/test_ordinary_level_value_followon_backends.py::test_public_numeric_level_lost_success_is_not_replayed[daemon-save]' \
		'tests/test_ordinary_level_value_followon_backends.py::test_public_numeric_group_and_netvar_levels_survive_cmqttd_restart' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_creation_preserve_and_default_reset[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_replace_backup_reopen_and_recovery_preserve[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_creation_mixed_separator_loss_refuses[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_backup_preserved_separator_loss_stops_before_add[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_predelete_preserve_parent_tail_loss_keeps_source[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_reopen_cdata_loss_refuses_completed_receipt[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_recovery_current_or_backup_space_loss_read_only[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_save_refusal_retains_preserved_graph[daemon]' \
		'tests/test_conversion_xml_preservation_backends.py::test_public_conversion_lost_save_200_retains_graph_without_replay[daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-UIAllocatedZones-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-InternalPlantZones-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-InternalPlantModes-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-MeasuredZones-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-CoolingPlantInstalledZones-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-VentingPlantInstalledZones-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[all-prepared-HeatingPlantInstalledZones-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[empty-heating-callback-chain-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[vent-mode-family-fan-save-tail-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[basic-operation-zone-tail-pc_tsb-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_history[basic-operation-zone-tail-pc_tsb5-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_refuses_before_backup[unsettled-profile-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_refuses_before_backup[pending-queue-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_failed_stage_never_saves_or_inverts[daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_lost_successful_save_never_replays[PP SAVE_TO_SOURCE-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_lost_successful_save_never_replays[PROJECT SAVE-daemon]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_schema_refuses_before_connection[unprepared-schedule]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_schema_refuses_before_connection[unprepared-standby]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_schema_refuses_before_connection[nonboolean]' \
		'tests/test_thermostat_zone_controls_backends.py::test_public_prepared_binding_schema_refuses_before_connection[missing-celsius]' \
		'tests/test_conversion_xml_restart_backends.py::test_public_conversion_completed_journal_daemon_restart_preserves_xml' \
		'tests/test_conversion_xml_restart_backends.py::test_public_conversion_lost_save_daemon_restart_keeps_uncertainty' \
		-q -p no:cacheprovider $(CMQTT_INTEROP_PYTEST_EXTRA)

check-session-differential: build-interop
	$(PY) research/cgate_session_differential.py \
		--mock-bin "$(CGATE_MOCK_BIN)" \
		--output research/runtime/cgate-session-differential-mock.json
	PYTHONPATH=src:research $(PY) research/run_cgate_session_cmqttd_differential.py \
		--cmqttd-bin "$(CMQTTD_BIN)" \
		--output research/runtime/cgate-session-differential-cmqttd.json

check-tagged-session-differential: build-interop
	PYTHONPATH=src:. $(PY) research/cgate_tagged_session_differential.py \
		--mock-bin "$(CGATE_MOCK_BIN)" \
		--cmqttd-bin "$(CMQTTD_BIN)" \
		--output-dir research/runtime

check-dbsetxml-unit-differential: build-interop
	PYTHONPATH=src:. $(PY) research/cgate_dbsetxml_unit_differential.py \
		--mock-bin "$(CGATE_MOCK_BIN)" \
		--cmqttd-bin "$(CMQTTD_BIN)" \
		--output-dir research/runtime

check-dbgetxml-wire-interop: build-interop
	CBUS_CGATE_MOCK_BIN="$(CGATE_MOCK_BIN)" CBUS_CMQTTD_BIN="$(CMQTTD_BIN)" \
		PYTHONPATH=src:. $(PY) -m pytest \
		tests/test_cgate_dbgetxml_framing_interop.py -q -p no:cacheprovider

# Regenerate the source-bound parity receipts after a fingerprinted Rust or
# Python source changes. Every differential is a real re-run against freshly
# built cgate-mock and cmqttd on owned loopback ports; never edit hashes by
# hand. Order matters: the contract inventory hashes the Rust C-Gate sources,
# the physical applicability receipt hashes the inventory, and the register
# validates every receipt. The tagged and DBSETXML differentials fingerprint
# this Makefile and CI, so edit those first. A failed differential stops the
# target and leaves its failed receipt in the working tree for inspection.
# research/fixtures/cgate-session-differential-pre-fix.json is deliberately
# not regenerated: it is the retained red run of a pinned pre-fix binary
# (provenance pre-fix-binary) that tests expect to stay failed.
refresh-parity-receipts: build-interop
	$(PY) research/build_cgate_contract_inventory.py
	$(PY) research/cgate_session_differential.py \
		--mock-bin "$(CGATE_MOCK_BIN)" \
		--output research/fixtures/cgate-session-differential-fixed.json
	PYTHONPATH=src:research $(PY) research/run_cgate_session_cmqttd_differential.py \
		--cmqttd-bin "$(CMQTTD_BIN)" \
		--output research/fixtures/cgate-session-differential-cmqttd.json
	PYTHONPATH=src:. $(PY) research/cgate_tagged_session_differential.py \
		--mock-bin "$(CGATE_MOCK_BIN)" \
		--cmqttd-bin "$(CMQTTD_BIN)" \
		--output-dir research/runtime
	cp research/runtime/cgate-tagged-session-differential-mock.json \
		research/fixtures/cgate-tagged-session-differential-cgate-mock.json
	cp research/runtime/cgate-tagged-session-differential-cmqttd.json \
		research/fixtures/cgate-tagged-session-differential-cmqttd.json
	PYTHONPATH=src:. $(PY) research/cgate_dbsetxml_unit_differential.py \
		--mock-bin "$(CGATE_MOCK_BIN)" \
		--cmqttd-bin "$(CMQTTD_BIN)" \
		--output-dir research/fixtures
	PYTHONPATH=src $(PY) research/cgate_session_physical_applicability.py \
		--output research/fixtures/cgate-session-physical-applicability.json
	PYTHONPATH=src:research $(PY) research/toolkit_help_disposition.py \
		--output research/fixtures/toolkit-help-documentation-disposition.json
	$(PY) research/build_parity_register.py
	$(MAKE) check-parity-register

check-interop: check-session-differential check-tagged-session-differential check-dbsetxml-unit-differential check-dbgetxml-wire-interop
	$(MAKE) check-cgate-interop
	$(MAKE) check-cmqtt-interop

check-wheel-interop:
	test -n "$(WHEEL_INTEROP_OUTPUT)"
	PYTHONPATH= "$(WHEEL_PY)" research/installed_rust_interop.py \
		--mock-bin "$(CGATE_MOCK_BIN)" --cmqttd-bin "$(CMQTTD_BIN)" \
		--output "$(WHEEL_INTEROP_OUTPUT)" --timeout "$(WHEEL_INTEROP_TIMEOUT)" \
		$(if $(strip $(WHEEL_INTEROP_BACKEND)),--backend "$(WHEEL_INTEROP_BACKEND)")

check-wheel:
	@tmp=$$(mktemp -d); trap 'rm -rf "$$tmp"' EXIT; \
	project=$$(pwd -P); source_root="$$project/src"; \
	PYTHONPATH= $(WHEEL_PY) -m pip wheel --no-deps --wheel-dir "$$tmp/dist" .; \
	PYTHONPATH= $(WHEEL_PY) -m venv "$$tmp/venv"; \
	wheel=$$(find "$$tmp/dist" -maxdepth 1 -name 'cbus_toolkit_cli-*.whl' -print -quit); \
	test -n "$$wheel"; \
	PYTHONPATH= "$$tmp/venv/bin/python" -m pip install --force-reinstall "$$wheel[test,research,serial,usb]"; \
	package_path=$$(PYTHONPATH= "$$tmp/venv/bin/python" -c \
		'from pathlib import Path; import cbus_toolkit; print(Path(cbus_toolkit.__file__).resolve())'); \
	case "$$package_path" in "$$source_root"/*) echo "wheel gate imported source tree: $$package_path" >&2; exit 1;; esac; \
	case "$$package_path" in */site-packages/cbus_toolkit/__init__.py) :;; \
		*) echo "wheel gate did not import installed package: $$package_path" >&2; exit 1;; esac; \
	installed_target=$$(dirname "$$(dirname "$$package_path")"); \
	installed_console="$$tmp/venv/bin/cbus-toolkit"; test -x "$$installed_console"; \
	cd "$$tmp"; CBUS_OFFLINE_INSTALLED_TARGET="$$installed_target" \
		CBUS_OFFLINE_INSTALLED_CONSOLE="$$installed_console" \
		PYTHONPATH="$$project:$$project/tests" "$$tmp/venv/bin/python" -m pytest \
		"$$project/tests" -q -p no:cacheprovider $(PYTEST_EXTRA)

compile:
	$(PY) -m compileall -q src/cbus_toolkit

.PHONY: check check-offline check-native check-hardware build-interop \
	check-thermostat-temperature-owner \
	check-session-differential \
	check-tagged-session-differential \
	check-dbsetxml-unit-differential \
	check-cgate-interop check-cmqtt-interop check-interop check-wheel check-wheel-interop \
	check-parity-register refresh-parity-receipts coverage require-complete compile
