#!/usr/bin/env python3
"""Record source-bound dispositions for the Toolkit help documentation census.

Help topics, their headings/anchors and the six unindexed HTML help shells are
documentation source records, not independent executable behaviours.  This
review checks the documented topic/family roster and emits one explicit
exclude_nonfunctional receipt per documentation scope record so the
functional denominator is not inflated by prose or navigation markup.
"""
from __future__ import annotations

import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]
REPOSITORY = ROOT.parent
SURFACE = ROOT / "docs" / "toolkit-surface.json"
EXECUTABLE = ROOT / "docs" / "toolkit-executable-surface.json"
DIALOG_MAP = ROOT / "docs" / "toolkit-dialog-map.json"
COMMAND_MAP = ROOT / "docs" / "toolkit-command-class-map.json"
RECIPE = ROOT / "research" / "workflow-allocation-recipe.json"
WORKFLOW_ALLOCATION = ROOT / "research" / "workflow_allocation.py"
CAPABILITIES = ROOT / "src" / "cbus_toolkit" / "capabilities.json"
OUTPUT = ROOT / "research" / "fixtures" / "toolkit-help-documentation-disposition.json"
COMMAND = (
    "PYTHONPATH=src:research python3 research/toolkit_help_disposition.py "
    "--output research/fixtures/toolkit-help-documentation-disposition.json"
)
CASE_ID = "research/toolkit_help_disposition.py::documentation-scope-review"
OBLIGATION_ID = "ledger:toolkit-surface-census"
VALID_ROLES = {
    "device_documentation",
    "navigation_or_support",
    "reference",
    "workflow_documentation",
}


def source_files() -> dict[str, Path]:
    return {
        "toolkit_surface": SURFACE,
        "toolkit_executable_surface": EXECUTABLE,
        "toolkit_dialog_map": DIALOG_MAP,
        "toolkit_command_class_map": COMMAND_MAP,
        "workflow_allocation_recipe": RECIPE,
        "workflow_allocation_module": WORKFLOW_ALLOCATION,
        "feature_ledger": CAPABILITIES,
        "disposition_review": Path(__file__),
    }


def digest(path: Path) -> str:
    return sha256(path.read_bytes()).hexdigest()


def inputs() -> dict[str, str]:
    return {name: digest(path) for name, path in source_files().items()}


def _receipt(scope_item_id: str) -> dict:
    return {"scope_item_id": scope_item_id, "decision": "exclude_nonfunctional"}


def decisions() -> tuple[list[dict], dict]:
    surface = json.loads(SURFACE.read_text(encoding="utf-8"))
    topics = surface.get("topics")
    if not isinstance(topics, list):
        raise ValueError("Toolkit surface lacks topics for documentation review")
    families = {
        row["id"] for row in surface.get("workflow_families", [])
    }
    if len(families) != surface.get("counts", {}).get("workflow_families"):
        raise ValueError("Toolkit workflow-family roster is inconsistent")
    receipts: list[dict] = []
    seen_topics: set[str] = set()
    seen_files: set[str] = set()
    role_counts: dict[str, int] = {}
    family_counts: dict[str, int] = {}
    heading_count = 0
    anchor_count = 0
    for topic in topics:
        topic_id = topic.get("id")
        file_name = topic.get("file")
        if (
            not isinstance(topic_id, str)
            or not topic_id
            or topic_id in seen_topics
            or not isinstance(file_name, str)
            or not file_name
            or file_name in seen_files
        ):
            raise ValueError("Toolkit help topic identity is invalid or duplicated")
        seen_topics.add(topic_id)
        seen_files.add(file_name)
        role = topic.get("role")
        if role not in VALID_ROLES:
            raise ValueError(f"Toolkit help topic has an unknown role: {topic_id}")
        role_counts[role] = role_counts.get(role, 0) + 1
        topic_families = topic.get("family_ids", [])
        if not isinstance(topic_families, list) or any(
            family not in families for family in topic_families
        ):
            raise ValueError(f"Toolkit help topic names an unknown family: {topic_id}")
        for family in topic_families:
            family_counts[family] = family_counts.get(family, 0) + 1
        receipts.append(_receipt(f"scope:topic:{topic_id}"))
        page = topic.get("page")
        if not isinstance(page, dict):
            raise ValueError(f"Toolkit help topic lacks a parsed page: {topic_id}")
        headings = page.get("headings")
        anchors = page.get("anchors")
        if not isinstance(headings, list) or not isinstance(anchors, list):
            raise ValueError(f"Toolkit help topic lacks heading/anchor records: {topic_id}")
        for ordinal in range(len(headings)):
            heading_count += 1
            receipts.append(_receipt(f"scope:heading:{file_name}:{ordinal}"))
        for ordinal in range(len(anchors)):
            anchor_count += 1
            receipts.append(_receipt(f"scope:anchor:{file_name}:{ordinal}"))
    unindexed = surface.get("unindexed_html")
    if not isinstance(unindexed, list):
        raise ValueError("Toolkit surface lacks unindexed HTML records")
    for row in unindexed:
        file_name = row.get("file")
        if row.get("id") != f"help-unindexed:{file_name}":
            raise ValueError(f"Unindexed Toolkit help ID changed: {file_name}")
        if row.get("review_status") != "static_markup_reviewed_runtime_unassessed":
            raise ValueError(f"Unindexed Toolkit help review status changed: {file_name}")
        if not isinstance(row.get("reviewed_role"), str) or not row["reviewed_role"].strip():
            raise ValueError(f"Unindexed Toolkit help role is missing: {file_name}")
        receipts.append(_receipt(f"scope:unindexed:{file_name}"))
    counts = surface.get("counts", {})
    if (
        len(topics) != counts.get("indexed_topics")
        or heading_count != counts.get("html_heading_records")
        or anchor_count != counts.get("html_anchor_records")
        or len(unindexed) != counts.get("unindexed_html_files")
    ):
        raise ValueError("Toolkit documentation census counts changed")
    if set(family_counts) != families:
        raise ValueError("A Toolkit help workflow family has no documentation topics")
    if len(receipts) != (
        len(topics) + heading_count + anchor_count + len(unindexed)
    ) or len({row["scope_item_id"] for row in receipts}) != len(receipts):
        raise ValueError("Toolkit documentation scope receipts are not unique")
    review_summary = {
        "format": "toolkit-help-scope-review-v1",
        "topics": len(topics),
        "headings": heading_count,
        "anchors": anchor_count,
        "unindexed_html": len(unindexed),
        "receipts": len(receipts),
        "roles": dict(sorted(role_counts.items())),
        "workflow_families": len(families),
        "topics_with_family": sum(
            1 for topic in topics if topic.get("family_ids")
        ),
    }
    cases = [
        {
            "id": CASE_ID,
            "obligation_ids": [OBLIGATION_ID],
            "dimensions": [],
            "result": "passed",
            "applicability_receipts": [],
            "scope_disposition_receipts": receipts,
        }
    ]
    return cases, review_summary


def build() -> dict:
    revision = subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=REPOSITORY, text=True
    ).strip()
    cases, review_summary = decisions()
    return {
        "format": "cbus-parity-test-report-v1",
        "result": "passed",
        "source_revision": revision,
        "command": COMMAND,
        "exit_code": 0,
        "source_inputs": inputs(),
        "review_summary": review_summary,
        "cases": cases,
    }


def validate_report(report: dict) -> None:
    expected_cases, expected_summary = decisions()
    if (
        report.get("format") != "cbus-parity-test-report-v1"
        or report.get("result") != "passed"
        or report.get("exit_code") != 0
        or report.get("command") != COMMAND
        or report.get("source_inputs") != inputs()
        or report.get("review_summary") != expected_summary
        or report.get("cases") != expected_cases
    ):
        raise ValueError("Toolkit help documentation disposition report is stale")
    revision = report.get("source_revision")
    if not isinstance(revision, str) or len(revision) != 40 or any(
        char not in "0123456789abcdef" for char in revision
    ):
        raise ValueError("Toolkit help documentation disposition lacks a source revision")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=OUTPUT)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    if args.check:
        report = json.loads(args.output.read_text(encoding="utf-8"))
        validate_report(report)
        print(
            json.dumps(
                {
                    "status": "current",
                    "receipts": report["review_summary"]["receipts"],
                },
                indent=2,
                sort_keys=True,
            )
        )
        return
    report = build()
    validate_report(report)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(
        json.dumps(
            {
                "status": "generated",
                "receipts": report["review_summary"]["receipts"],
            },
            indent=2,
            sort_keys=True,
        )
    )


if __name__ == "__main__":
    main()
