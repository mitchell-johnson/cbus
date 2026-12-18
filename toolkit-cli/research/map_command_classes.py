#!/usr/bin/env python3
"""Map every CIS_Tcgc* command class to its Toolkit caller and dialog classes.

The original Toolkit executable and MAP remain outside Git.  This tool reads
their PE image and public symbols, then emits only identifiers, call/reference
relationships, counts and SHA-256 source bindings.  It does not copy command
text, help prose, form layouts or decompiled source.

Every one of the 131 ``CIS_Tcgc*`` command classes in the pinned
CBusToolkit.exe 1.18.0.2754 MAP is enumerated.  A class is a direct caller of
another class when one of its methods calls a method of that class or holds an
immediate/VMT reference to its class symbol.  A dialog is an executable form
resource root class from docs/toolkit-executable-surface.json.  The mapping
records direct callers and all dialogs that reach the command class through
the class call/reference graph.  Classes whose callers are only agent/helper
classes retain the complete direct caller list and an explicit
``no_static_dialog_path`` reason; no dialog is invented for them.

The committed dialog map and executable help links supply the separate
deterministic workflow-allocation recipe in
research/workflow-allocation-recipe.json.  This module only records the
decompile-derived class/dialog facts; acceptance remains unclaimed.

Usage::

    python research/map_command_classes.py --exe .../CBusToolkit.exe \\
        --map .../CBusToolkit.map [--check]
    python research/map_command_classes.py --validate
"""
from __future__ import annotations

import argparse
import bisect
from collections import defaultdict
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import struct
from typing import Any


ROOT = Path(__file__).resolve().parents[1]
SURFACE_PATH = ROOT / "docs" / "toolkit-surface.json"
EXECUTABLE_SURFACE_PATH = ROOT / "docs" / "toolkit-executable-surface.json"
DIALOG_MAP_PATH = ROOT / "docs" / "toolkit-dialog-map.json"
CLIENT_INVENTORY_PATH = ROOT / "research" / "toolkit-client" / "inventory.json"
OUTPUT_PATH = ROOT / "docs" / "toolkit-command-class-map.json"

SCHEMA_VERSION = 1
FORMAT = "cbus-toolkit-command-class-map-v1"
EXPECTED_CLASSES = 131
EXPECTED_FORMS = 412
EXPECTED_SURFACE_FORMS = 383  # form root classes with symbols in the pinned MAP
SENTINEL = 0x2000  # enclosing-symbol search window in bytes for call targets

# Delphi MAP segment constants: .text starts at ImageBase + 0x1000.
SEGMENT_OFFSETS = {1: 0x1000, 2: 0xD69000, 3: 0xDA1000, 4: 0xDC5000}
PUBLIC_SYMBOL_RE = re.compile(
    r"\s*000([1-4]):([0-9A-F]{8})\s+(\S.*\S)\s*$"
)


def digest(path: Path) -> str:
    return sha256(path.read_bytes()).hexdigest()


def load_json(path: Path) -> dict:
    with path.open(encoding="utf-8") as handle:
        value = json.load(handle)
    if not isinstance(value, dict):
        raise ValueError(f"{path} must contain an object")
    return value


def render(value: dict) -> str:
    return json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n"


def class_of(symbol: str) -> str:
    """Unit/class prefix of a MAP public symbol (e.g. CIS_TfrmKey4)."""
    return symbol.split("..", 1)[0] if ".." in symbol else symbol.split(".", 1)[0]


def parse_public_symbols(map_raw: bytes, image_base: int) -> list[tuple[int, str]]:
    lines = map_raw.decode("cp1252", errors="replace").splitlines()
    start = next(i for i, line in enumerate(lines) if "Publics by Value" in line)
    end = next(i for i, line in enumerate(lines) if i > start and line.startswith("Line numbers"))
    symbols: list[tuple[int, str]] = []
    for line in lines[start + 1 : end]:
        match = PUBLIC_SYMBOL_RE.match(line)
        if not match:
            continue
        segment = int(match[1])
        offset = int(match[2], 16)
        address = image_base + SEGMENT_OFFSETS[segment] + offset
        symbols.append((address, match[3].strip()))
    if not symbols:
        raise ValueError("Toolkit MAP contains no public symbols")
    return symbols


def _command_class_name(class_name: str, unit_symbols: list[str]) -> str:
    for symbol in unit_symbols:
        if ".." in symbol:
            plain = symbol.split("..", 1)[1]
            if plain and plain[0].isalpha():
                return plain
        else:
            parts = symbol.split(".")
            if len(parts) >= 2 and parts[1]:
                return parts[1]
    if not class_name.startswith("CIS_Tcgc"):
        raise ValueError(f"Unexpected command class unit: {class_name}")
    return "Tcgc" + class_name.removeprefix("CIS_Tcgc")


def _scan_executable(
    exe_raw: bytes, map_raw: bytes, image_base: int, surface_roots: set[str]
) -> dict[str, Any]:
    import capstone
    import pefile

    symbols = parse_public_symbols(map_raw, image_base)
    # Public symbol name by address; duplicate aliases are intentionally kept.
    names_by_addr: dict[int, set[str]] = defaultdict(set)
    symbol_addresses: list[int] = []
    class_symbol_addr: dict[int, set[str]] = defaultdict(set)
    for address, name in symbols:
        names_by_addr[address].add(name)
        symbol_addresses.append(address)
        if name.startswith("CIS_") and ".." in name:
            unit = class_of(name)
            plain = name.split("..", 1)[1]
            if plain and plain[0].isalpha():
                class_symbol_addr[address].add(unit)

    pe = pefile.PE(data=exe_raw, fast_load=True)
    if pe.FILE_HEADER.Machine != 0x14C:
        raise ValueError("Expected the pinned 32-bit Toolkit image")
    image = pe.get_memory_mapped_image()
    image_base_actual = pe.OPTIONAL_HEADER.ImageBase
    if image_base_actual != image_base:
        raise ValueError("Toolkit image base differs from MAP segment base")
    # Use PE .text virtual extent rather than hard-coded size.
    text_section = next(s for s in pe.sections if s.Name.rstrip(b"\0") == b".text")
    text_start = image_base + text_section.VirtualAddress
    text_end = text_start + text_section.Misc_VirtualSize

    code_symbols = sorted(
        (address, name)
        for address, name in symbols
        if text_start <= address < text_end and ".." not in name
    )
    code_addrs = [address for address, _ in code_symbols]

    # Enclosing symbol lookup for call targets that land in a known method.
    def class_for_address(address: int) -> str | None:
        if address in class_symbol_addr:
            return next(iter(class_symbol_addr[address]))
        if address in names_by_addr:
            for name in names_by_addr[address]:
                if ".." not in name and name.startswith("CIS_"):
                    return class_of(name)
        index = bisect.bisect_right(code_addrs, address) - 1
        if index >= 0:
            start, name = code_symbols[index]
            if address - start < SENTINEL and ".." not in name and name.startswith("CIS_"):
                return class_of(name)
        return None

    decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)
    decoder.detail = True
    class_edges: dict[str, set[str]] = defaultdict(set)
    direct_tcgc_callers: dict[str, set[str]] = defaultdict(set)
    direct_tcgc_dialogs: dict[str, set[str]] = defaultdict(set)
    tcgc_classes = {class_of(name) for _, name in symbols if name.startswith("CIS_Tcgc")}
    # Inherited methods belong to the form class; parent edges matter only
    # for static path attribution, so include Delphi VMT parent edges below.
    for i, (address, symbol) in enumerate(code_symbols):
        if ".." in symbol or not symbol.startswith("CIS_"):
            continue
        end = code_addrs[i + 1] if i + 1 < len(code_addrs) else text_end
        size = min(end - address, 0x20000)
        if size <= 0:
            continue
        caller = class_of(symbol)
        data = image[address - image_base_actual : address - image_base_actual + size]
        for instruction in decoder.disasm(data, address):
            targets: list[str] = []
            if instruction.id == capstone.x86.X86_INS_CALL:
                operand = instruction.operands[0]
                if operand.type == capstone.x86.X86_OP_IMM:
                    target_class = class_for_address(operand.imm & 0xFFFFFFFF)
                    if target_class:
                        targets.append(target_class)
            for operand in instruction.operands:
                value = None
                if operand.type == capstone.x86.X86_OP_IMM:
                    value = operand.imm & 0xFFFFFFFF
                elif (
                    operand.type == capstone.x86.X86_OP_MEM
                    and operand.mem.base == 0
                    and operand.mem.index == 0
                ):
                    value = operand.mem.disp & 0xFFFFFFFF
                if value is not None and value in class_symbol_addr:
                    targets.extend(class_symbol_addr[value])
            for target in targets:
                if target == caller:
                    continue
                class_edges[caller].add(target)
                if target in tcgc_classes:
                    direct_tcgc_callers[target].add(caller)

    # Include Delphi class inheritance as static call-path edges (a subclass
    # method lookup can dispatch into a base class method).
    # Build a simple VMT chain lookup from MAP's ..Plain class symbols.
    plain_class_addr: dict[str, int] = {}
    for address, names in class_symbol_addr.items():
        for _ in names:
            for symbol_name in names_by_addr.get(address, ()):
                if ".." in symbol_name:
                    plain = symbol_name.split("..", 1)[1]
                    if plain and plain[0].isalpha():
                        plain_class_addr.setdefault(plain, address)

    def _dword(address: int) -> int:
        if address < image_base_actual:
            return 0
        offset = address - image_base_actual
        if offset < 0 or offset + 4 > len(image):
            return 0
        return struct.unpack_from("<I", image, offset)[0]

    def _short_string(address: int) -> str | None:
        if address < image_base_actual:
            return None
        offset = address - image_base_actual
        if offset < 0 or offset + 1 > len(image):
            return None
        length = image[offset]
        if offset + 1 + length > len(image):
            return None
        return image[offset + 1 : offset + 1 + length].decode("latin-1", errors="replace")

    parent_by_class: dict[str, str] = {}
    # Direct VMT decode: class symbols are VMT self-pointer slots; the VMT
    # carries the class name and parent pointer.
    for class_name, address in plain_class_addr.items():
        unit = None
        for candidate in (
            "CIS_" + class_name,
            f"CIS_{class_name}",
        ):
            if candidate in plain_class_addr:
                unit = candidate
                break
        # VMT self pointer is at address; dword(address) == VMT? verify via
        # ...Tcgc class symbol is the VMT address itself in this MAP.
        vmt = _dword(address)
        if vmt == 0:
            continue
        parent_name = _short_string(_dword(vmt - 56))
        if not parent_name or parent_name != class_name:
            continue
        parent = _short_string(_dword(vmt - 48))
        if parent and parent[0].isalpha():
            parent_by_class[class_name] = parent
    # Map plain class -> CIS unit class using symbol names (CIS_Unit..Plain).
    plain_to_cis: dict[str, str] = {}
    for address in symbol_addresses:
        names = names_by_addr.get(address, ())
        for symbol_name in names:
            if symbol_name.startswith("CIS_") and ".." in symbol_name:
                unit, plain = symbol_name.split("..", 1)
                if plain and plain[0].isalpha():
                    plain_to_cis.setdefault(plain, unit)
    for child, parent in parent_by_class.items():
        child_cis, parent_cis = plain_to_cis.get(child), plain_to_cis.get(parent)
        if child_cis and parent_cis and child_cis != parent_cis:
            class_edges[child_cis].add(parent_cis)

    # Build 131 command class entries.
    by_class_symbols: dict[str, list[str]] = defaultdict(list)
    for _, name in symbols:
        if name.startswith("CIS_Tcgc"):
            by_class_symbols[class_of(name)].append(name)
    if len(by_class_symbols) != EXPECTED_CLASSES:
        raise ValueError(
            f"Expected {EXPECTED_CLASSES} CIS_Tcgc* command classes, found {len(by_class_symbols)}"
        )

    # Reverse reachability in the class graph for dialog -> command classes.
    reverse_edges: dict[str, set[str]] = defaultdict(set)
    for caller, targets in class_edges.items():
        for target in targets:
            reverse_edges[target].add(caller)

    # Dialogs actually present in the MAP (executable resources with symbols).
    all_cis_classes = {class_of(name) for _, name in symbols if name.startswith("CIS_")}
    plain_to_unit: dict[str, str] = {}
    for address, names in names_by_addr.items():
        for symbol_name in names:
            if symbol_name.startswith("CIS_") and ".." in symbol_name:
                unit, plain = symbol_name.split("..", 1)
                if plain and plain[0].isalpha():
                    plain_to_unit.setdefault(plain, unit)
    dialog_forms = sorted({
        plain_to_unit[root] for root in surface_roots if plain_to_unit.get(root) in all_cis_classes
    })
    dialog_class_set = set(dialog_forms)
    for target, callers in direct_tcgc_callers.items():
        direct_tcgc_dialogs[target] = callers & dialog_class_set
    dialog_root_by_form = {
        unit: root for root, unit in (
            (root, plain_to_unit.get(root)) for root in surface_roots
        ) if unit
    }

    def ancestors_of(target_class: str) -> set[str]:
        seen: set[str] = set()
        frontier = {target_class}
        while frontier:
            nxt: set[str] = set()
            for item in frontier:
                for caller in reverse_edges.get(item, ()):
                    if caller != target_class and caller not in seen:
                        seen.add(caller)
                        nxt.add(caller)
            frontier = nxt
        return seen

    class_entries: list[dict[str, Any]] = []
    command_to_dialog_forms: dict[str, set[str]] = defaultdict(set)
    for class_name in sorted(by_class_symbols):
        unit_symbols = sorted(by_class_symbols[class_name])
        command_class = _command_class_name(class_name, unit_symbols)
        vmt_symbols = sorted(
            s for s in unit_symbols if ".." in s and s.split("..", 1)[1] == command_class
        )
        vmt_symbol = vmt_symbols[0] if vmt_symbols else None
        direct_callers = sorted(direct_tcgc_callers.get(class_name, ()))
        direct_dialogs = sorted(direct_tcgc_dialogs.get(class_name, ()))
        ancestors = ancestors_of(class_name)
        reachable_dialogs = sorted(set(direct_dialogs) | (ancestors & set(dialog_forms)))
        for form in reachable_dialogs:
            command_to_dialog_forms[form].add(class_name)
        entry: dict[str, Any] = {
            "class": class_name,
            "command_class": command_class,
            "vmt_symbol": vmt_symbol,
            "symbol_count": len(unit_symbols),
            "direct_caller_classes": direct_callers,
            "direct_dialog_classes": direct_dialogs,
            "reachable_dialog_classes": reachable_dialogs,
            "caller_basis": "static direct call or class-symbol reference in pinned CBusToolkit.exe code",
        }
        if not direct_callers:
            raise ValueError(f"{class_name} has no statically recovered direct caller")
        if not reachable_dialogs:
            entry["dialog_path_reason"] = "no_static_dialog_path"
        class_entries.append(entry)

    # Reverse mapping: every executable form class and its command classes.
    dialog_resources: dict[str, list[str]] = defaultdict(list)
    executable = load_json(EXECUTABLE_SURFACE_PATH)
    for resource in executable["resources"]:
        root = resource["root_class"]
        cls = plain_to_unit.get(root)
        if cls:
            dialog_resources[cls].append(resource["resource_name"])
    dialog_entries = []
    for cls in dialog_forms:
        resources = sorted(dialog_resources.get(cls, ()))
        root_class = dialog_root_by_form.get(cls, cls.removeprefix("CIS_"))
        # Direct command classes referenced by this form's own methods.
        direct_commands = sorted(
            target for target in class_edges.get(cls, ()) if target in tcgc_classes
        )
        reachable = sorted(command_to_dialog_forms.get(cls, ()))
        dialog_entries.append({
            "form_class": cls,
            "root_class": root_class,
            "resource_names": resources,
            "direct_command_classes": direct_commands,
            "reachable_command_classes": reachable,
        })
    return {
        "command_classes": class_entries,
        "dialogs": dialog_entries,
    }


def build_document(exe_path: Path, map_path: Path) -> dict:
    executable = load_json(EXECUTABLE_SURFACE_PATH)
    load_json(SURFACE_PATH)
    load_json(DIALOG_MAP_PATH)
    load_json(CLIENT_INVENTORY_PATH)
    exe_raw, map_raw = exe_path.read_bytes(), map_path.read_bytes()
    exe_sha, map_sha = sha256(exe_raw).hexdigest(), sha256(map_raw).hexdigest()
    if exe_sha != executable["sources"]["executable"]["sha256"]:
        raise ValueError("Toolkit executable differs from the executable surface source")
    if map_sha != executable["sources"]["map"]["sha256"]:
        raise ValueError("Toolkit MAP differs from the executable surface source")
    pe_offset = struct.unpack_from("<I", exe_raw, 0x3C)[0]
    image_base = struct.unpack_from("<I", exe_raw, pe_offset + 0x34)[0]
    surface_roots = {row["root_class"] for row in executable["resources"]}
    facts = _scan_executable(exe_raw, map_raw, image_base, surface_roots)
    if len(facts["command_classes"]) != EXPECTED_CLASSES:
        raise ValueError("Command-class map roster changed")
    if len(facts["dialogs"]) != EXPECTED_SURFACE_FORMS:
        raise ValueError(
            f"Expected {EXPECTED_SURFACE_FORMS} executable form classes with symbols, "
            f"found {len(facts['dialogs'])}"
        )
    if len(executable["resources"]) != EXPECTED_FORMS:
        raise ValueError("Executable surface form count changed")
    documented = sum(bool(row["reachable_dialog_classes"]) for row in facts["command_classes"])
    direct_documented = sum(bool(row["direct_dialog_classes"]) for row in facts["command_classes"])
    counts = {
        "command_classes": len(facts["command_classes"]),
        "with_vmt_symbol": sum(bool(row["vmt_symbol"]) for row in facts["command_classes"]),
        "with_direct_callers": sum(bool(row["direct_caller_classes"]) for row in facts["command_classes"]),
        "with_direct_dialog_callers": direct_documented,
        "with_reachable_dialogs": documented,
        "without_static_dialog_path": len(facts["command_classes"]) - documented,
        "dialogs": len(facts["dialogs"]),
        "executable_form_resources": len(executable["resources"]),
    }
    return {
        "schema_version": SCHEMA_VERSION,
        "format": FORMAT,
        "target": "C-Bus Toolkit 1.18.0.2754",
        "purpose": (
            "Decompile-derived, sanitized mapping of the 131 CIS_Tcgc* command classes "
            "to their statically resolved caller and executable form/dialog classes. "
            "Identifiers and source digests only; no command text, help prose or source."
        ),
        "method": (
            "Pinned CBusToolkit.exe disassembly with CBusToolkit.map publics: direct call "
            "and immediate/VMT class-symbol references plus Delphi class inheritance; form "
            "classes are the root classes of the 412 committed executable form resources."
        ),
        "inputs": {
            "toolkit_executable": {"sha256": exe_sha},
            "toolkit_map": {"sha256": map_sha},
            "toolkit_executable_surface": {
                "path": "docs/toolkit-executable-surface.json",
                "sha256": digest(EXECUTABLE_SURFACE_PATH),
            },
            "toolkit_surface": {
                "path": "docs/toolkit-surface.json",
                "sha256": digest(SURFACE_PATH),
            },
            "toolkit_dialog_map": {
                "path": "docs/toolkit-dialog-map.json",
                "sha256": digest(DIALOG_MAP_PATH),
            },
            "toolkit_client_inventory": {
                "path": "research/toolkit-client/inventory.json",
                "sha256": digest(CLIENT_INVENTORY_PATH),
            },
        },
        "counts": counts,
        "command_classes": facts["command_classes"],
        "dialogs": facts["dialogs"],
    }


def validate_document(document: dict, path: Path = OUTPUT_PATH) -> dict:
    if document.get("schema_version") != SCHEMA_VERSION or document.get("format") != FORMAT:
        raise ValueError("Command-class map schema changed")
    inputs = document.get("inputs")
    if not isinstance(inputs, dict):
        raise ValueError("Command-class map requires inputs")
    expected_paths = {
        "toolkit_executable_surface": EXECUTABLE_SURFACE_PATH,
        "toolkit_surface": SURFACE_PATH,
        "toolkit_dialog_map": DIALOG_MAP_PATH,
        "toolkit_client_inventory": CLIENT_INVENTORY_PATH,
    }
    if set(inputs) != {"toolkit_executable", "toolkit_map", *expected_paths}:
        raise ValueError("Command-class map inputs are incomplete or unexpected")
    executable = load_json(EXECUTABLE_SURFACE_PATH)
    if inputs["toolkit_executable"].get("sha256") != executable["sources"]["executable"]["sha256"]:
        raise ValueError("Command-class map input changed: toolkit_executable")
    if inputs["toolkit_map"].get("sha256") != executable["sources"]["map"]["sha256"]:
        raise ValueError("Command-class map input changed: toolkit_map")
    for key, expected_path in expected_paths.items():
        row = inputs[key]
        if row.get("path") != expected_path.relative_to(ROOT).as_posix():
            raise ValueError(f"Command-class map input path changed: {key}")
        if row.get("sha256") != digest(expected_path):
            raise ValueError(f"Command-class map input changed: {key}")
    classes = document.get("command_classes")
    dialogs = document.get("dialogs")
    if not isinstance(classes, list) or len(classes) != EXPECTED_CLASSES:
        raise ValueError("Command-class map must contain exactly 131 command classes")
    if not isinstance(dialogs, list) or len(dialogs) != EXPECTED_SURFACE_FORMS:
        raise ValueError("Command-class map dialog roster changed")
    class_names = [row.get("class") for row in classes]
    if class_names != sorted(class_names) or len(set(class_names)) != EXPECTED_CLASSES:
        raise ValueError("Command-class map class roster is not unique and sorted")
    if any(not name or not name.startswith("CIS_Tcgc") for name in class_names):
        raise ValueError("Command-class map contains an invalid class name")
    dialog_names = [row.get("form_class") for row in dialogs]
    if dialog_names != sorted(dialog_names) or len(set(dialog_names)) != len(dialogs):
        raise ValueError("Command-class map dialog roster is not unique and sorted")
    expected_command_classes = set(class_names)
    reverse: dict[str, set[str]] = {name: set() for name in dialog_names}
    for row in classes:
        if not isinstance(row.get("direct_caller_classes"), list):
            raise ValueError(f"{row.get('class')} requires direct_caller_classes")
        if not all(isinstance(x, str) and x for x in row["direct_caller_classes"]):
            raise ValueError(f"{row.get('class')} has an invalid direct caller")
        if not row["direct_caller_classes"]:
            raise ValueError(f"{row.get('class')} has no direct caller")
        direct = row.get("direct_dialog_classes")
        reachable = row.get("reachable_dialog_classes")
        if not isinstance(direct, list) or not isinstance(reachable, list):
            raise ValueError(f"{row.get('class')} requires dialog lists")
        if not set(direct) <= set(reachable):
            raise ValueError(f"{row.get('class')} direct dialogs are not reachable dialogs")
        if any(name not in reverse for name in reachable):
            raise ValueError(f"{row.get('class')} names an unknown dialog")
        if reachable and row.get("dialog_path_reason"):
            raise ValueError(f"{row.get('class')} has an unexpected dialog-path reason")
        if not reachable and row.get("dialog_path_reason") != "no_static_dialog_path":
            raise ValueError(f"{row.get('class')} needs an explicit dialog-path reason")
        for name in reachable:
            reverse[name].add(row["class"])
    for row in dialogs:
        if not isinstance(row.get("resource_names"), list) or not row["resource_names"]:
            raise ValueError(f"{row.get('form_class')} requires resource names")
        if not isinstance(row.get("direct_command_classes"), list):
            raise ValueError(f"{row.get('form_class')} requires direct command classes")
        if not set(row["direct_command_classes"]) <= expected_command_classes:
            raise ValueError(f"{row.get('form_class')} names an unknown direct command class")
        if set(row.get("reachable_command_classes", [])) != reverse[row["form_class"]]:
            raise ValueError(f"{row.get('form_class')} reverse command mapping differs")
        if not set(row["direct_command_classes"]) <= set(row["reachable_command_classes"]):
            raise ValueError(f"{row.get('form_class')} direct commands are not reachable")
    if list(document.get("command_classes", [])) != sorted(
        document["command_classes"], key=lambda row: row["class"]
    ):
        raise ValueError("Command-class map rows are not deterministic")
    counts = document.get("counts")
    documented = sum(bool(row["reachable_dialog_classes"]) for row in classes)
    direct_documented = sum(bool(row["direct_dialog_classes"]) for row in classes)
    expected_counts = {
        "command_classes": len(classes),
        "with_vmt_symbol": sum(bool(row["vmt_symbol"]) for row in classes),
        "with_direct_callers": len(classes),
        "with_direct_dialog_callers": direct_documented,
        "with_reachable_dialogs": documented,
        "without_static_dialog_path": len(classes) - documented,
        "dialogs": len(dialogs),
        "executable_form_resources": len(load_json(EXECUTABLE_SURFACE_PATH)["resources"]),
    }
    if counts != expected_counts:
        raise ValueError("Command-class map counts changed")
    return document


def load_committed(path: Path = OUTPUT_PATH) -> dict:
    return validate_document(load_json(path), path)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--exe", type=Path, default=os.environ.get("CBUS_TOOLKIT_EXE"))
    parser.add_argument("--map", dest="map_path", type=Path)
    parser.add_argument("--output", type=Path, default=OUTPUT_PATH)
    parser.add_argument("--check", action="store_true", help="regenerate from vendor inputs and compare")
    parser.add_argument("--validate", action="store_true", help="validate committed map without vendor inputs")
    args = parser.parse_args()
    if args.validate:
        document = load_committed(args.output)
        print(json.dumps({"status": "valid", **document["counts"]}, indent=2, sort_keys=True))
        return
    if args.exe is None:
        parser.error("--exe (CBUS_TOOLKIT_EXE) is required")
    map_path = args.map_path or args.exe.with_suffix(".map")
    document = validate_document(build_document(args.exe, map_path))
    content = render(document)
    if args.check:
        if not args.output.is_file() or args.output.read_text(encoding="utf-8") != content:
            raise SystemExit(f"stale command-class map: {args.output}")
    else:
        args.output.write_text(content, encoding="utf-8")
    print(json.dumps({"status": "current" if args.check else "generated", **document["counts"]}, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
