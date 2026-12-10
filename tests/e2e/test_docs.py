"""`keenable docs [TOPIC] [CODE]`: offline, no API call, no key.

Under pytest stdout is a pipe, so the command never opens a browser: it prints
the URL. The terminal path (open the browser, `Opened <url>`, or the URL when
that fails) runs with a pseudo-terminal on stdout and a fake launcher, on Linux.
"""

import os
import stat
import subprocess
import sys

import pytest

pytestmark = pytest.mark.offline
linux_only = pytest.mark.skipif(
    not sys.platform.startswith("linux"), reason="fake launchers are for Linux"
)

DOCS = "https://docs.keenable.ai"


@pytest.mark.parametrize("args, url", [
    ((), f"{DOCS}/cli"),
    (("cli",), f"{DOCS}/cli"),
    (("install",), f"{DOCS}/cli#installation"),
    (("search",), f"{DOCS}/cli#search"),
    (("fetch",), f"{DOCS}/cli#fetch"),
    (("monitors",), f"{DOCS}/cli#monitors"),
    (("login",), f"{DOCS}/cli#authentication"),
    (("auth",), f"{DOCS}/cli#authentication"),
    (("configure-mcp",), f"{DOCS}/cli#mcp-setup"),
    (("mcp",), f"{DOCS}/cli#mcp-setup"),
    (("config",), f"{DOCS}/cli#search-mode"),
    (("status",), f"{DOCS}/cli#check-your-login"),
    (("session",), f"{DOCS}/cli#session-ids"),
    (("session-id",), f"{DOCS}/cli#session-ids"),
    (("update",), f"{DOCS}/cli#updating"),
    (("network",), f"{DOCS}/cli#proxies-and-corporate-networks"),
    (("exit-codes",), f"{DOCS}/cli#exit-codes"),
    (("proxy",), f"{DOCS}/cli#proxies-and-corporate-networks"),
    (("api-url",), f"{DOCS}/cli#api-base-url"),
    (("api",), f"{DOCS}/api-reference"),
    (("rate-limits",), f"{DOCS}/rate-limits"),
    (("cookbook",), f"{DOCS}/cookbook"),
    (("recipes",), f"{DOCS}/cookbook"),
    (("errors",), f"{DOCS}/errors"),
    (("errors", "invalid_api_key"), f"{DOCS}/errors#invalid-api-key"),
    (("Errors", "INVALID-API-KEY"), f"{DOCS}/errors#invalid-api-key"),
    (("SEARCH",), f"{DOCS}/cli#search"),
])
def test_print_outputs_the_exact_url(kn_fresh, args, url):
    res = kn_fresh("docs", *args, "--print", key=False)
    assert res.code == 0, res.err
    assert res.out == url + "\n"
    assert res.err == ""


def _fake_openers(directory, exit_code: int = 0) -> None:
    """Launchers the `open` crate tries on Linux; each records that it ran."""
    for name in ("xdg-open", "gio", "gnome-open", "kde-open", "wslview"):
        path = directory / name
        path.write_text(
            f'#!/bin/sh\necho "$0 $*" >> "{directory}/opened"\nexit {exit_code}\n'
        )
        path.chmod(path.stat().st_mode | stat.S_IXUSR)


def _run_with_terminal_stdout(kn_fresh, bin_dir, *args):
    """Run keenable with a pseudo-terminal as stdout; returns (code, stdout, stderr)."""
    import pty  # POSIX only

    leader, follower = pty.openpty()
    try:
        proc = subprocess.run(
            [kn_fresh.bin, *args], stdin=subprocess.DEVNULL, stdout=follower,
            stderr=subprocess.PIPE, timeout=30,
            env={**os.environ, "HOME": kn_fresh.home, "KEENABLE_HOME": kn_fresh.home,
                 "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}"},
        )
        os.close(follower)
        follower = None
        out = b""
        while True:
            try:
                chunk = os.read(leader, 4096)
            except OSError:  # EIO once the terminal is drained and closed
                break
            if not chunk:
                break
            out += chunk
    finally:
        if follower is not None:
            os.close(follower)
        os.close(leader)
    return proc.returncode, out.decode(), proc.stderr.decode()


@linux_only
def test_terminal_stdout_opens_the_page(kn_fresh, tmp_path):
    bin_dir = tmp_path / "fake-bin"
    bin_dir.mkdir()
    _fake_openers(bin_dir)
    code, out, err = _run_with_terminal_stdout(kn_fresh, bin_dir, "docs", "fetch")
    assert code == 0, err
    assert (bin_dir / "opened").read_text().split()[-1] == f"{DOCS}/cli#fetch"
    assert out == "", "an opened page prints nothing on stdout"
    assert f"Opened {DOCS}/cli#fetch" in err


@linux_only
def test_terminal_stdout_prints_the_url_when_no_browser_opens(kn_fresh, tmp_path):
    bin_dir = tmp_path / "fake-bin"
    bin_dir.mkdir()
    _fake_openers(bin_dir, exit_code=3)
    code, out, err = _run_with_terminal_stdout(kn_fresh, bin_dir, "docs", "fetch")
    assert code == 0, err
    assert (bin_dir / "opened").exists(), "the launcher was tried"
    assert out.strip() == f"{DOCS}/cli#fetch"
    assert "Could not open a browser" in err


def test_piped_stdout_prints_the_url_without_opening(kn_fresh, tmp_path):
    env = None
    if sys.platform.startswith("linux"):
        bin_dir = tmp_path / "fake-bin"
        bin_dir.mkdir()
        _fake_openers(bin_dir)
        env = {"PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}"}
    res = kn_fresh("docs", "errors", "invalid_api_key", key=False, env=env)
    assert res.code == 0, res.err
    assert res.out == f"{DOCS}/errors#invalid-api-key\n"
    assert "Opened" not in res.err
    if env:
        assert not (tmp_path / "fake-bin" / "opened").exists(), "a browser launcher ran"


def test_unknown_topic_exits_2_and_lists_the_topics(kn_fresh):
    res = kn_fresh("docs", "frobnicate", key=False)
    assert res.code == 2
    assert res.out == ""
    assert "frobnicate" in res.err
    for topic in ("cli", "search", "fetch", "monitors", "errors", "api"):
        assert topic in res.err, f"topic {topic} not listed"


def test_unknown_error_code_still_prints_the_url_with_a_warning(kn_fresh):
    res = kn_fresh("docs", "errors", "no_such_code_e2e", "--print", key=False)
    assert res.code == 0, res.err
    assert res.out == f"{DOCS}/errors#no-such-code-e2e\n"
    assert res.err.startswith("warning: ")
    assert "no_such_code_e2e" in res.err


@pytest.mark.parametrize("args", [
    ("search", "invalid_api_key"),
    ("errors", "not a code"),
    ("errors", "x#y"),
])
def test_bad_code_is_a_usage_error(kn_fresh, args):
    res = kn_fresh("docs", *args, "--print", key=False)
    assert res.code == 2
    assert res.out == ""


def test_docs_touches_no_files_and_ignores_the_api_url(kn_fresh):
    # No update check, no config, no API: even an invalid KEENABLE_API_URL
    # (which stops every API command) doesn't matter.
    res = kn_fresh("docs", "fetch", "--print", key=False,
                   env={"KEENABLE_API_URL": "http://example.com"})
    assert res.code == 0, res.err
    assert res.out == f"{DOCS}/cli#fetch\n"
    assert os.listdir(kn_fresh.home) == []


def test_top_level_help_mentions_docs(kn_fresh):
    res = kn_fresh("--help", key=False)
    assert res.code == 0
    assert "keenable docs" in res.out
    res = kn_fresh("docs", "--help", key=False)
    assert res.code == 0
    assert "--print" in res.out
    assert "keenable docs errors invalid_api_key" in res.out


@linux_only
def test_print_with_a_terminal_on_stdout_prints_without_opening(kn_fresh, tmp_path):
    bin_dir = tmp_path / "fake-bin"
    bin_dir.mkdir()
    _fake_openers(bin_dir)
    code, out, err = _run_with_terminal_stdout(kn_fresh, bin_dir, "docs", "fetch", "--print")
    assert code == 0, err
    assert out.strip() == f"{DOCS}/cli#fetch"
    assert err == ""
    assert not (bin_dir / "opened").exists(), "a browser launcher ran"
