"""Unauthenticated / free-tier flow — search & fetch with no API key.

With no stored key, no `KEENABLE_API_KEY`, and no `--api-key`, the CLI hits the
public endpoints (`/v1/{search,fetch}/public`, IP-based rate limits) and the
daemon starts with a bare HTTP client (no `X-API-Key` header). The rest of the
suite always authenticates, so this is the only coverage of the first-run,
never-logged-in path real users start on.

All calls use key=False (the conftest Runner also strips KEENABLE_API_KEY from
the env), so a fresh home means a genuinely unauthenticated request. Public
endpoints are IP-rate-limited, so each test tolerates a 429 carrying the
free-tier login hint instead of asserting results unconditionally.

Public endpoints also require the X-Keenable-Title header (the CLI sends it on
every request, logged server-side as app_title). A token-less call must
therefore never fail with "Missing app identifier" — if it does, the CLI has
stopped sending the header and the free-tier flow is broken, so the tests
assert against that error explicitly.
"""

import json
from pathlib import Path
from urllib.parse import urlparse

import pytest

from conftest import Runner, assert_pretty_on_stdout, requires_posix, results_of


def test_free_tier_search_hits_public_endpoint(kn_fresh):
    res = kn_fresh("search", "python tutorial", key=False)
    if res.code == 0:
        results_of(res.yaml())  # public search returns the normal results shape
    else:
        data = res.yaml()
        assert "error" in data
        # The CLI sends the mandatory X-Keenable-Title header, so the only
        # tolerated failure is an IP rate-limit — never a missing app identifier.
        assert data["error"] != "Missing app identifier", data
        # Unauthenticated 429 invites login to raise limits (the authenticated
        # wording is "switch accounts" instead).
        hint = data.get("hint", "")
        assert "keenable login" in hint
        assert "for a higher limit" in hint
        # A keyless 429 says where to get a key or credits, after the hint:
        # the API's link when it sends one (exact values: stub tests).
        url = urlparse(data["billing_url"])
        assert url.scheme == "https" and url.hostname, data["billing_url"]


def test_free_tier_bad_param_hint(kn_fresh):
    """A 400 tells the user to fix the request, never to log in."""
    res = kn_fresh("search", "x", "--max-results", "0", key=False)
    data = res.yaml()
    # IP rate-limited; the 429 hint is covered above. (Told apart by the hint,
    # not the code: binaries before per-kind exit codes exit 1 for both.)
    if "for a higher limit" in data.get("hint", ""):
        assert res.code == 4, res.code
        return
    assert res.code == 8  # invalid request
    assert '"max_results"' in data["message"]
    assert "retrying unchanged fails" in data["hint"]
    assert "keenable login" not in data["hint"]
    assert data["request_id"]


def test_free_tier_session_id(kn_fresh):
    for args in (("search", "rust async", "--max-results", "1"), ("fetch", "https://example.com")):
        res = kn_fresh(*args, "--session-id", "e2e-session", key=False)
        if res.code != 0:
            assert "for a higher limit" in res.yaml().get("hint", ""), res.out
            continue
        assert "error" not in res.yaml()


def test_free_tier_fetch_hits_public_endpoint(kn_fresh):
    res = kn_fresh("fetch", "https://example.com", key=False)
    if res.code == 0:
        assert res.yaml()["title"] == "Example Domain"
    else:
        data = res.yaml()
        assert "error" in data
        assert data["error"] != "Missing app identifier", data
        assert "keenable login" in data.get("hint", "")


def test_free_tier_fetch_live_is_max_age_zero(kn_fresh):
    res = kn_fresh("fetch", "https://example.com", "--max-age-hours", "0", key=False)
    if res.code == 0:
        assert res.yaml()["title"] == "Example Domain"
    else:
        assert "for a higher limit" in res.yaml().get("hint", ""), res.out


def test_free_tier_json_output(kn_fresh):
    for args, check in (
        (("search", "python tutorial", "--max-results", "2"), lambda d: results_of(d)),
        (("fetch", "https://example.com"), lambda d: d["title"] == "Example Domain"),
    ):
        res = kn_fresh(*args, "--json", key=False)
        data = res.json()
        if res.code != 0:
            # The JSON error carries the same hint as the YAML one.
            assert "for a higher limit" in data.get("hint", ""), res.out
            assert res.err.startswith("error: ")
            continue
        assert check(data), data
        assert res.err == ""


def test_free_tier_pretty_goes_to_stdout(kn_fresh):
    for args, expected in (
        (("search", "python tutorial", "--max-results", "2"), "http"),
        (("fetch", "https://example.com"), "Example Domain"),
    ):
        res = kn_fresh(*args, "-p", key=False)
        if res.code != 0:
            # Errors stay on stderr in pretty mode.
            assert res.code == 4, (res.code, res.err)
            assert res.out == ""
            continue
        assert_pretty_on_stdout(res)
        assert expected in res.out


@pytest.mark.offline
def test_free_tier_json_conflicts_with_pretty(kn_fresh):
    for args in (("search", "q"), ("fetch", "https://example.com")):
        res = kn_fresh(*args, "--json", "-p", key=False)
        assert res.code == 2, args
        assert res.out == ""


@pytest.mark.offline
def test_free_tier_refusal_in_json(kn_fresh):
    # Refused before any request: the same error object as YAML, as JSON.
    yaml_res = kn_fresh("fetch", "https://example.com", "--links", "5", key=False)
    json_res = kn_fresh("fetch", "https://example.com", "--links", "5", "--json", key=False)
    assert yaml_res.code == json_res.code == 2
    assert json_res.json() == yaml_res.yaml()
    assert json_res.err == yaml_res.err


@pytest.mark.parametrize("extra", [
    [f"https://e{i}.example.org" for i in range(10)],  # 11 URLs: over the keyless limit
    ["--schema", '{"type": "object"}'],
    ["--links", "5"],
    ["--images", "2"],
])
def test_free_tier_fetch_refuses_what_needs_a_key(kn_fresh, extra):
    # Refused before any request, so no rate limit can get in the way.
    res = kn_fresh("fetch", "https://example.com", *extra, key=False)
    assert res.code == 2
    data = res.yaml()
    assert data["error"] == "API key required"
    assert "keenable login" in data["hint"] and "--api-key" in data["hint"]


@requires_posix
def test_free_tier_daemon_starts_unauthenticated(short_home):
    """A keyless command still routes through the daemon, started bare."""
    kn = Runner(short_home)
    res = kn("search", "rust async patterns", key=False)
    keenable_dir = Path(short_home) / ".keenable"
    try:
        # Whether the request returns results or is rate-limited, the daemon is
        # spun up before the request, so its socket must exist either way.
        assert res.code in (0, 4), res.err  # 4: rate limited
        if res.code != 0:
            # On binaries before per-kind exit codes every failure is 1, so
            # check the error is the rate limit, not something unrelated.
            assert "for a higher limit" in res.yaml().get("hint", ""), res.out
        assert (keenable_dir / "daemon.sock").exists(), "unauthenticated daemon did not start"
        # The daemon ran bare: no API key was persisted. The CLI stores the
        # key in config.json (api_key); credentials.json holds only OAuth
        # device tokens, so it's the wrong file to prove "no key".
        config_file = keenable_dir / "config.json"
        if config_file.exists():
            assert not json.loads(config_file.read_text()).get("api_key")
    finally:
        # Shut the daemon down the way the CLI does — a socket handshake via
        # logout's kill_daemon() (no network) — rather than signaling the
        # pidfile PID, which the daemon module avoids due to PID reuse.
        kn("logout", key=False)
