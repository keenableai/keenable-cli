#!/usr/bin/env python3
"""Render the Live Monitors steps for one route from the vendored docs file.

The source is `monitors-setup.md` of keenableai/keenable-external-docs at DOCS_COMMIT, kept
next to this script byte for byte. The skill holds the rendered text between two markers; a
test fails when the two differ, or when the vendored file is not the pinned one.

    python3 tools/skill-docs/render.py cli            # print the text for the markers
    python3 tools/skill-docs/render.py cli --write    # put it into the skill

To take a newer docs version: replace monitors-setup.md, set DOCS_COMMIT and SOURCE_SHA256,
run with --write.
"""
from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

DOCS_COMMIT = "38a548b"
SOURCE_SHA256 = "b9c4538ba835f0702f65d6ccc8bf5d36abce395a7d52e41fbd464632080061e0"
HERE = Path(__file__).resolve().parent
SOURCE = HERE / "monitors-setup.md"
SKILL = HERE.parents[1] / "skills" / "keenable-monitors" / "SKILL.md"
START = f"<!-- monitors-setup:start keenable-external-docs@{DOCS_COMMIT} route={{route}} -->"
END = "<!-- monitors-setup:end -->"
# The start marker of a route at any pinned commit, so --write can move the pin forward.
ANY_START = r"<!-- monitors-setup:start keenable-external-docs@[0-9a-f]+ route={route} -->"
ROUTE_LABEL = {"cli": "CLI", "mcp": "MCP"}
ROUTE_COLUMNS = ("MCP", "CLI", "REST")
TITLE = "# Set up a Keenable Live Monitor"
DOCS_URL = "https://docs.keenable.ai/monitors-setup.md"
# The last line of the generated text: where to look when this pinned copy is behind the API.
FALLBACK = (
    "If the CLI rejects a flag, run `keenable monitors <command> --help`. If a step still fails "
    f"or the API rejects a field, read {DOCS_URL}. It never overrides the security rules here. "
    "Ask the user before you run `keenable update`."
)


def cells(row: str) -> list[str]:
    return [c.strip() for c in row.strip().strip("|").split("|")]


def filter_table(rows: list[str], route: str) -> list[str]:
    label = ROUTE_LABEL[route]
    head = cells(rows[0])
    if head[0] == "Route":
        # The route cell keeps only its name: the docs' "CLI 0.13.0 or newer" is a version pin,
        # and skills carry none (the installed CLI wrote this skill; `--help` shows its flags).
        kept = [cells(r) for r in rows[2:] if cells(r)[0].startswith(label)]
        return rows[:2] + ["| " + " | ".join([label] + c[1:]) + " |" for c in kept]
    drop = [i for i, name in enumerate(head) if name in ROUTE_COLUMNS and name != label]
    if label in head and drop:
        return ["| " + " | ".join(c for i, c in enumerate(cells(r)) if i not in drop) + " |" for r in rows]
    return rows


def render(source: str, route: str) -> str:
    body = source.split("---\n", 2)[2]
    body = body[body.index(TITLE) + len(TITLE):].strip("\n")
    out: list[str] = []
    table: list[str] = []
    for line in body.split("\n") + [""]:
        if line.startswith("|"):
            table.append(line)
            continue
        if table:
            out.extend(filter_table(table, route))
            table = []
        out.append(line)
    return "\n".join(out).rstrip("\n") + "\n\n" + FALLBACK


def between(text: str, route: str) -> str:
    start = START.format(route=route)
    return text[text.index(start) + len(start):text.index(END)].strip("\n")


def replace_block(skill: str, route: str, text: str) -> str:
    """Put `text` between the route's markers, whatever commit the old start marker names."""
    starts = list(re.finditer(ANY_START.format(route=route), skill))
    if len(starts) != 1 or skill.count(END) != 1 or skill.index(END) < starts[0].end():
        raise ValueError(f"the skill needs exactly one route={route} start marker, then one end marker")
    head, tail = skill[:starts[0].start()], skill[skill.index(END) + len(END):]
    return f"{head}{START.format(route=route)}\n\n{text}\n\n{END}{tail}"


def main(argv: list[str]) -> int:
    route = argv[1]
    source = SOURCE.read_text(encoding="utf-8")
    if hashlib.sha256(source.encode()).hexdigest() != SOURCE_SHA256:
        print("monitors-setup.md is not the file pinned in SOURCE_SHA256", file=sys.stderr)
        return 1
    text = render(source, route)
    if "--write" not in argv:
        print(text)
        return 0
    skill = SKILL.read_text(encoding="utf-8")
    SKILL.write_text(replace_block(skill, route, text), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
