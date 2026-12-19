"""Rebuild the Rust discovery catalogues from the owned capture and Java metadata."""
import json
import re
import sys
import tarfile
from pathlib import Path

rust = Path(__file__).resolve().parents[1]
# The flat checkout loses case-distinct classes such as pf and pF.
with tarfile.open(Path(sys.argv[1]) / "archives/cgate-decompiled.tar") as archive:
    java = {name: archive.extractfile(f"./{name}.java").read().decode()
            for name in ("nB", "nK", "pf", "oR", "DW", "oI", "pF", "nI", "nP")}
    roots = set(re.findall(r'a\.put\("([^"]+)"', java["oI"]))
    for member in archive:
        if member.name.endswith(".java"):
            text = archive.extractfile(member).read().decode()
            roots.update(re.findall(r'oI\.a\("([^"]+)"', text))
    roots = sorted({root.upper() for root in roots})
    assert len(roots) == 108
    (rust / "testdata/vectors/cgate_java_roots.json").write_text(json.dumps(roots, indent=2) + "\n")

source = rust.parent / "toolkit-cli/research/fixtures/native-cgate-help-differential-acceptance.json"
profile = json.loads(source.read_text())["profiles"]["target_cgate_3_4"]
assert profile["build"] == 2001 and len(profile["rows"]) == 431

# Store help text only. A known topic with no text gets the native syntax error.
topics = {}
for entry in [*profile["rows"], profile["help_star"]]:
    topic = entry["command"].removeprefix("HELP ").upper()
    lines = entry["response"]
    assert topic not in topics
    if entry["status"] == 400:
        assert lines == ["400 Syntax Error."]
        topics[topic] = []
    else:
        assert all(line.startswith("101-Help:") for line in lines[:-1])
        assert lines[-1].startswith("101 Help:")
        topics[topic] = [line[4:] for line in lines]

# Handler metadata for roots added after the capture. Preserve native spellings.
for key, name in (("ID", "nB"), ("SEND", "nK"), ("START_BACKGROUND_JOB", "pf"), ("JPYTHON", "oR"),
                  ("DEBUG", "pF"), ("SAVE_TO_NVM", "nI"), ("TEST_RESPONSE", "nP")):
    text = java[name]
    fields = text.split("setHelpText(new String[]{", 1)[1].split("});", 1)[0]
    topics[key] = ["Help: " + s for s in json.loads("[" + fields + "]")]

topics["CI"] = []
topics["STORE"] = []
topics["="] = topics["JPYTHON"]
text = java["DW"].split("private static void c()", 1)[0]
versions = re.findall(r'a\.add\(DW\.a\("([^"]+)", "([^"]+)", "([^"]+)"\)\);', text)
assert len(versions) == len({row[0] for row in versions}) == 45
for name, data in (("help", topics), ("apiver", versions)):
    dest = rust / f"cbus-cgate/src/{name}.json"
    dest.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n")
