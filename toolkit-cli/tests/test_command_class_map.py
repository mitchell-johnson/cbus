"""Decompile-derived command-class mapping and deterministic workflow allocation."""
from __future__ import annotations

from collections import Counter
import copy
import json
import os
from pathlib import Path
import unittest

from research import map_command_classes as command_map
from research import workflow_allocation as allocation


ROOT = Path(__file__).resolve().parents[1]


def raw_recipe() -> dict:
    return allocation.load_json(allocation.RECIPE_PATH)


def committed_inputs() -> tuple[dict, dict, dict, dict, dict]:
    return (
        allocation.load_json(allocation.SURFACE_PATH),
        allocation.load_json(allocation.EXECUTABLE_SURFACE_PATH),
        allocation.load_json(allocation.DIALOG_MAP_PATH),
        command_map.load_committed(),
        allocation.load_json(ROOT / "src/cbus_toolkit/capabilities.json"),
    )


class CommandClassMapTests(unittest.TestCase):
    def test_committed_command_class_map_is_source_bound_and_complete(self):
        document = command_map.load_committed()
        self.assertEqual(document["format"], "cbus-toolkit-command-class-map-v1")
        self.assertEqual(document["schema_version"], 1)
        self.assertEqual(document["counts"], {
            "command_classes": 131,
            "with_vmt_symbol": 130,
            "with_direct_callers": 131,
            "with_direct_dialog_callers": 40,
            "with_reachable_dialogs": 101,
            "without_static_dialog_path": 30,
            "dialogs": 383,
            "executable_form_resources": 412,
        })
        self.assertEqual(len(document["command_classes"]), 131)
        self.assertEqual(len(document["dialogs"]), 383)
        classes = {row["class"]: row for row in document["command_classes"]}
        self.assertTrue(all(row["direct_caller_classes"] for row in classes.values()))
        self.assertTrue(all("direct_dialog_classes" in row for row in classes.values()))
        self.assertEqual(
            {row["class"] for row in document["command_classes"]
             if row.get("dialog_path_reason")},
            {row["class"] for row in document["command_classes"]
             if not row["reachable_dialog_classes"]},
        )
        self.assertEqual(
            classes["CIS_TcgcRampGroup"]["direct_caller_classes"],
            ["CIS_TCBusBytecraftDimmerUnit"],
        )
        self.assertIn("CIS_TfrmImportCGL",[
            row for row in classes["CIS_TcgcCGLImport"]["direct_dialog_classes"]
        ])
        self.assertIn("CIS_TfrmProjectTreeView", classes["CIS_TcgcDBSetXML"]["direct_dialog_classes"])
        dialogs = {row["form_class"]: row for row in document["dialogs"]}
        self.assertEqual(dialogs["CIS_tfrmBarcode"]["root_class"], "TfrmBarcode")
        self.assertEqual(dialogs["CIS_tfrmBarcode"]["resource_names"], ["TFRMBARCODE"])
        self.assertEqual(
            set(dialogs["CIS_tfrmBarcode"]["reachable_command_classes"]),
            {row["class"] for row in document["command_classes"]
             if "CIS_tfrmBarcode" in row["reachable_dialog_classes"]},
        )

    def test_tampered_mapping_is_rejected(self):
        document = command_map.load_committed()
        cases = []
        changed = copy.deepcopy(document)
        changed["inputs"]["toolkit_executable"]["sha256"] = "0" * 64
        cases.append((changed, "input changed"))
        changed = copy.deepcopy(document)
        changed["command_classes"].pop()
        cases.append((changed, "exactly 131"))
        changed = copy.deepcopy(document)
        changed["command_classes"][0], changed["command_classes"][1] = (
            changed["command_classes"][1], changed["command_classes"][0]
        )
        cases.append((changed, "unique and sorted"))
        changed = copy.deepcopy(document)
        no_path = next(row for row in changed["command_classes"]
                       if row.get("dialog_path_reason"))
        no_path["dialog_path_reason"] = "invented"
        cases.append((changed, "explicit dialog-path reason"))
        changed = copy.deepcopy(document)
        dialog = next(row for row in changed["dialogs"])
        dialog["direct_command_classes"].append("CIS_TcgcInvented")
        cases.append((changed, "unknown direct command class"))
        changed = copy.deepcopy(document)
        row = next(row for row in changed["command_classes"]
                   if row["direct_dialog_classes"])
        row["reachable_dialog_classes"] = []
        row["dialog_path_reason"] = "no_static_dialog_path"
        cases.append((changed, "direct dialogs are not reachable"))
        for changed, message in cases:
            with self.subTest(message=message), self.assertRaisesRegex(ValueError, message):
                command_map.validate_document(changed)

    @unittest.skipUnless(
        os.environ.get("CBUS_TOOLKIT_EXE"),
        "Set CBUS_TOOLKIT_EXE to regenerate from the original executable and MAP",
    )
    def test_regeneration_from_original_inputs_matches_committed_map(self):
        exe = Path(os.environ["CBUS_TOOLKIT_EXE"])
        rebuilt = command_map.build_document(exe, exe.with_suffix(".map"))
        self.assertEqual(
            command_map.render(command_map.validate_document(rebuilt)),
            command_map.OUTPUT_PATH.read_text(encoding="utf-8"),
        )


class WorkflowAllocationTests(unittest.TestCase):
    def test_recipe_allocates_every_workflow_and_command_class(self):
        surface, executable, dialog_map, command_map_doc, ledger = committed_inputs()
        recipe = raw_recipe()
        validated = allocation.validate_recipe(recipe, surface, ledger)
        forms, commands = allocation.allocate(
            surface, executable, dialog_map, command_map_doc, validated
        )
        self.assertEqual(len(forms), 383)
        self.assertEqual(sum(len(v) for v in forms.values()), 394)
        self.assertEqual(set(commands), {row["class"] for row in command_map_doc["command_classes"]})
        self.assertEqual(sum(len(v) for v in commands.values()), 352)
        resources = allocation.resource_workflows(executable, command_map_doc, validated)
        self.assertEqual(len(resources), 29)
        self.assertEqual(sum(len(v) for v in resources.values()), 29)
        expected = {f"workflow:{row['id']}" for row in surface["workflow_families"]} | {
            "workflow:cgate-command-service"
        }
        covered = set().union(*forms.values(), *commands.values())
        self.assertEqual(covered, expected)
        self.assertNotIn("workflow:unallocated-umbrella", covered)
        self.assertEqual(len(forms["CIS_tfrmBarcode"]), 1)
        self.assertEqual(forms["CIS_tfrmBarcode"], {"workflow:barcode"})
        self.assertEqual(len(forms["CIS_TfrmApplicationLogNode"]), 1)
        self.assertEqual(forms["CIS_TfrmApplicationLogNode"], {"workflow:application_log"})
        self.assertEqual(forms["CIS_TfrmOutputLogic"], {"workflow:output_logic"})
        self.assertEqual(forms["CIS_TfrmBlockTimer"], {"workflow:timers"})
        self.assertEqual(commands["CIS_TcgcGetDCPVersion"], {
            "workflow:cgate-command-service", "workflow:device_configuration",
            "workflow:firmware",
        })
        self.assertIn("workflow:protocol_reference", commands["CIS_TcgcEvent"])

    def test_derived_obligations_have_complete_validator_fields(self):
        surface, executable, dialog_map, command_map_doc, ledger = committed_inputs()
        obligations = allocation.derived_obligations(
            surface, executable, dialog_map, command_map_doc, raw_recipe(), ledger=ledger
        )
        self.assertEqual(len(obligations), 775)
        self.assertEqual(
            Counter(row["kind"] for row in obligations),
            {"toolkit_dialog": 423, "toolkit_command": 352},
        )
        self.assertEqual(len({row["id"] for row in obligations}), 775)
        dimensions = {
            "nominal", "error", "invalid_input", "profile_variation",
            "original_differential", "physical", "persistence_recovery",
        }
        workflows = {f"workflow:{row['id']}" for row in surface["workflow_families"]} | {
            "workflow:cgate-command-service"
        }
        for row in obligations:
            with self.subTest(row["id"]):
                self.assertIn(row["workflow_id"], workflows)
                self.assertEqual(row["ledger_id"], "toolkit-differential-acceptance")
                self.assertEqual(row["implementation_status"], "pending")
                self.assertEqual(row["definition_status"], "provisional")
                self.assertEqual(row["applicability_status"], "unresolved")
                self.assertEqual(set(row["acceptance"]), dimensions)
                self.assertEqual(set(row["acceptance"].values()), {"unassessed"})
                self.assertFalse(row["evidence_ids"])
                self.assertTrue(row["source_refs"])
                self.assertTrue(row["outcome"])
                self.assertTrue(row["work_item_ids"])

    def test_recipe_rejects_unknown_workflows_bad_patterns_and_placeholder_targets(self):
        surface, _, _, _, ledger = committed_inputs()
        for mutate, expected in (
            (
                lambda r: r["form_workflow_rules"][0].update(workflow_id="workflow:invented"),
                "unknown workflow",
            ),
            (
                lambda r: r["form_workflow_rules"][0].update(pattern="["),
                "invalid pattern",
            ),
            (
                lambda r: r["excluded_workflows"].remove("workflow:unallocated-umbrella"),
                "exclude the placeholder umbrella",
            ),
            (
                lambda r: r["caller_class_workflow_rules"][0].update(workflow_id="workflow:invented"),
                "unknown workflow",
            ),
            (
                lambda r: r["always_command_workflows"].append("workflow:unallocated-umbrella"),
                "always-command workflow",
            ),
        ):
            recipe = raw_recipe()
            mutate(recipe)
            with self.subTest(expected=expected), self.assertRaisesRegex(ValueError, expected):
                allocation.validate_recipe(recipe, surface, ledger)

    def test_derived_obligations_leave_census_blockers_and_compute_no_acceptance(self):
        register = json.loads(
            (ROOT / "src/cbus_toolkit/parity-obligations.json").read_text(encoding="utf-8")
        )
        self.assertEqual(len(register["obligations"]), 1265)
        derived = [row for row in register["obligations"]
                   if row.get("kind") in {"toolkit_dialog", "toolkit_command"}]
        self.assertEqual(len(derived), 775)
        self.assertFalse(register["census_complete"])
        self.assertEqual(register["denominator_version"], "provisional-2026-12-18.2")
        self.assertEqual(
            sum(item["disposition"] != "provisional_obligation"
                and item["disposition"] != "pending_analysis"
                for item in register["scope_items"]),
            13304,
        )
        self.assertEqual(
            sum(item["resolved"] for item in register["source_inventory"]), 8
        )
        self.assertIn("workflow_allocation_recipe", register["source_digests"])
        self.assertIn("toolkit_command_class_map", register["source_digests"])


if __name__ == "__main__":
    unittest.main()
