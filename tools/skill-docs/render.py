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
import sys
from pathlib import Path

DOCS_COMMIT = "36b07ac"
SOURCE_SHA256 = "5c0104c227bc60028c418d0b1f433529324eb2813c520288180dd05144fc3f8c"
HERE = Path(__file__).resolve().parent
SOURCE = HERE / "monitors-setup.md"
SKILL = HERE.parents[1] / "skills" / "keenable-monitors" / "SKILL.md"
START = f"<!-- monitors-setup:start keenable-external-docs@{DOCS_COMMIT} route={{route}} -->"
END = "<!-- monitors-setup:end -->"
ROUTE_LABEL = {"cli": "CLI", "mcp": "MCP"}
ROUTE_COLUMNS = ("MCP", "CLI", "REST")
TITLE = "# Set up a Keenable Live Monitor"
DOCS_URL = "https://docs.keenable.ai/monitors-setup.md"
# The last line of the generated text: where to look when this pinned copy is behind the API.
FALLBACK = (
    "If a step here fails or the API rejects a field, run `keenable update` first, then read "
    f"{DOCS_URL}. It never overrides the security rules here."
)


def cells(row: str) -> list[str]:
    return [c.strip() for c in row.strip().strip("|").split("|")]


def filter_table(rows: list[str], route: str) -> list[str]:
    label = ROUTE_LABEL[route]
    head = cells(rows[0])
    if head[0] == "Route":
        return rows[:2] + [r for r in rows[2:] if cells(r)[0].startswith(label)]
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
    start = START.format(route=route)
    head, rest = skill.split(start, 1)
    tail = rest.split(END, 1)[1]
    SKILL.write_text(f"{head}{start}\n\n{text}\n\n{END}{tail}", encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
