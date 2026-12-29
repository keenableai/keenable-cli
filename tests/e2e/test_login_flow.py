"""Stored-login + daemon path — the flow real users actually take.

Everything else in the suite passes the key in KEENABLE_API_KEY, which skips
the daemon and goes direct HTTP. These tests run `keenable login --api-key` once, then exercise
search/fetch WITHOUT the flag, so the stored key is resolved from
config and requests go through the background daemon. Logout flips the same
commands to the public (free-tier) endpoints.
"""

import contextlib
import json
import os
import signal
from pathlib import Path

import pytest

from conftest import (
    API_KEY,
    SEARCH_QUERY as QUERY,
    Runner,
    requires_posix,
    search_results,
)


def _kill_daemon(home: str):
    pid_file = Path(home) / ".keenable" / "daemon.pid"
    if pid_file.exists():
        with contextlib.suppress(ValueError, OSError):
            os.kill(int(pid_file.read_text().strip()), signal.SIGTERM)


@pytest.fixture
def logged_in(short_home):
    kn = Runner(short_home)
    res = kn("login", "--api-key", "-", key=False, input=API_KEY + "\n")
    assert res.code == 0, res.err
    assert "API key saved" in res.err
    yield kn
    _kill_daemon(kn.home)


@requires_posix
def test_login_then_search_via_daemon(logged_in):
    assert search_results(logged_in, QUERY, key=False)

    keenable_dir = Path(logged_in.home) / ".keenable"
    assert (keenable_dir / "daemon.sock").exists(), "daemon did not start"

    # Second call reuses the same daemon (its whole point: connection reuse).
    pid = (keenable_dir / "daemon.pid").read_text().strip()
    assert logged_in("search", QUERY, key=False).code == 0
    assert (keenable_dir / "daemon.pid").read_text().strip() == pid


def test_login_then_fetch_via_daemon(logged_in):
    res = logged_in("fetch", "https://example.com", key=False)
    assert res.code == 0, res.out + res.err
    assert res.yaml()["title"] == "Example Domain"


def test_logout_clears_key_and_falls_back_to_public(logged_in):
    res = logged_in("logout", key=False)
    assert res.code == 0
    assert "Removed API key" in res.err

    config = json.loads((Path(logged_in.home) / ".keenable" / "config.json").read_text())
    assert config.get("api_key") is None  # logout nulls the key

    # Unauthenticated calls hit the public endpoints — IP rate-limited, so
    # accept either results or a rate-limit error carrying the login hint.
    res = logged_in("search", "test query", key=False)
    if res.code == 0:
        assert "results" in res.yaml()
    else:
        data = res.yaml()
        assert "error" in data
        # The CLI still sends X-Keenable-Title after logout, so the public call
        # must not be rejected for a missing app identifier (see test_free_tier).
        assert data["error"] != "Missing app identifier", data
        assert "keenable login" in data.get("hint", ""), data


def test_invalid_login_key_rejected_at_login(tmp_path):
    """Since 0.1.19, login --api-key validates the key up front and refuses
    to save one the server rejects."""
    kn = Runner(str(tmp_path))
    res = kn("login", "--api-key", "-", key=False, input="keen_bad_key\n")
    assert res.code == 1
    assert "invalid" in res.err.lower()
    cfg = Path(kn.home) / ".keenable" / "config.json"
    assert not cfg.exists() or "keen_bad_key" not in cfg.read_text()


# ── Two-step agent login (--non-interactive, then --complete) ───────────


def test_non_interactive_prints_the_code_as_json_and_exits(kn_fresh):
    """Step 1 against the live API: one JSON line, an https link, and the
    command that finishes the login. It never polls or waits."""
    kn = kn_fresh
    res = kn("login", "--non-interactive", key=False, timeout=30)
    assert res.code == 0, res.out + res.err
    data = res.json()
    assert data["browser_url"].startswith("https://"), data
    assert data["verification_code"], data
    assert isinstance(data["expires_in"], int) and data["expires_in"] > 0, data
    assert isinstance(data["interval"], int), data
    step = data["next_step"]
    assert step[:3] == ["keenable", "login", "--complete"], step
    assert len(step) == 9, step
    assert step[3] == "--attempt" and step[4], step
    assert step[5:7] == ["--interval", str(data["interval"])], step
    assert step[7] == "--expires-at" and int(step[8]) > 0, step
    # The device code redeems the key: it is in no argument and on neither
    # stream, only in a file that the user alone can read.
    assert "next_step" in res.err
    pending = Path(kn.home) / ".keenable" / "pending-login.json"
    saved = json.loads(pending.read_text())
    device_code = saved["device_code"]
    assert device_code and device_code not in res.out + res.err
    assert step[4] == saved["attempt"] != device_code
    if os.name == "posix":
        assert pending.stat().st_mode & 0o777 == 0o600
    # Nothing is saved until --complete.
    cfg = Path(kn.home) / ".keenable" / "config.json"
    assert not cfg.exists() or "api_key" not in json.loads(cfg.read_text())


def test_keenable_non_interactive_makes_login_print_the_code(kn_fresh):
    """KEENABLE_NON_INTERACTIVE=1: a plain `keenable login` is step 1."""
    kn = kn_fresh
    res = kn("login", key=False, timeout=30, env={"KEENABLE_NON_INTERACTIVE": "1"})
    assert res.code == 0, res.out + res.err
    data = res.json()
    assert data["browser_url"].startswith("https://"), data
    assert data["next_step"][:3] == ["keenable", "login", "--complete"], data


@pytest.mark.offline
def test_keenable_non_interactive_reports_a_bad_api_url_as_json(kn_offline):
    """Offline: under KEENABLE_NON_INTERACTIVE a plain `login` fails like
    --non-interactive, with one JSON line (the interactive flow prints no
    JSON)."""
    res = kn_offline(
        "login", key=False,
        env={"KEENABLE_NON_INTERACTIVE": "true",
             "KEENABLE_API_URL": "http://api.keenable.example"},
    )
    assert res.code == 1, res.out + res.err
    data = res.json()
    assert data["error"] == "Invalid KEENABLE_API_URL", data


def test_complete_with_a_bogus_code_fails_with_a_json_error(kn_fresh):
    kn = kn_fresh
    res = kn("login", "--complete", "keenable-cli-e2e-bogus-code", key=False, timeout=60)
    assert res.code == 1, res.out + res.err
    data = res.json()
    assert data["error"] == "Login failed", data
    assert data["message"], data
    assert "--non-interactive" in data["hint"], data
    assert "error: Login failed" in res.err
    cfg = Path(kn.home) / ".keenable" / "config.json"
    assert not cfg.exists() or "api_key" not in json.loads(cfg.read_text())


@pytest.mark.parametrize("args", [
    ("--non-interactive", "--api-key", "keen_x"),
    ("--complete", "dev", "--api-key", "keen_x"),
    ("--non-interactive", "--complete", "dev"),
])
@pytest.mark.offline
def test_agent_login_flags_conflict(kn_offline, args):
    """Offline: clap rejects the combination before any request (exit 2)."""
    res = kn_offline("login", *args, key=False)
    assert res.code == 2, res.out + res.err


@pytest.mark.offline
def test_agent_login_reports_a_bad_api_url_as_json(kn_offline):
    """Offline: an invalid KEENABLE_API_URL stops before any request, with
    the error as one JSON line like every other agent-login failure."""
    res = kn_offline(
        "login", "--complete", "dev", key=False,
        env={"KEENABLE_API_URL": "http://api.keenable.example"},
    )
    assert res.code == 1, res.out + res.err
    data = res.json()
    assert data["error"] == "Invalid KEENABLE_API_URL", data
    assert "KEENABLE_API_URL" in data["hint"], data


@pytest.mark.offline
def test_complete_options_need_complete(kn_offline):
    """Offline: --interval and --expires-at only go with --complete (exit 2)."""
    for args in (("--interval", "5"), ("--expires-at", "1")):
        res = kn_offline("login", *args, key=False)
        assert res.code == 2, res.out + res.err


@pytest.mark.offline
def test_complete_past_its_expiry_sends_nothing(kn_offline):
    """Offline: a code whose --expires-at has passed fails at once, as JSON,
    without a request (the API URL points nowhere reachable)."""
    res = kn_offline(
        "login", "--complete", "dev", "--expires-at", "1", key=False,
        env={"KEENABLE_API_URL": "http://127.0.0.1:9"},
    )
    assert res.code == 1, res.out + res.err
    data = res.json()
    assert data["message"] == "No approval before the device code expired.", data
    assert "--non-interactive" in data["hint"], data
