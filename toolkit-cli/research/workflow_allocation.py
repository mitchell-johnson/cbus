#!/usr/bin/env python3
"""Deterministic allocation of decompile-derived dialog/class obligations.

The pinned decompile mapping in ``docs/toolkit-command-class-map.json`` binds
the 131 ``CIS_Tcgc*`` command classes to the executable form classes in
Toolkit 1.18.0.2754 and their static direct callers.  This module applies the
reviewed rules in ``research/workflow-allocation-recipe.json`` to allocate one
derived obligation per mapped form/workflow and command-class/workflow pair.
Rules are triage for scope completeness only: they do not claim that any
dialog or command path is accepted.
"""
from __future__ import annotations

from collections import defaultdict
import json
from pathlib import Path
import re
from typing import Any


ROOT = Path(__file__).resolve().parents[1]
RECIPE_PATH = ROOT / "research" / "workflow-allocation-recipe.json"
SURFACE_PATH = ROOT / "docs" / "toolkit-surface.json"
EXECUTABLE_SURFACE_PATH = ROOT / "docs" / "toolkit-executable-surface.json"
DIALOG_MAP_PATH = ROOT / "docs" / "toolkit-dialog-map.json"
COMMAND_MAP_PATH = ROOT / "docs" / "toolkit-command-class-map.json"

ORACLE_WORKFLOWS = ("workflow:cgate-command-service", "workflow:unallocated-umbrella")
DERIVED_KINDS = ("toolkit_dialog", "toolkit_command")


def load_json(path: Path) -> dict:
    with path.open(encoding="utf-8") as handle:
        value = json.load(handle)
    if not isinstance(value, dict):
        raise ValueError(f"{path} must contain an object")
    return value


def _compile_rules(rows: Any, field: str, allowed_workflows: set[str]) -> list[dict]:
    if not isinstance(rows, list):
        raise ValueError(f"recipe {field} must be a list")
    compiled = []
    for index, row in enumerate(rows):
        if not isinstance(row, dict) or set(row) != {"id", "workflow_id", "pattern", "basis"}:
            raise ValueError(f"recipe {field}[{index}] requires id, workflow_id, pattern and basis")
        workflow_id = row["workflow_id"]
        if workflow_id not in allowed_workflows:
            raise ValueError(f"recipe {field}[{index}] names unknown workflow: {workflow_id}")
        for key in ("id", "pattern", "basis"):
            if not isinstance(row[key], str) or not row[key].strip():
                raise ValueError(f"recipe {field}[{index}] requires a nonempty {key}")
        try:
            regex = re.compile(row["pattern"])
        except re.error as exc:
            raise ValueError(f"recipe {field}[{index}] has an invalid pattern: {exc}") from exc
        compiled.append({**row, "_regex": regex})
    ids = [row["id"] for row in compiled]
    if len(set(ids)) != len(ids):
        raise ValueError(f"recipe {field} has duplicate rule ids")
    return compiled


def validate_recipe(
    recipe: dict,
    surface: dict,
    ledger: dict,
) -> dict:
    allowed_workflows = {
        f"workflow:{row['id']}"
        for row in surface.get("workflow_families", [])
    } | set(ORACLE_WORKFLOWS)
    if not isinstance(recipe, dict) or set(recipe) != {
        "schema_version",
        "target",
        "purpose",
        "derived_obligation",
        "form_workflow_rules",
        "caller_class_workflow_rules",
        "command_class_workflow_rules",
        "resource_workflow_rules",
        "always_command_workflows",
        "excluded_workflows",
        "basis",
    }:
        raise ValueError("workflow allocation recipe schema changed")
    if recipe["schema_version"] != 1:
        raise ValueError("workflow allocation recipe requires schema_version 1")
    if recipe["target"] != ledger.get("target"):
        raise ValueError("workflow allocation recipe target differs from the feature ledger")
    for key in ("purpose", "basis"):
        if not isinstance(recipe[key], str) or not recipe[key].strip():
            raise ValueError(f"workflow allocation recipe requires a nonempty {key}")
    defaults = recipe["derived_obligation"]
    if not isinstance(defaults, dict) or set(defaults) != {
        "ledger_id", "work_item_ids", "definition_status", "implementation_status",
        "applicability_status",
    }:
        raise ValueError("workflow allocation derived_obligation schema changed")
    ledger_ids = {row["id"] for row in ledger.get("features", [])}
    if defaults["ledger_id"] not in ledger_ids:
        raise ValueError("workflow allocation names an unknown ledger id")
    work_item_ids = defaults["work_item_ids"]
    if (
        not isinstance(work_item_ids, list)
        or not work_item_ids
        or any(not isinstance(item, str) or not re.fullmatch(r"P(?:1[01]|[0-9])\.\d{2}", item) for item in work_item_ids)
    ):
        raise ValueError("workflow allocation requires valid work item ids")
    if defaults["definition_status"] not in {"provisional", "defined"}:
        raise ValueError("workflow allocation has an unknown definition status")
    if defaults["implementation_status"] not in {"pending", "in_progress", "implemented"}:
        raise ValueError("workflow allocation has an unknown implementation status")
    if defaults["applicability_status"] not in {"unresolved", "resolved"}:
        raise ValueError("workflow allocation has an unknown applicability status")
    excluded = recipe["excluded_workflows"]
    if (
        not isinstance(excluded, list)
        or any(not isinstance(item, str) or item not in allowed_workflows for item in excluded)
    ):
        raise ValueError("workflow allocation has an invalid excluded workflow")
    if "workflow:unallocated-umbrella" not in excluded:
        raise ValueError("workflow allocation must exclude the placeholder umbrella")
    always = recipe["always_command_workflows"]
    if (
        not isinstance(always, list)
        or any(not isinstance(item, str) or item not in allowed_workflows for item in always)
        or set(always) & set(excluded)
    ):
        raise ValueError("workflow allocation has an invalid always-command workflow")
    return {
        **recipe,
        "allowed_workflows": allowed_workflows,
        "form_workflow_rules": _compile_rules(
            recipe["form_workflow_rules"], "form_workflow_rules", allowed_workflows
        ),
        "caller_class_workflow_rules": _compile_rules(
            recipe["caller_class_workflow_rules"], "caller_class_workflow_rules", allowed_workflows
        ),
        "command_class_workflow_rules": _compile_rules(
            recipe["command_class_workflow_rules"], "command_class_workflow_rules", allowed_workflows
        ),
        "resource_workflow_rules": _compile_rules(
            recipe["resource_workflow_rules"], "resource_workflow_rules", allowed_workflows
        ),
    }


def _topics_by_id(surface: dict) -> dict[str, dict]:
    return {row["id"]: row for row in surface.get("topics", [])}


def form_workflows(
    surface: dict,
    executable: dict,
    dialog_map: dict,
    command_map: dict,
    recipe: dict,
) -> dict[str, set[str]]:
    """Map every mapped executable form class to its allocated workflow ids."""
    topics = _topics_by_id(surface)
    form_classes = {row["form_class"] for row in command_map["dialogs"]}
    root_by_form = {row["form_class"]: row["root_class"] for row in command_map["dialogs"]}
    form_by_root = {row["root_class"]: row["form_class"] for row in command_map["dialogs"]}
    allocations: dict[str, set[str]] = defaultdict(set)

    def add_plain_form(plain: str, families: set[str]) -> None:
        unit = form_by_root.get(plain)
        if unit:
            allocations[unit].update(f"workflow:{family}" for family in families)

    # Committed device-dialog map: its dialog-form classes inherit the help
    # family membership of the dialog topic and all of its help tabs.
    for row in dialog_map.get("dialogs", []):
        families: set[str] = set()
        for topic_id in row.get("help_topic_ids", [row.get("topic_id")]):
            topic = topics.get(topic_id)
            if topic:
                families.update(topic.get("family_ids", []))
        for plain in row.get("dialog_form_classes", []):
            add_plain_form(plain, families)

    # TFormHelp.LoadConstants form-class entries bind a form to its exact
    # help topic context id; that topic carries the reviewed workflow family.
    for row in dialog_map.get("help_links", {}).get("entries", []):
        key = row.get("key")
        if not isinstance(key, str):
            continue
        plain = key.removeprefix("CIS_")
        if plain not in form_by_root:
            continue
        topic = topics.get(f"help:{row.get('context_id')}.htm")
        if topic:
            add_plain_form(plain, set(topic.get("family_ids", [])))

    # Reviewed deterministic class-name rules fill the executable forms that
    # are not help-linked. They are allocation triage only, never acceptance.
    # Rules are ordered: the first matching rule supplies the fallback
    # workflow so broad later patterns cannot duplicate an earlier family.
    for unit in sorted(form_classes):
        if allocations[unit]:
            continue
        root = root_by_form[unit]
        for rule in recipe["form_workflow_rules"]:
            if rule["_regex"].search(root) or rule["_regex"].search(unit):
                allocations[unit].add(rule["workflow_id"])
                break
    return {
        unit: {workflow for workflow in workflows if workflow not in recipe["excluded_workflows"]}
        for unit, workflows in allocations.items()
        if workflows - set(recipe["excluded_workflows"])
    }


def resource_workflows(executable: dict, command_map: dict, recipe: dict) -> dict[str, set[str]]:
    """Allocate executable form resources that have no command-class dialog."""
    covered_resources = {
        name
        for row in command_map["dialogs"]
        for name in row["resource_names"]
    }
    excluded = set(recipe["excluded_workflows"])
    allocations: dict[str, set[str]] = defaultdict(set)
    for resource in executable["resources"]:
        if resource["resource_name"] in covered_resources:
            continue
        matched = False
        for rule in recipe["resource_workflow_rules"]:
            if (
                rule["_regex"].search(resource["root_class"])
                or rule["_regex"].search(resource["resource_name"])
                or rule["_regex"].search(resource["root_name"])
            ):
                allocations[resource["root_class"]].add(rule["workflow_id"])
                matched = True
                break
        if not matched:
            raise ValueError(
                f"executable resource {resource['resource_name']} has no workflow allocation"
            )
    return {
        root: {workflow for workflow in workflows if workflow not in excluded}
        for root, workflows in allocations.items()
        if workflows - excluded
    }


def command_class_workflows(
    command_map: dict,
    form_allocation: dict[str, set[str]],
    recipe: dict,
) -> dict[str, set[str]]:
    """Allocate every decompile-derived command class to one or more workflows."""
    form_classes = set(form_allocation)
    excluded = set(recipe["excluded_workflows"])
    allocations: dict[str, set[str]] = {}
    for entry in command_map["command_classes"]:
        class_name = entry["class"]
        workflows = {
            workflow
            for workflow in recipe["always_command_workflows"]
            if workflow not in excluded
        }
        for dialog in entry.get("direct_dialog_classes", []):
            workflows.update(form_allocation.get(dialog, ()))
        for caller in entry.get("direct_caller_classes", []):
            if caller in form_classes:
                workflows.update(form_allocation.get(caller, ()))
            for rule in recipe["caller_class_workflow_rules"]:
                if rule["_regex"].search(caller):
                    workflows.add(rule["workflow_id"])
        for rule in recipe["command_class_workflow_rules"]:
            if rule["_regex"].search(class_name):
                workflows.add(rule["workflow_id"])
        workflows -= excluded
        if not workflows:
            raise ValueError(f"command class {class_name} has no workflow allocation")
        allocations[class_name] = workflows
    return allocations


def allocate(
    surface: dict,
    executable: dict,
    dialog_map: dict,
    command_map: dict,
    recipe: dict,
) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    form = form_workflows(surface, executable, dialog_map, command_map, recipe)
    commands = command_class_workflows(command_map, form, recipe)
    resources = resource_workflows(executable, command_map, recipe)
    covered = (
        set().union(*form.values(), *commands.values(), *resources.values())
        if form or commands or resources
        else set()
    )
    expected = {
        f"workflow:{row['id']}" for row in surface["workflow_families"]
    } | {"workflow:cgate-command-service"}
    missing = sorted(expected - covered)
    if missing:
        raise ValueError(f"workflow allocation leaves workflows without derived obligations: {missing}")
    unknown = sorted(covered - recipe["allowed_workflows"])
    if unknown:
        raise ValueError(f"workflow allocation names unknown workflows: {unknown}")
    if covered & set(recipe["excluded_workflows"]):
        raise ValueError("workflow allocation writes into an excluded workflow")
    return form, commands


def _slug(value: str) -> str:
    return value.removeprefix("workflow:").replace(":", "_")


def dialog_obligation_id(root: str, workflow_id: str) -> str:
    return f"toolkit-dialog:{root}:{_slug(workflow_id)}"


def derived_obligations(
    surface: dict,
    executable: dict,
    dialog_map: dict,
    command_map: dict,
    recipe: dict,
    *,
    ledger: dict,
) -> list[dict]:
    validated = validate_recipe(recipe, surface, ledger)
    form, commands = allocate(surface, executable, dialog_map, command_map, validated)
    resources = resource_workflows(executable, command_map, validated)
    defaults = validated["derived_obligation"]
    acceptance = {
        dimension: "unassessed"
        for dimension in (
            "nominal",
            "error",
            "invalid_input",
            "profile_variation",
            "original_differential",
            "physical",
            "persistence_recovery",
        )
    }
    obligations: list[dict] = []
    root_by_form = {row["form_class"]: row["root_class"] for row in command_map["dialogs"]}
    for form_class in sorted(form):
        root = root_by_form.get(form_class, form_class.removeprefix("CIS_"))
        for workflow_id in sorted(form[form_class]):
            obligations.append({
                "id": dialog_obligation_id(root, workflow_id),
                "kind": "toolkit_dialog",
                "ledger_id": defaults["ledger_id"],
                "work_item_ids": list(defaults["work_item_ids"]),
                "definition_status": defaults["definition_status"],
                "implementation_status": defaults["implementation_status"],
                "applicability_status": defaults["applicability_status"],
                "outcome": (
                    f"Resolve and accept the Toolkit dialog {root} behaviour for "
                    f"{workflow_id} across its mapped controls, events and command classes."
                ),
                "source_refs": [
                    f"toolkit-command-class-map.json#{form_class}",
                    f"workflow-allocation-recipe.json#{workflow_id}",
                    "toolkit-surface.json",
                ],
                "acceptance": dict(acceptance),
                "evidence_ids": [],
                "workflow_id": workflow_id,
            })
    for root in sorted(resources):
        for workflow_id in sorted(resources[root]):
            obligations.append({
                "id": dialog_obligation_id(root, workflow_id),
                "kind": "toolkit_dialog",
                "ledger_id": defaults["ledger_id"],
                "work_item_ids": list(defaults["work_item_ids"]),
                "definition_status": defaults["definition_status"],
                "implementation_status": defaults["implementation_status"],
                "applicability_status": defaults["applicability_status"],
                "outcome": (
                    f"Resolve and accept the Toolkit executable form {root} behaviour for "
                    f"{workflow_id} across its mapped controls and events."
                ),
                "source_refs": [
                    f"toolkit-executable-surface.json#{root}",
                    f"workflow-allocation-recipe.json#{workflow_id}",
                    "toolkit-surface.json",
                ],
                "acceptance": dict(acceptance),
                "evidence_ids": [],
                "workflow_id": workflow_id,
            })
    for class_name in sorted(commands):
        slug = class_name.removeprefix("CIS_")
        for workflow_id in sorted(commands[class_name]):
            obligations.append({
                "id": f"toolkit-command:{class_name}:{_slug(workflow_id)}",
                "kind": "toolkit_command",
                "ledger_id": defaults["ledger_id"],
                "work_item_ids": list(defaults["work_item_ids"]),
                "definition_status": defaults["definition_status"],
                "implementation_status": defaults["implementation_status"],
                "applicability_status": defaults["applicability_status"],
                "outcome": (
                    f"Resolve and accept the Toolkit command class {class_name} "
                    f"behaviour in {workflow_id} across its mapped dialogs, selectors "
                    "and applicable acceptance dimensions."
                ),
                "source_refs": [
                    f"toolkit-command-class-map.json#{class_name}",
                    f"workflow-allocation-recipe.json#{workflow_id}",
                    "toolkit-surface.json",
                ],
                "acceptance": dict(acceptance),
                "evidence_ids": [],
                "workflow_id": workflow_id,
            })
    ids = [row["id"] for row in obligations]
    if len(set(ids)) != len(ids):
        raise ValueError("derived workflow obligations have duplicate ids")
    return obligations
