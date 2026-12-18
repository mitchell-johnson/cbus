"""Thermostat settings editor against an owned isolated C-Gate.

Covers THERMOSTATA (PC_TSA) and THERMOSTATB (PC_TSB) units including their
family-specific parameters.  Requires CBUS_CGATE_JAVA, CBUS_LOCAL_CGATE_VENDOR
and CBUS_UNITSPEC_DIR.
"""
import json
import os
from pathlib import Path
import socket
import unittest
from unittest.mock import patch
from uuid import uuid4

from cbus_toolkit.cgate import CGateClient
from cbus_toolkit.native import NativeDatabase, NativeProjects
from cbus_toolkit.programming import Programmer, xml_text
from cbus_toolkit.thermostat_settings import NativeThermostatSettings
from cbus_toolkit.thermostat_templates import ThermostatTemplateError
from cbus_toolkit.unitspec import UnitSpecStore

SPEC_DIR = os.environ.get('CBUS_UNITSPEC_DIR')
COMMON = {'InstalledZones': 31, 'ControlledZones': 31, 'HeatingPlantInstalledZones': 3,
          'CoolingPlantInstalledZones': 0, 'MeasuredZones': 1, 'UIAllocatedZones': 5,
          'HeatingPlantType': 1, 'CoolingPlantType': 9, 'HeatingPlantStages': 2, 'CoolingPlantStages': 3,
          'PlantCycleTime': 20, 'CoolingPlantFanOnDelay': 12, 'KeyBacklightIdleBrightness': 255,
          'BacklightDimTime': 0, 'HeatCoolIntegralFactor': 150, 'TemperatureOffset': 254}
FAMILY = {'PC_TSA': ({'TimeUnits': 1, 'SendInterval': 6, 'EvapProgramEnabled': 1, 'NonEvapProgramEnabled': 1,
                      'ScheduleControlledZones': 3, 'RemoteScheduleOnGroup': 32,
                      'RemoteScheduleOffGroup': 33, 'RemoteScheduleOverrideGroup': 34}, '5070THP,BK'),
          'PC_TSB': ({'TimerEnable': 0}, '5070THB,BK')}
UNRELATED = {'SetbackLevel': '3', 'BeepEnable': '0'}


@unittest.skipUnless(os.environ.get('CBUS_CGATE_JAVA') and os.environ.get('CBUS_LOCAL_CGATE_VENDOR')
                     and SPEC_DIR, 'Select Java11/vendor/unit specifications for native thermostat settings')
class NativeThermostatSettingsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        from research.local_cgate import LocalCGate
        cls.service = LocalCGate(os.environ['CBUS_LOCAL_CGATE_VENDOR'])
        cls.sentinel = socket.socket()
        cls.addClassCleanup(cls.sentinel.close)
        cls.addClassCleanup(cls.finish)
        cls.addClassCleanup(cls.service.close)
        cls.sentinel.bind(('127.0.0.1', 0))
        cls.sentinel.listen(1)
        cls.sentinel.settimeout(0.05)
        (cls.service.work / 'config/access.txt').write_text('interface 127.0.0.1 Clipsal\n')
        cls.evidence = {}
        cls.service.start()
        cls.evidence = {'format': 'native-thermostat-settings-integration-v1',
                        'service': cls.service.report, 'cases': [], 'physical_devices_accessed': False}

    @classmethod
    def finish(cls):
        try:
            connection, peer = cls.sentinel.accept()
        except socket.timeout:
            cls.evidence['cni_connections'] = []
        else:
            connection.close()
            raise AssertionError('Closed settings workflow connected to its CNI sentinel: ' + repr(peer))
        destination = os.environ.get('CBUS_THERMOSTAT_SETTINGS_EVIDENCE')
        if destination:
            with Path(destination).open('x', encoding='utf-8') as stream:
                json.dump(cls.evidence, stream, indent=2, default=str)
                stream.write('\n')

    def setUp(self):
        self.client = CGateClient('127.0.0.1', self.service.port, timeout=30)
        self.addCleanup(self.client.close)
        self.client.connect()
        self.projects, self.database = NativeProjects(self.client), NativeDatabase(self.client)
        self.project = 'T' + uuid4().hex[:7].upper()
        self.projects.operation('new', self.project)
        self.network = '//' + self.project + '/254'
        self.database.create_network(self.project, 254, 'OwnedOffline', 'Cni',
                                     '127.0.0.1:' + str(self.sentinel.getsockname()[1]))
        self.store = UnitSpecStore(SPEC_DIR)

    def values(self, path):
        with Programmer(self.client).load(self.network, '/db' + path) as session:
            return session.values()

    def unit(self, address, unit_type):
        path = self.network + '/p/' + str(address)
        self.database.create_unit(self.network, address, 'T' + str(address), unit_type, '5.4.01',
                                  catalog_number=FAMILY[unit_type][1])
        with Programmer(self.client).load(self.network, '/db' + path) as session:
            for name, value in UNRELATED.items():
                session.set(name, value)
            session.save_to_source()
        return path

    def test_family_settings_roundtrip_and_preserve_unrelated_values(self):
        paths = {unit_type: self.unit(20 + index, unit_type) for index, unit_type in enumerate(FAMILY)}
        for action in ('save', 'close', 'load'):
            self.projects.operation(action, self.project)
        for unit_type, path in paths.items():
            edits = dict(COMMON, **FAMILY[unit_type][0])
            before = self.values(path)
            manager = NativeThermostatSettings(self.client, self.store)
            plan = manager.plan(path, {n: str(v) for n, v in edits.items()}, exclusive_project=True)
            result = manager.apply(plan, backup_project='B' + uuid4().hex[:7].upper())
            self.assertEqual(result['state'], 'verified_saved', result)
            self.projects.operation('use', self.project)
            after = self.values(path)
            self.assertEqual({n: int(after[n], 0) for n in edits}, edits)
            expected = plan.settings.expected
            self.assertEqual({n: int(after[n], 0) for n in expected}, expected)
            self.assertEqual({n: v for n, v in after.items() if n not in expected},
                             {n: v for n, v in before.items() if n not in expected})
            again = NativeThermostatSettings(self.client, self.store)
            self.assertEqual(again.apply(again.plan(path, edits, exclusive_project=True))['state'],
                             'already_applied')
            self.evidence['cases'].append({'unit_type': unit_type, 'edits': edits,
                                           'dependent': plan.as_dict()['dependent_form_save_changes'],
                                           'state': result['state']})

    def test_untouched_fields_normalize_once_per_save_for_all_four_unit_types(self):
        # Expectations are literal translations of the pinned load/save blocks,
        # including the one-save heating-before-cooling fan read ordering.
        seed = {'InternalPlantModes': 20, 'VentPlantType': 0, 'ControlledZones': 1, 'InstalledZones': 1,
                'InternalPlantType': 2, 'DamperModulationEnable': 1,
                'HeatingPlantFanSpeeds': 0, 'CoolingPlantFanSpeeds': 0,
                'HeatingPlantFanSpeedControlEnable': 0, 'CoolingPlantFanSpeedControlEnable': 0,
                'HeatingPlantFanDefaultSpeed': 1, 'CoolingPlantFanDefaultSpeed': 1,
                'HeatingPlantFanOnDelay': 15, 'CoolingPlantFanOffDelay': 21,
                'DisplayBacklightIdleBrightness': 1, 'DisplayBacklightActiveBrightness': 128,
                'KeyBacklightIdleBrightness': 254, 'KeyBacklightActiveBrightness': 0,
                'BeepEnable': 3, 'VariableFanCoilEnable': 3, 'TemperatureUnits': 3,
                'EnableHVACRelayDrive': 1}
        first = {'CoolingPlantFanSpeeds': 1, 'HeatingPlantFanOnDelay': 12, 'CoolingPlantFanOffDelay': 24,
                 'DisplayBacklightIdleBrightness': 2, 'DisplayBacklightActiveBrightness': 127,
                 'KeyBacklightIdleBrightness': 255, 'BeepEnable': 1, 'VariableFanCoilEnable': 1,
                 'TemperatureUnits': 0, 'EnableHVACRelayDrive': 0, 'DamperModulationEnable': 2,
                 'RemoteSetbackControlSource': 0, 'RemoteSetbackOnGroup': 30, 'RemoteSetbackOffGroup': 31}
        for index, unit_type in enumerate(('PC_TSA', 'PC_TSA5', 'PC_TSB', 'PC_TSB5')):
            family_type = unit_type.removesuffix('5')
            path = self.network + '/p/' + str(50 + index)
            self.database.create_unit(self.network, 50 + index, 'Normalize' + str(index), unit_type, '5.4.01',
                                      catalog_number=FAMILY[family_type][1])
            programmable = family_type == 'PC_TSA'
            family_seed = ({'TimeUnits': 3, 'SendInterval': 7, 'EvapProgramEnabled': 3,
                            'NonEvapProgramEnabled': 3, 'RemoteScheduleOnGroup': 12,
                            'RemoteScheduleOffGroup': 13, 'RemoteScheduleOverrideGroup': 14}
                           if programmable else {'TimerEnable': 3})
            remote_expected = ({'RemoteSetbackControlSource': 0, 'RemoteSetbackOnGroup': 30,
                                'RemoteSetbackOffGroup': 31, 'EvapProgramEnabled': 0,
                                'NonEvapProgramEnabled': 1, 'RemoteScheduleEnable': 1,
                                'RemoteScheduleOnGroup': 12, 'RemoteScheduleOffGroup': 13,
                                'RemoteScheduleOverrideGroup': 14}
                               if programmable else
                               {'RemoteSetbackControlSource': 0, 'RemoteSetbackOnGroup': 30,
                                'RemoteSetbackOffGroup': 31})
            family_first = ({'TimeUnits': 0, 'SendInterval': 2, 'EvapProgramEnabled': 0,
                             'NonEvapProgramEnabled': 1, 'RemoteScheduleEnable': 1,
                             'RemoteScheduleOnGroup': 12, 'RemoteScheduleOffGroup': 13,
                             'RemoteScheduleOverrideGroup': 14} if programmable else {'TimerEnable': 1})
            with Programmer(self.client).load(self.network, '/db' + path) as session:
                for name, value in (seed | family_seed).items():
                    session.set(name, str(value))
                session.save_to_source()
            for action in ('save', 'close', 'load'):
                self.projects.operation(action, self.project)
            before = self.values(path)
            edits = {'PlantCycleTime': int(before['PlantCycleTime'], 0)}
            expected = first | family_first | edits
            manager = NativeThermostatSettings(self.client, self.store)
            plan = manager.plan(path, edits, exclusive_project=True)
            self.assertEqual(plan.settings.expected, expected)
            result = manager.apply(plan)
            self.assertEqual(result['state'], 'verified_saved')
            after = self.values(path)
            self.assertEqual({n: int(after[n], 0) for n in expected}, expected)
            self.assertEqual(int(after['HeatingPlantFanSpeeds'], 0), 0)
            self.assertEqual({n: v for n, v in after.items() if n not in expected},
                             {n: v for n, v in before.items() if n not in expected})
            # Original first save reads cooling's loaded zero while saving
            # heating, then lifts cooling to one. A second form load/save
            # copies that one to heating; never converge by extra hidden saves.
            second = manager.plan(path, edits, exclusive_project=True)
            self.assertEqual(second.settings.expected, remote_expected | edits | {'HeatingPlantFanSpeeds': 1})
            self.assertEqual(manager.apply(second)['state'], 'verified_saved')
            third = manager.plan(path, edits, exclusive_project=True)
            self.assertEqual(manager.apply(third)['state'], 'already_applied')
            self.evidence['cases'].append({'unit_type': unit_type, 'seed': seed | family_seed,
                                           'first_expected': expected, 'first_state': result['state'],
                                           'second_expected': second.settings.expected,
                                           'third_state': 'already_applied',
                                           'unrelated_parameters_preserved': True})

    def test_invalid_family_and_form_save_refusals_do_not_write(self):
        a, b = self.unit(30, 'PC_TSA'), self.unit(31, 'PC_TSB')
        for action in ('save', 'close', 'load'):
            self.projects.operation(action, self.project)
        before = xml_text(self.database.get('//' + self.project, xml=True))
        refusals = []
        for path, edits in ((a, {'InstalledZones': '32'}), (a, {'TimerEnable': '1'}), (b, {'SendInterval': '1'}),
                            (a, {'HeatingPlantFanOnDelay': '13'}), (a, {'EvapProgramEnabled': '2'}),
                            (b, {'CoolStage1Output': '4'})):
            manager = NativeThermostatSettings(self.client, self.store)
            with self.assertRaises(Exception) as caught:
                manager.plan(path, edits, exclusive_project=True)
            self.assertIsInstance(caught.exception.cause, ThermostatTemplateError)
            refusals.append({'path': path, 'edits': edits, 'error': str(caught.exception.cause)})
        self.assertEqual(xml_text(self.database.get('//' + self.project, xml=True)), before)
        self.evidence['refusals'] = refusals

    def test_disabled_remote_defaults_through_cli_for_all_four_aliases(self):
        from cbus_toolkit.cli import build_parser
        from cbus_toolkit.thermostat_templates_cli import run
        self.database.add(self.network, 'application', 203, 'Existing Enable')
        self.database.add(self.network + '/203', 'group', 32, 'Preserve existing remote group')
        group_before = xml_text(self.database.get(self.network + '/203', xml=True))
        cases = []
        for index, unit_type in enumerate(('PC_TSA', 'PC_TSA5', 'PC_TSB', 'PC_TSB5')):
            path = self.network + '/p/' + str(170 + index)
            self.database.create_unit(self.network, 170 + index, 'RemoteDefaults' + str(index), unit_type,
                                      '5.4.01', catalog_number=FAMILY[unit_type.removesuffix('5')][1])
            programmable = unit_type.startswith('PC_TSA')
            seed = {'RemoteSetbackControlSource': 0, 'RemoteSetbackOnGroup': 200, 'RemoteSetbackOffGroup': 201}
            literal = {'RemoteSetbackOnGroup': 30, 'RemoteSetbackOffGroup': 31}
            if programmable:
                seed.update(EvapProgramEnabled=2, NonEvapProgramEnabled=0, RemoteScheduleEnable=255,
                            RemoteScheduleOnGroup=202, RemoteScheduleOffGroup=203, RemoteScheduleOverrideGroup=204)
                literal.update(EvapProgramEnabled=0, RemoteScheduleEnable=0, RemoteScheduleOnGroup=32,
                               RemoteScheduleOffGroup=33, RemoteScheduleOverrideGroup=34)
            with Programmer(self.client).load(self.network, '/db' + path) as session:
                for name, value in seed.items():
                    session.set(name, str(value))
                session.save_to_source()
            for action in ('save', 'close', 'load'):
                self.projects.operation(action, self.project)
            before = self.values(path)
            unit_before = xml_text(self.database.get(path, xml=True))
            documents = []
            for action in ('preview', 'apply'):
                arguments = ['thermostat', 'settings', action, path, '--set', 'PlantCycleTime=' + before['PlantCycleTime'],
                             '--host', '127.0.0.1', '--port', str(self.service.port), '--spec-dir', SPEC_DIR,
                             '--exclusive-project']
                if action == 'apply':
                    arguments += ['--backup-project', 'B' + uuid4().hex[:7].upper()]
                args = build_parser().parse_args(arguments)
                document, status = run(args, CGateClient)
                self.assertEqual(status, 0)
                documents.append(document)
                if action == 'preview':
                    self.assertEqual(xml_text(self.database.get(path, xml=True)), unit_before)
            preview, result = documents
            self.assertEqual(result['state'], 'verified_saved')
            self.assertTrue(result['unit_record_preserved'])
            self.assertTrue(preview['disabled_remote_defaults']['enabled_reference_resolution_replayed'])
            after = self.values(path)
            self.assertEqual({n: int(after[n], 0) for n in literal}, literal)
            expected = preview['expected']
            self.assertEqual({n: v for n, v in after.items() if n not in expected},
                             {n: v for n, v in before.items() if n not in expected})
            self.assertEqual(xml_text(self.database.get(self.network + '/203', xml=True)), group_before)
            manager = NativeThermostatSettings(self.client, self.store)
            again = manager.plan(path, {'PlantCycleTime': before['PlantCycleTime']}, exclusive_project=True)
            self.assertEqual(manager.apply(again)['state'], 'already_applied')
            cases.append({'unit_type': unit_type, 'seed': seed, 'literal_expected': literal,
                          'preview_did_not_write': True, 'unrelated_parameters_and_group_preserved': True,
                          'unit_record_preserved': True, 'state': result['state'], 'second_save': 'already_applied'})
        self.evidence['disabled_remote_cases'] = cases

    def test_invalid_remote_source_is_refused_without_writes(self):
        path = self.unit(180, 'PC_TSA')
        with Programmer(self.client).load(self.network, '/db' + path) as session:
            session.set('RemoteSetbackControlSource', '3')
            session.save_to_source()
        for action in ('save', 'close', 'load'):
            self.projects.operation(action, self.project)
        before = xml_text(self.database.get('//' + self.project, xml=True))
        manager = NativeThermostatSettings(self.client, self.store)
        with self.assertRaises(Exception) as caught:
            manager.plan(path, {'PlantCycleTime': 15}, exclusive_project=True)
        self.assertIsInstance(caught.exception.cause, ThermostatTemplateError)
        self.assertIn('RemoteSetbackControlSource', str(caught.exception.cause))
        self.assertEqual(xml_text(self.database.get('//' + self.project, xml=True)), before)
        self.evidence['invalid_remote_source_refused'] = {'source': 3, 'project_unchanged': True}

    def test_temperature_preferences_and_controlled_mask_save_through_public_cli(self):
        from cbus_toolkit.cli import build_parser
        from cbus_toolkit.thermostat_templates_cli import run
        fields = ('MaximumSetTemperature', 'MinimumSetTemperature', 'GuardUpperTemperature',
                  'GuardMaximumUpperTemperature', 'GuardMinimumUpperTemperature', 'GuardLowerTemperature',
                  'GuardMaximumLowerTemperature', 'GuardMinimumLowerTemperature', 'SetbackLevel',
                  'EvapStartProportionalTemperature', 'EvapStopProportionalTemperature',
                  'TemperatureOffset', 'TemperatureSendDifferential', 'EvapComfortStartTemp',
                  'EvapComfortStepSize')
        self.evidence['temperature_cases'] = []
        for index, unit_type in enumerate(('PC_TSA', 'PC_TSA5', 'PC_TSB', 'PC_TSB5')):
            for offset, preference in enumerate(('celsius', 'fahrenheit')):
                address = 100 + index * 2 + offset
                path = self.network + '/p/' + str(address)
                self.database.create_unit(self.network, address, 'Temperature' + str(address), unit_type, '5.4.01',
                                          catalog_number=FAMILY[unit_type.removesuffix('5')][1])
                # Original fixture-derived one-save values for raw3: simple
                # setpoint limits stay3; quarter conversions become4C/2F;
                # measurement offsets use their distinct helper:4C/5F.
                seed = dict.fromkeys(fields, 3) | {'ControlledZones': 1, 'InstalledZones': 21,
                                                  'TemperatureUnits': offset ^ 1}
                with Programmer(self.client).load(self.network, '/db' + path) as session:
                    for name, value in seed.items():
                        session.set(name, str(value))
                    session.save_to_source()
                for action in ('save', 'close', 'load'):
                    self.projects.operation(action, self.project)
                before = self.values(path)
                argv = ['thermostat', 'settings', 'preview', path, '--host', '127.0.0.1',
                        '--port', str(self.service.port), '--spec-dir', SPEC_DIR, '--exclusive-project',
                        '--set', 'PlantCycleTime=' + before['PlantCycleTime'],
                        '--temperature-preference', preference]
                preview, status = run(build_parser().parse_args(argv), CGateClient)
                self.assertEqual(status, 0)
                expected_temperature = dict.fromkeys(fields, 4 if preference == 'celsius' else 2)
                expected_temperature.update(MaximumSetTemperature=3, MinimumSetTemperature=3)
                if preference == 'fahrenheit':
                    expected_temperature.update(TemperatureOffset=5, TemperatureSendDifferential=5)
                # Preview owns only changed temperature writes. The two simple
                # limits are untouched and checked by preservation below.
                for name, expected in expected_temperature.items():
                    self.assertEqual(preview['expected'].get(name, int(before[name], 0)), expected)
                self.assertEqual(preview['expected']['ControlledZones'], 21)
                self.assertEqual(self.values(path), before)
                argv[2] = 'apply'
                result, status = run(build_parser().parse_args(argv), CGateClient)
                self.assertEqual(status, 0)
                self.assertEqual(result['state'], 'verified_saved')
                after = self.values(path)
                self.assertEqual({n: int(after[n], 0) for n in fields}, expected_temperature)
                self.assertEqual(int(after['ControlledZones'], 0), 21)
                expected = result['plan']['expected']
                self.assertEqual({n: v for n, v in after.items() if n not in expected},
                                 {n: v for n, v in before.items() if n not in expected})
                self.assertTrue(result['unit_record_preserved'])
                self.evidence['temperature_cases'].append({
                    'unit_type': unit_type, 'preference': preference, 'seed': seed,
                    'temperature_expected': expected_temperature, 'controlled_zones_expected': 21,
                    'preview_did_not_write': True, 'state': result['state'],
                    'unit_record_preserved': result['unit_record_preserved']})

    def test_hidden_stored_parameter_change_after_reload_fails_verification(self):
        path = self.unit(90, 'PC_TSA')
        for action in ('save', 'close', 'load'):
            self.projects.operation(action, self.project)
        manager = NativeThermostatSettings(self.client, self.store)
        before = self.values(path)
        plan = manager.plan(path, {'PlantCycleTime': (int(before['PlantCycleTime'], 0) + 1) % 256},
                            exclusive_project=True)
        original_read = manager._read

        def read_with_hidden_change(*args):
            text, identity, values = original_read(*args)
            if manager.last_evidence.get('target_save_confirmed'):
                text = text.replace('</Unit>', '<PP Name="UnreportedParameter" Value="1"/></Unit>')
            return text, identity, values

        # Inject only into returned native XML after a real save/reload: PP GET
        # cannot report this opaque stored field, but preservation must catch it.
        with patch.object(manager, '_read', side_effect=read_with_hidden_change):
            with self.assertRaises(Exception) as caught:
                manager.apply(plan)
        self.assertIsInstance(caught.exception.cause, ThermostatTemplateError)
        self.assertFalse(manager.last_evidence['unit_record_preserved'])
        self.assertTrue(manager.last_evidence['pp_save_confirmed'])
        self.assertTrue(manager.last_evidence['target_save_confirmed'])
        self.assertFalse(manager.last_evidence['persistence_verified'])
        self.evidence['raw_record_fault_injection'] = {
            'native_save_and_reload_completed': True, 'injected_only_into_readback': True,
            'hidden_pp_change_rejected': True, 'persistence_verified': False}


if __name__ == '__main__':
    unittest.main()
