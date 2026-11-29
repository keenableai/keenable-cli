"""`keenable status`: who the CLI calls the API as.

With a key it calls GET /v1/auth/user and GET /v1/billing (both free) and
reports the key's source, user, organization and balance; the key itself is
only ever shown masked. Without a key it makes no request and exits 0.
"""

import json
import time

import pytest

from conftest import API_KEY, Runner


@pytest.fixture
def home(tmp_path) -> Runner:
    """A per-test home with a fresh update-check cache, so the human output
    (which checks for updates) never waits on GitHub."""
    keen = tmp_path / ".keenable"
    keen.mkdir(parents=True, exist_ok=True)
    (keen / ".update_check").write_text(json.dumps({
        "last_check": int(time.time()),
        "latest_version": "0.0.0",
    }))
    return Runner(str(tmp_path))


def masked(key: str) -> str:
    return "keen_…" + key[-4:]


def test_status_json_with_a_key(home):
    res = home("status", "--json")
    assert res.code == 0, res.out + res.err
    data = res.json()
    assert data["authenticated"] is True
    assert data["key_source"] == "flag"
    assert data["key"] == masked(API_KEY)
    assert data["api_url"] == "https://api.keenable.ai"
    assert data["org"]["id"], data
    assert set(data["user"]) == {"email", "display_name"}
    # The balance can be briefly unreadable (a warning, still exit 0).
    if data["balance"] is not None:
        assert data["balance"]["currency"] == "usd"
        float(data["balance"]["available"])  # an exact decimal string
        assert data["billing_url"].startswith("https://")
    else:
        assert "could not read the balance" in res.err
    assert data["cli_version"]
    assert API_KEY not in res.out + res.err


def test_status_human_with_a_key(home):
    res = home("status")
    assert res.code == 0, res.err
    assert res.out == "", "status prints its text on stderr"
    assert "keenable status" in res.err
    assert "Logged in" in res.err
    assert f"Key: {masked(API_KEY)} (from --api-key)" in res.err
    assert "API: https://api.keenable.ai" in res.err
    assert API_KEY not in res.err


def test_status_after_login_reads_the_saved_key(home):
    res = home("login", "--api-key", API_KEY, key=False)
    assert res.code == 0, res.err
    res = home("status", "--json", key=False)
    assert res.code == 0, res.out + res.err
    data = res.json()
    assert data["authenticated"] is True
    assert data["key_source"] == "config"
    res = home("status", "--json", key=False, env={"KEENABLE_API_KEY": API_KEY})
    assert res.json()["key_source"] == "env"
    assert home("logout", key=False).code == 0


@pytest.mark.offline
def test_status_keyless(home):
    """An empty KEENABLE_HOME and no key: no request, exit 0."""
    res = home("status", "--json", key=False)
    assert res.code == 0, res.out + res.err
    data = res.json()
    assert data["authenticated"] is False
    assert data["key_source"] is None
    assert data["tier"] == "keyless"
    assert "keenable login" in data["hint"]

    res = home("status", key=False)
    assert res.code == 0, res.err
    assert res.out == ""
    assert "Not logged in" in res.err
    assert "keenable login" in res.err


def test_status_invalid_key_exits_3(home):
    res = home("status", "--json", "--api-key", "keen_invalid_e2e_0000000000000000", key=False)
    assert res.code == 3, res.out + res.err
    data = res.json()
    assert data["error"]
    assert "keenable login" in data["hint"]
    assert res.err.startswith("error: ")
    assert "keen_invalid_e2e_0000000000000000" not in res.out + res.err


@pytest.mark.offline
def test_status_invalid_api_url_is_a_json_error(home):
    res = home("status", "--json", key=False, env={"KEENABLE_API_URL": "http://example.com"})
    assert res.code == 1
    assert res.json()["error"] == "Invalid KEENABLE_API_URL"
