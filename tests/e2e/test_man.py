"""`keenable man [--dir DIR]` (hidden): man pages from the clap definition.

Local only (no API call, no key). Rendering with `man` runs only where
`man` is installed (and on POSIX), and is skipped otherwise.
"""

import os
import re
import subprocess

import pytest
from conftest import needs, requires_posix

pytestmark = pytest.mark.offline

SUBCOMMAND_PAGES = (
    "keenable-search.1",
    "keenable-fetch.1",
    "keenable-monitors.1",
    "keenable-monitors-create.1",
    "keenable-config-set.1",
    "keenable-completion.1",
    "keenable-status.1",
    "keenable-docs.1",
    "keenable-doctor.1",
)


def test_man_prints_the_top_level_page(kn):
    res = kn("man", key=False)
    assert res.code == 0, res.err
    assert res.err == "", "man prints nothing but the page (no update notice)"
    # roff: the apostrophe preamble, then the title line.
    assert ".TH keenable 1" in res.out
    th = next(line for line in res.out.splitlines() if not line.startswith((".ie", ".el")))
    assert th.startswith(".TH "), th
    for section in ("NAME", "SYNOPSIS", "OPTIONS", "SUBCOMMANDS"):
        assert f".SH {section}" in res.out
    for sub in ("search", "fetch", "monitors", "completion"):
        assert f"keenable\\-{sub}(1)" in res.out
    assert "Run the background daemon" not in res.out
    assert ".SH VERSION" not in res.out


def test_man_dir_writes_one_page_per_subcommand(kn, tmp_path):
    out = tmp_path / "pages" / "man1"  # created if missing
    res = kn("man", "--dir", str(out), key=False)
    assert res.code == 0, res.err
    assert res.out == ""
    names = sorted(p.name for p in out.iterdir())
    assert "keenable.1" in names
    for page in SUBCOMMAND_PAGES:
        assert page in names, f"no {page} in {names}"
    for hidden in ("keenable-daemon.1", "keenable-man.1"):
        assert hidden not in names
    assert not [n for n in names if n.endswith("-help.1")], names
    top = (out / "keenable.1").read_text(encoding="utf-8")
    assert top == kn("man", key=False).out, "--dir writes the same keenable.1 that stdout gets"


def test_man_dir_that_is_a_file_fails(kn, tmp_path):
    blocker = tmp_path / "not-a-dir"
    blocker.write_text("x", encoding="utf-8")
    res = kn("man", "--dir", str(blocker), key=False)
    assert res.code == 1
    assert "Could not write man pages" in res.err


def _render(man, *args):
    """`man ARGS` as plain text: no pager, fixed width, overstrike removed
    (macOS man keeps the bold/underline backspaces when piped)."""
    env = {**os.environ, "MANWIDTH": "100", "MANPAGER": "cat", "PAGER": "cat"}
    res = subprocess.run([man, *args], capture_output=True, text=True, env=env)
    return res.returncode, re.sub(r".\x08", "", res.stdout), res.stderr


@requires_posix
def test_man_renders_every_page(kn, tmp_path):
    man = needs("man")
    out = tmp_path / "man" / "man1"
    assert kn("man", "--dir", str(out), key=False).code == 0
    pages = sorted(p.name for p in out.iterdir())
    for page in ("keenable.1", *SUBCOMMAND_PAGES):
        assert page in pages, f"no {page} in {pages}"
    rendered = {}
    for page in pages:
        # An absolute path, not `man -l` (macOS man has no -l): both man-db
        # and macOS read a name with a slash as a file.
        code, text, err = _render(man, str((out / page).resolve()))
        assert code == 0, f"{page}: {err}"
        assert "NAME" in text and "SYNOPSIS" in text, f"{page}:\n{text}"
        rendered[page] = text
    assert "keenable-search" in rendered["keenable-search.1"]
    assert "--max-results" in rendered["keenable-search.1"]
    assert "<URL>..." in rendered["keenable-fetch.1"], "the synopsis says fetch takes several URLs"
    # Lookup by name, as the README shows it for an unpacked archive.
    code, text, err = _render(man, "-M", str((tmp_path / "man").resolve()), "keenable-fetch")
    assert code == 0, err
    assert "keenable-fetch" in text, text
    assert re.search(r"--max-chars\s+<MAX_CHARS>", text), text
