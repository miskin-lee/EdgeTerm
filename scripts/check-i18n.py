#!/usr/bin/env python3
"""Translation key gate.

Checks that every literal key passed through the i18n helpers in the GPUI
crate has a non-empty translation in every built-in locale, that `{name}`
placeholders match between a key and its translation, and that locale files
contain no duplicate JSON keys.
"""

from __future__ import annotations

import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SRC = ROOT / "crates" / "edgeterm-gpui" / "src"
LOCALES = ROOT / "crates" / "edgeterm-gpui" / "locales"

CALL_RE = re.compile(
    r'\.(?:tr|tr_args|tr_format)\(\s*"((?:[^"\\]|\\.)*)"'
    r'|translate\(\s*"[A-Za-z-]+"\s*,\s*"((?:[^"\\]|\\.)*)"'
)
PLACEHOLDER_RE = re.compile(r"\{[A-Za-z_][A-Za-z0-9_]*\}")


def decode(raw: str) -> str:
    return json.loads('"' + raw + '"')


def strip_comments(source: str) -> str:
    source = re.sub(r"//[^\n]*", "", source)
    return re.sub(r"/\*.*?\*/", "", source, flags=re.DOTALL)


def collect_keys() -> dict[str, list[str]]:
    keys: dict[str, list[str]] = {}
    for path in sorted(SRC.glob("*.rs")):
        source = strip_comments(path.read_text(encoding="utf-8"))
        for lineno, line in enumerate(source.splitlines(), 1):
            for match in CALL_RE.finditer(line):
                raw = match.group(1) if match.group(1) is not None else match.group(2)
                keys.setdefault(decode(raw), []).append(f"{path.name}:{lineno}")
    return keys


def load_locale(path: pathlib.Path) -> dict[str, str]:
    duplicates: list[str] = []

    def hook(pairs):
        seen = set()
        for key, _ in pairs:
            if key in seen:
                duplicates.append(key)
            seen.add(key)
        return dict(pairs)

    data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=hook)
    messages = data.get("messages", data)
    if not isinstance(messages, dict):
        raise ValueError("locale must be a JSON object")
    for key in duplicates:
        print(f"{path.name}: duplicate key {key!r}")
    return messages


def main() -> int:
    failures: list[str] = []
    keys = collect_keys()

    for locale_path in sorted(LOCALES.glob("*.json")):
        messages = load_locale(locale_path)
        for key, places in keys.items():
            if key not in messages:
                failures.append(
                    f"{locale_path.name}: missing key {key!r} (used at {', '.join(places)})"
                )
                continue
            value = messages[key]
            if not isinstance(value, str) or not value.strip():
                failures.append(f"{locale_path.name}: empty translation for {key!r}")
                continue
            key_ph = sorted(set(PLACEHOLDER_RE.findall(key)))
            value_ph = sorted(set(PLACEHOLDER_RE.findall(value)))
            if key_ph != value_ph:
                failures.append(
                    f"{locale_path.name}: placeholder mismatch for {key!r}: "
                    f"{key_ph} != {value_ph}"
                )

    if failures:
        for failure in failures:
            print(failure)
        print(f"\n{len(failures)} translation key problem(s) found")
        return 1
    print(f"i18n: {len(keys)} keys verified across built-in locales")
    return 0


if __name__ == "__main__":
    sys.exit(main())
