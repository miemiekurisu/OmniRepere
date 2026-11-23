#!/usr/bin/env python3
"""Regenerate crates/ps-text/src/ts_characters.rs from the vendored OpenCC table.

Source table: third_party/opencc/TSCharacters.txt (Apache-2.0, see
third_party/opencc/LICENSE). The vendored copy marks rare inferred simplified
forms with "@tofu-risk" by listing the traditional character first, so
"first value wins" keeps those entries as identity and they are skipped.

Usage (from repository root):
    python tools/ps-text/gen_ts_characters.py            # write the table
    python tools/ps-text/gen_ts_characters.py --check    # verify it is current
"""

from __future__ import annotations

import argparse
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
SOURCE = ROOT / "third_party" / "opencc" / "TSCharacters.txt"
TARGET = ROOT / "crates" / "ps-text" / "src" / "ts_characters.rs"

HEADER = """//! GENERATED from OpenCC TSCharacters.txt (Apache-2.0).
//! Source: third_party/opencc/TSCharacters.txt
//! Do not edit by hand; regenerate with tools/ps-text/gen_ts_characters.py.

/// Traditional -> Simplified single-character table, sorted by key for
/// binary search. Multi-value entries keep their first (canonical) value.
pub(crate) const TS_CHARACTERS: &[(char, char)] = &[
"""


def load_pairs() -> list[tuple[str, str]]:
    pairs: dict[str, str] = {}
    for raw in SOURCE.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        key, values = raw.split("\t")
        key = key.strip()
        if len(key) != 1:
            raise SystemExit(f"unexpected multi-codepoint key: {key!r}")
        first = values.split()[0]
        if len(first) != 1:
            raise SystemExit(f"unexpected multi-codepoint value: {first!r}")
        if first == key:
            # Identity mapping carries no information for folding.
            continue
        pairs[key] = first
    return sorted(pairs.items(), key=lambda item: ord(item[0]))


def render(pairs: list[tuple[str, str]]) -> str:
    body = "".join(
        f"    ('\\u{{{ord(key):x}}}', '\\u{{{ord(value):x}}}'),\n" for key, value in pairs
    )
    return HEADER + body + "];\n"


def normalized(text: str) -> str:
    # The repo runs with core.autocrlf=true, so compare modulo line endings.
    return text.replace("\r\n", "\n").rstrip("\n")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="fail if the table is stale")
    args = parser.parse_args()

    rendered = render(load_pairs())
    if args.check:
        current = TARGET.read_text(encoding="utf-8")
        if normalized(current) != normalized(rendered):
            print(f"{TARGET} is stale; run tools/ps-text/gen_ts_characters.py", file=sys.stderr)
            return 1
        print(f"{TARGET} is up to date")
        return 0

    TARGET.write_text(rendered, encoding="utf-8", newline="\n")
    print(f"wrote {TARGET}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())