"""Render the C-Gate command index from the packaged contracts. No hardware or network."""
import argparse
import json
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "toolkit-cli/src/cbus_toolkit/cgate-contract-inventory.json"
OUTPUT = ROOT / "docs/cgate-paths.md"
GATES = {
    "required_when_gate_armed": "Required",
    "not_required_by_programming_gate": "No",
    "session_auth_command_bypass": "Session",
    None: "Conditional",
}
ROUTES = {"Physical": "Physical", "LocalDatabase": "Local", "Obsolete400": "Obsolete"}


def render():
    inventory = json.loads(SOURCE.read_text(encoding="utf-8"))
    paths = inventory["contracts"]
    grouped = {"primary": [], "supplement": []}
    for item in paths:
        axes = item["axes"]
        route = axes["effects_routing"]["subaxes"]["routing_class"]["value"]
        gate = axes["authorization"]["subaxes"]["programming_gate"].get("value")
        grouped[item["inventory"]].append((item["path"], ROUTES[route], GATES[gate]))
    if len(set(row["path"] for row in paths)) != inventory["counts"]["paths"]:
        raise ValueError("Duplicate or missing command paths")
    rows = [
        "# C-Gate command index",
        "",
        "Generated from the [packaged contracts](../toolkit-cli/src/cbus_toolkit/cgate-contract-inventory.json) "
        "by [build_cgate_index.py](build_cgate_index.py). Run `python3 docs/build_cgate_index.py --check` from the repository root to detect drift.",
        "",
        "Look up the longest matching command path. **Physical** means some invocations use the bus. "
        "**Local** includes session state, database work and management operations. **Obsolete** returns 400. "
        "A local operation can still modify persistent state or interrupt service.",
        "",
        "The LOGIN column applies when the optional programming gate is armed. **No** still requires applicable "
        "peer and ACCESS permissions. **Session** changes authentication. **Conditional** depends on arguments or lacks a single rule. "
        "Check [selector restrictions](cmqttd-cgate.md) and [session framing](integration.md) before use.",
        "",
        "This table describes routing. It excludes some top-level names registered separately, including "
        "[CI, DEBUG, SAVE_TO_NVM, STORE and TEST_RESPONSE](cmqttd-cgate.md#extra-java-handlers-in-cmqttd). "
        "Use `CMQTT CAPABILITIES` on the connected daemon to check support for specific operations.",
    ]
    for name, entries in grouped.items():
        if len(entries) != inventory["counts"][name + "_paths"]:
            raise ValueError(f"Incorrect {name} count")
        counts = Counter(route for _, route, _ in entries)
        rows.extend([
            "", f"## {name.title()} paths", "",
            f"{len(entries)} paths include {counts['Physical']} physical, {counts['Local']} local and {counts['Obsolete']} obsolete routes.",
            "", "| Command path | Route | LOGIN |", "| --- | --- | --- |",
        ])
        for path, route, gate in sorted(entries):
            rows.append(f"| `{path}` | {route} | {gate} |")
    return "\n".join(rows) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    content = render()
    if args.check:
        if OUTPUT.read_text(encoding="utf-8") != content:
            raise SystemExit("Regenerate with python3 docs/build_cgate_index.py")
    else:
        OUTPUT.write_text(content, encoding="utf-8")
