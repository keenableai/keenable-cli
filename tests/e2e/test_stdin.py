"""`-` reads the search query or the fetch URLs from stdin."""

import os
import subprocess
from urllib.parse import urlparse

import pytest

from conftest import EXAMPLE_BODY, SEARCH_QUERY, requires_posix, results_of


def test_search_query_from_stdin(kn):
    res = kn("search", "-", input=f"  {SEARCH_QUERY}\n")
    assert res.code == 0, res.err
    data = res.yaml()
    assert data["query"] == SEARCH_QUERY
    assert results_of(data)


def test_search_stdin_lines_are_joined(kn):
    words = SEARCH_QUERY.split()
    res = kn("search", "-", input="\r\n".join(words) + "\r\n")
    assert res.code == 0, res.err
    assert res.yaml()["query"] == " ".join(words)


def test_fetch_urls_from_stdin(kn):
    res = kn(
        "fetch", "-",
        input="# reading list\nhttps://example.com\n\n  https://example.org  \n",
    )
    assert res.code == 0, res.err
    results = res.yaml()["results"]
    assert len(results) == 2
    assert results[0]["title"] == "Example Domain"
    assert EXAMPLE_BODY in results[0]["content"]


def test_fetch_dash_keeps_its_position_among_urls(kn):
    res = kn("fetch", "https://example.com", "-", input="https://example.org\n")
    assert res.code == 0, res.err
    urls = [r["url"] for r in res.yaml()["results"]]
    assert len(urls) == 2
    assert [urlparse(u).hostname for u in urls] == ["example.com", "example.org"]


def test_keyless_fetch_from_stdin_takes_one_url(kn_fresh):
    res = kn_fresh("fetch", "-", key=False, input="https://example.com\n")
    # The public endpoint is IP-rate-limited: a 429 (exit 4) still shows
    # the one stdin URL went out keyless; tests/api_url.rs checks the body.
    if res.code == 4:
        hint = res.yaml().get("hint", "")
        # 0.9.0 reads "for a higher limit"; 0.8.0 "increase your limits".
        assert "for a higher limit" in hint or "increase your limits" in hint, res.out
        return
    assert res.code == 0, res.err
    assert res.yaml()["title"] == "Example Domain"


# --- usage errors: exit 2 before any request (no key needed) ---

@pytest.mark.offline
@pytest.mark.parametrize("stdin", ["", " \n\t\r\n"])
def test_search_empty_stdin_exits_2(kn_fresh, stdin):
    res = kn_fresh("search", "-", key=False, input=stdin)
    assert res.code == 2
    assert "pipe in a non-empty query or pass it as an argument" in res.err
    assert res.out == ""


@pytest.mark.offline
def test_fetch_empty_stdin_exits_2(kn_fresh):
    res = kn_fresh("fetch", "-", key=False, input="\n# only a comment\n")
    assert res.code == 2
    assert "no URLs to fetch" in res.err
    assert res.out == ""


@pytest.mark.offline
def test_fetch_21_urls_from_stdin_exits_2(kn_fresh):
    urls = "".join(f"https://example.com/{i}\n" for i in range(21))
    res = kn_fresh("fetch", "-", key=False, input=urls)
    assert res.code == 2
    assert "at most 20" in res.err
    assert res.out == ""


@pytest.mark.offline
def test_fetch_argv_urls_count_toward_the_limit(kn_fresh):
    urls = "".join(f"https://example.com/{i}\n" for i in range(20))
    res = kn_fresh("fetch", "https://example.org", "-", key=False, input=urls)
    assert res.code == 2
    assert "more than 20 with the ones read from stdin" in res.err


@pytest.mark.offline
@requires_posix
def test_fetch_stops_reading_an_endless_stdin_at_the_21st_url(kn_fresh):
    # `yes` never ends: the CLI must refuse the 21st URL, not wait for EOF.
    proc = subprocess.run(
        f"yes https://example.com/ | '{kn_fresh.bin}' fetch -",
        shell=True, capture_output=True, timeout=30,
        env={**os.environ, "HOME": kn_fresh.home, "KEENABLE_HOME": kn_fresh.home},
    )
    assert proc.returncode == 2, proc.stderr
    assert b"at most 20 per call" in proc.stderr


@pytest.mark.offline
def test_argv_url_errors_come_before_the_api_url_check(kn_fresh):
    urls = [f"https://example.com/{i}" for i in range(21)]
    env = {"KEENABLE_API_URL": "not a url"}
    res = kn_fresh("fetch", *urls, key=False, env=env)
    assert res.code == 2, res.err
    assert "too many URLs: 21" in res.err
    assert res.out == ""
    res = kn_fresh("fetch", "-", "-", key=False, env=env, input="https://example.com\n")
    assert res.code == 2, res.err
    assert "only once" in res.err


@pytest.mark.offline
def test_fetch_dash_twice_exits_2(kn_fresh):
    res = kn_fresh("fetch", "-", "-", key=False, input="https://example.com\n")
    assert res.code == 2
    assert "only once" in res.err


@pytest.mark.offline
@pytest.mark.parametrize("args", [["search", "-"], ["fetch", "-"]])
def test_stdin_that_is_not_utf8_exits_2(kn_fresh, args):
    proc = subprocess.run(
        [kn_fresh.bin, *args], input=b"\xff\xfe r\x00u\x00",
        capture_output=True, timeout=30,
        env={**os.environ, "HOME": kn_fresh.home, "KEENABLE_HOME": kn_fresh.home},
    )
    assert proc.returncode == 2, proc.stderr
    assert b"could not read stdin" in proc.stderr
    assert proc.stdout == b""


@pytest.mark.offline
def test_stdin_over_the_byte_limit_exits_2(kn_fresh):
    proc = subprocess.run(
        [kn_fresh.bin, "fetch", "-"], input=b"#" * (1024 * 1024 + 1),
        capture_output=True, timeout=30,
        env={**os.environ, "HOME": kn_fresh.home, "KEENABLE_HOME": kn_fresh.home},
    )
    assert proc.returncode == 2, proc.stderr
    assert b"stdin is larger than 1024 KiB" in proc.stderr


@pytest.mark.offline
@requires_posix
@pytest.mark.parametrize("args", [["search", "-"], ["fetch", "-"]])
def test_dash_with_a_terminal_on_stdin_exits_2_without_waiting(kn_fresh, args):
    import pty

    leader, follower = pty.openpty()
    try:
        proc = subprocess.run(
            [kn_fresh.bin, *args], stdin=follower, capture_output=True, timeout=30,
            env={**os.environ, "HOME": kn_fresh.home, "KEENABLE_HOME": kn_fresh.home},
        )
    finally:
        os.close(follower)
        os.close(leader)
    assert proc.returncode == 2, proc.stderr
    assert b"stdin is a terminal" in proc.stderr
    assert proc.stdout == b""
