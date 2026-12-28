#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Keep the shared Vue / Rust catalog in sync without loading user data."""
from collections import Counter
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
problems = []


def unique(pairs):
    for name, count in Counter(k for k, _ in pairs).items():
        if count != 1:
            problems.append(f"Duplicate translation key {name!r}")
    return dict(pairs)


catalog = json.loads((ROOT / "locales/en.json").read_text(encoding="utf-8"), object_pairs_hook=unique)
for key, english in catalog.items():
    if not isinstance(english, str) or not english.strip():
        problems.append(f"Missing English text for {key!r}")
        continue
    if key != "简体中文" and re.search(r"[\u4e00-\u9fff]", english):
        problems.append(f"Untranslated English text for {key!r}")
    if sorted(re.findall(r"{[^}]*}", key)) != sorted(re.findall(r"{[^}]*}", english)):
        problems.append(f"Placeholder mismatch for {key!r}")

# Check literals (including the multi-line terminal help). Rust's build script
# separately compiles both sides of each format invocation.
rust = re.compile(r'(?:\btr(?:f!)?\(\s*|\bconst HELP: &str = )("(?:[^"\\]|\\.)*")')
vue = re.compile(r"""\bt\(\s*('(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*")""")
checked = set()
for folder in ("core/src", "desktop/src", "tui/src", "frontend/src"):
    for path in (ROOT / folder).rglob("*"):
        if path.suffix not in (".rs", ".vue", ".ts") or path.name == "tests.rs":
            continue
        source = path.read_text(encoding="utf-8")
        pattern = rust if path.suffix == ".rs" else vue
        for match in pattern.finditer(source):
            literal = match[1]
            message = literal[1:-1].replace(r"\n", "\n").replace(r"\'", "'").replace(r'\"', '"')
            if re.search(r"[\u4e00-\u9fff]", message):
                checked.add(message)
                if message not in catalog:
                    line = source.count("\n", 0, match.start()) + 1
                    problems.append(f"{path.relative_to(ROOT)}:{line}: {message!r} missing")

if problems:
    sys.exit("\n".join(problems))
print(f"{len(catalog)} English translations. Verified {len(checked)} literal messages and all placeholders.")
