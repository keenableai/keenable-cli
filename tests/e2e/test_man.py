"""`keenable man [--dir DIR]` (hidden): man pages from the clap definition.

Local only (no API call, no key). Rendering with `man -l` runs only where
`man` is installed (and on POSIX), and is skipped otherwise.
"""

import os
import shutil
import subprocess

import pytest

pytestmark = pytest.mark.offline

SUBCOMMAND_PAGES = (
    "keenable-search.1",
    "keenable-fetch.1",
    "keenable-monitors.1",
    "keenable-monitors-create.1",
    "keenable-config-set.1",
    "keenable-completion.1",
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


@pytest.mark.skipif(os.name != "posix", reason="man runs on POSIX only")
def test_man_renders_the_pages(kn, tmp_path):
    man = shutil.which("man")
    if not man:
        pytest.skip("man is not installed")
    out = tmp_path / "man1"
    assert kn("man", "--dir", str(out), key=False).code == 0
    env = {**os.environ, "MANWIDTH": "100", "MANPAGER": "cat", "PAGER": "cat"}
    for page in ("keenable.1", *SUBCOMMAND_PAGES):
        res = subprocess.run(
            [man, "-l", str(out / page)], capture_output=True, text=True, env=env
        )
        if res.returncode != 0 and "invalid option" in res.stderr:
            pytest.skip("this man has no -l (local file) option")
        assert res.returncode == 0, f"{page}: {res.stderr}"
        assert "NAME" in res.stdout and "SYNOPSIS" in res.stdout, f"{page}:\n{res.stdout}"
    rendered = subprocess.run(
        [man, "-l", str(out / "keenable-search.1")], capture_output=True, text=True, env=env
    ).stdout
    assert "keenable-search" in rendered
    assert "--max-results" in rendered
