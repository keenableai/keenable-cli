"""T-41 — version, help tree, unknown subcommand."""

import re

import pytest

pytestmark = pytest.mark.offline


def test_version(kn):
    res = kn("--version", key=False)
    assert res.code == 0
    assert re.match(r"^keenable \d+\.\d+\.\d+", res.out)


def test_help_lists_subcommands(kn):
    res = kn("--help", key=False)
    assert res.code == 0
    for sub in ("login", "logout", "configure-mcp", "reset", "config", "search", "fetch"):
        assert sub in res.out, f"--help missing subcommand {sub}"


def test_subcommand_help(kn):
    res = kn("search", "--help", key=False)
    assert res.code == 0
    for flag in ("--mode", "--site", "--acquired-after", "--published-before", "--pretty", "--json",
                 "--api-key", "--session-id", "--objective"):
        assert flag in res.out, f"search --help missing {flag}"
    res = kn("fetch", "--help", key=False)
    assert res.code == 0
    for flag in ("--max-age-hours", "--prompt", "--max-chars", "--schema", "--links", "--images",
                 "--session-id", "--pretty", "--json", "--api-key"):
        assert flag in res.out, f"fetch --help missing {flag}"
    assert "--live" not in res.out
    res = kn("monitors", "--help", key=False)
    assert res.code == 0
    for flag in ("--pretty", "--json", "--api-key"):
        assert flag in res.out, f"monitors --help missing {flag}"


def test_unknown_subcommand(kn):
    # 0.1.15 exited 0 here; current clap exits 2.
    res = kn("frobnicate", key=False)
    assert res.code == 2
    assert "unrecognized subcommand 'frobnicate'" in res.err
