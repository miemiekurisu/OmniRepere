#!/usr/bin/env python3
"""Regenerate crates/ps-text/src/latin_fold.rs.

Rule: over Latin-1/Extended-A/Extended-B/Extended-Additional, lowercase the
character, apply NFKD and drop combining marks; keep the result when it is
non-empty and differs from the lowercase input. A small explicit table covers
characters whose canonical decomposition is identity (ligatures, stroked
letters) and one IPA letter that behaves like `i` for search.

Usage (from repository root):
    python tools/ps-text/gen_latin_fold.py            # write the table
    python tools/ps-text/gen_latin_fold.py --check    # verify it is current
"""

from __future__ import annotations

import argparse
import pathlib
import sys
import unicodedata

ROOT = pathlib.Path(__file__).resolve().parents[2]
TARGET = ROOT / "crates" / "ps-text" / "src" / "latin_fold.rs"

CODEPOINT_RANGES = (
    (0x00C0, 0x00FF),  # Latin-1 Supplement letters
    (0x0100, 0x017F),  # Latin Extended-A
    (0x0180, 0x024F),  # Latin Extended-B
    (0x1E00, 0x1EFF),  # Latin Extended Additional
)

# Characters whose NFKD decomposition is themselves but which users type as
# their plain latin expansion.
EXPLICIT = {
    "\u00df": "ss",
    "\u00e6": "ae",
    "\u0153": "oe",
    "\u00fe": "th",
    "\u00f0": "d",
    "\u00f8": "o",
    "\u0142": "l",
    "\u0111": "d",
    "\u0127": "h",
    "\u0131": "i",
    "\u0167": "t",
    "\u0140": "l",
    "\u014b": "n",
    "\u015f": "s",
    "\u0163": "t",
    "\u0268": "i",
}

HEADER = """//! GENERATED latin diacritic/ligature fold table (lowercase keys).
//! Built from Unicode NFKD over Latin-1 Supplement, Latin Extended-A/B
//! and Latin Extended Additional, plus explicit ligature expansions.
//! Regenerate with tools/ps-text/gen_latin_fold.py.

/// Lowercase latin char -> folded ASCII-ish key. Sorted by key.
pub(crate) const LATIN_FOLD: &[(char, &str)] = &[
"""


def build() -> list[tuple[str, str]]:
    table: dict[str, str] = {}
    for low, high in CODEPOINT_RANGES:
        for codepoint in range(low, high + 1):
            lower = chr(codepoint).lower()
            if len(lower) != 1:
                continue
            if lower in EXPLICIT:
                table[lower] = EXPLICIT[lower]
                continue
            stripped = "".join(
                ch for ch in unicodedata.normalize("NFKD", lower) if not unicodedata.combining(ch)
            )
            if stripped and stripped != lower:
                table[lower] = stripped
    return sorted(table.items(), key=lambda item: ord(item[0]))


def render(pairs: list[tuple[str, str]]) -> str:
    body = "".join(f'    (\'\\u{{{ord(key):x}}}\', "{value}"),\n' for key, value in pairs)
    return HEADER + body + "];\n"


def normalized(text: str) -> str:
    # The repo runs with core.autocrlf=true, so compare modulo line endings.
    return text.replace("\r\n", "\n").rstrip("\n")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true", help="fail if the table is stale")
    args = parser.parse_args()

    rendered = render(build())
    if args.check:
        current = TARGET.read_text(encoding="utf-8")
        if normalized(current) != normalized(rendered):
            print(f"{TARGET} is stale; run tools/ps-text/gen_latin_fold.py", file=sys.stderr)
            return 1
        print(f"{TARGET} is up to date")
        return 0

    TARGET.write_text(rendered, encoding="utf-8", newline="\n")
    print(f"wrote {TARGET}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())