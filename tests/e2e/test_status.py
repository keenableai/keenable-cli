"""`keenable status`: who the CLI calls the API as.

With a key it calls GET /v1/auth/user and GET /v1/billing (both free) and
reports the key's source, user, organization and balance; the key itself is
only ever shown masked. Without a key it calls no Keenable API and exits 0.
"""

import time

import pytest

from conftest import API_KEY, Runner


@pytest.fixture
def home(kn_offline) -> Runner:
    """A per-test home with a fresh update-check cache, so the human output
    (which checks for updates) never waits on GitHub."""
    return kn_offline


def masked(key: str) -> str:
    return "keen_…" + key[-4:]


def status_json(home):
    """`status --json`, retried once if the balance is briefly unreadable
    (a transient billing failure is a warning, not an error)."""
    res = home("status", "--json")
    if res.code == 0 and res.json()["balance"] is None:
        time.sleep(5)
        res = home("status", "--json")
    return res


def test_status_json_with_a_key(home):
    res = status_json(home)
    assert res.code == 0, res.out + res.err
    data = res.json()
    assert data["authenticated"] is True
    assert data["key_source"] == "env"
    assert data["key"] == masked(API_KEY)
    assert data["api_url"] == "https://api.keenable.ai"
    assert data["org"]["id"], data
    assert set(data["user"]) == {"email", "display_name"}
    # The live billing integration must work: a balance every time.
    assert data["balance"] is not None, res.err
    assert data["balance"]["currency"] == "usd"
    float(data["balance"]["available"])  # an exact decimal string
    assert data["billing_url"].startswith("https://")
    assert data["cli_version"]
    assert API_KEY not in res.out + res.err


def test_status_human_with_a_key(home):
    res = home("status")
    assert res.code == 0, res.err
    # The report on stdout, the header on stderr.
    assert "keenable status" in res.err
    assert "Logged in" in res.out
    assert f"Key: {masked(API_KEY)} (from KEENABLE_API_KEY)" in res.out
    assert "API: https://api.keenable.ai" in res.out
    assert API_KEY not in res.out + res.err


def test_status_after_login_reads_the_saved_key(home):
    res = home("login", "--api-key", "-", key=False, input=API_KEY + "\n")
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
    assert "API: https://api.keenable.ai" in res.out
    assert "Not logged in" in res.err
    assert "keenable login" in res.err


def test_status_invalid_key_exits_3(home):
    res = home("status", "--json", key=False, env={"KEENABLE_API_KEY": "keen_invalid_e2e_0000000000000000"})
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
