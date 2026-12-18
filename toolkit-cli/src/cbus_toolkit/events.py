"""C-Gate event, status and configuration monitoring on a command session."""
from __future__ import annotations

from dataclasses import dataclass
import re

from .native import _token


@dataclass(frozen=True)
class EventRecord:
    category: str
    text: str
    raw: str
    timestamp: str | None = None
    code: int | None = None


def parse_event(raw: str) -> EventRecord:
    if not isinstance(raw, str):
        raise ValueError("C-Gate event must be text")
    if any(c in raw for c in "\r\n\x00"):
        raise ValueError("C-Gate event must be one line without NUL")
    if raw == "###!!!Event buffer overflow. Events have been missed.!!!###":
        return EventRecord("overflow", raw, raw)
    category, text = "event", raw
    if raw[:3] in ("#e#", "#s#", "#c#"):
        category = {"#e#": "event", "#s#": "status", "#c#": "configuration"}[raw[:3]]
        text = raw[3:].lstrip(" ")
    match = re.match(r"^(\d{8}-\d{6}(?:\.\d+)?) ([789]\d\d)(?: |$)", text)
    if match:
        return EventRecord(category, text[match.end():], raw, match[1], int(match[2]))
    if category == "event" and not raw.startswith("#e#"):
        raise ValueError("Unrecognized C-Gate event framing")
    return EventRecord(category, text, raw)


def _valid_event_mode(word):
    """Match C-Gate 3.4's first event-mode token grammar.

    Toolkit's listener sends bare downstream components (`c0`/`c1`/`s0`/`s1`
    and `e+`/`e0`..`e9`) as well as full mode words. The native parser accepts
    partial `e` forms and ignores bytes after the third component.
    """
    if word.upper() in ("ON", "OFF"):
        return True
    b = word.encode("ascii", errors="ignore")
    if not b or b[0:1].lower() not in (b"e", b"s", b"c"):
        return False
    if b[0:1].lower() != b"e":
        return len(b) == 2 and 48 <= b[1] <= 57
    if len(b) == 1:
        return True
    if b[1:2] != b"+" and not 48 <= b[1] <= 57:
        return False
    if len(b) == 2:
        return True
    if b[2:3].lower() != b"s":
        return False
    if len(b) == 3:
        return True
    if not 48 <= b[3] <= 57:
        return False
    if len(b) == 4:
        return True
    if b[4:5].lower() != b"c":
        return False
    if len(b) == 5:
        return True
    return 48 <= b[5] <= 57


class NativeEvents:
    def __init__(self, client):
        self.client = client

    def subscribe(self, mode="e8s1c1"):
        mode = _token(mode, "event mode")
        if mode.upper() in ("ON", "OFF"):
            mode = mode.upper()
        elif not _valid_event_mode(mode):
            raise ValueError(
                "Event mode must be ON, OFF, a native component such as c0/s0/e+, "
                "or an e[+0-9]s[0-9]c[0-9] mode word")
        response = self.client.command("EVENT " + mode)
        if response.code != 200:
            raise RuntimeError("Event subscription did not complete: " + response.final)
        return response

    def request_state(self, address):
        """Ask an already loaded network for its current event snapshot."""
        return self.client.command("GETSTATE " + _token(address, "network or C-Group address"))

    def read(self):
        return parse_event(self.client.read_event())
