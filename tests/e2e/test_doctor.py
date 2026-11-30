"""`keenable doctor`: local and remote health checks.

Each check is `{name, status: ok|warn|fail, message, fix?}`; `--json` prints
`{"ok": bool, "checks": [...]}` on stdout and the exit code is 1 when any
check failed. The remote checks are a keyless GET /v1/billing and, with a
key, GET /v1/auth/user (both free). Doctor writes no client config and
neither starts nor stops the daemon.

The bad-SSL_CERT_FILE and invalid-KEENABLE_API_URL cases send nothing to the
API. The client-config case reads fake configs under KEENABLE_HOME and checks
they are left as they were (the remote checks still run).
"""

import json
from pathlib import Path

import pytest

from conftest import API_KEY

CHECKS = [
    "cli_version",
    "api_url",
    "certificates",
    "proxy",
    "api_reachable",
    "api_key",
    "daemon",
    "mcp_clients",
]

PROXY_VARS = ("HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy",
              "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy")
CERT_VARS = ("SSL_CERT_FILE", "SSL_CERT_DIR")


def check(report: dict, name: str) -> dict:
    matches = [c for c in report["checks"] if c["name"] == name]
    assert len(matches) == 1, report
    return matches[0]


def assert_shape(report: dict) -> None:
    assert isinstance(report["ok"], bool)
    assert [c["name"] for c in report["checks"]] == CHECKS
    for c in report["checks"]:
        assert c["status"] in ("ok", "warn", "fail"), c
        assert isinstance(c["message"], str) and c["message"], c
        assert set(c) <= {"name", "status", "message", "fix", "clients"}, c
        if c["status"] == "ok":
            assert "fix" not in c, c
    assert report["ok"] == all(c["status"] != "fail" for c in report["checks"])


def test_doctor_keyless_in_an_empty_home(mcp):
    """No key, no clients, no daemon: only the free-tier warning."""
    res = mcp("doctor", "--json", key=False)
    assert res.code == 0, res.out + res.err
    report = res.json()
    assert_shape(report)
    assert report["ok"] is True
    assert check(report, "api_url")["message"] == "https://api.keenable.ai"
    assert check(report, "api_reachable")["status"] == "ok"
    key = check(report, "api_key")
    assert key["status"] == "warn"
    assert "free tier" in key["message"]
    assert "keenable login" in key["fix"]
    assert check(report, "daemon")["status"] == "ok"
    clients = check(report, "mcp_clients")
    assert clients["status"] == "ok"
    assert clients["clients"] == []
    # Read-only: no daemon was started.
    keen = Path(mcp.home) / ".keenable"
    assert not list(keen.glob("daemon*")), list(keen.iterdir())


def test_doctor_human_output_goes_to_stderr(mcp):
    res = mcp("doctor", key=False)
    assert res.code == 0, res.err
    assert res.out == ""
    assert "keenable doctor" in res.err
    assert "API reachable:" in res.err
    assert "API key: No API key" in res.err
    assert "keenable login" in res.err


def test_doctor_with_a_key(mcp):
    res = mcp("doctor", "--json")
    assert res.code == 0, res.out + res.err
    report = res.json()
    assert_shape(report)
    key = check(report, "api_key")
    assert key["status"] == "ok", key
    assert "Logged in" in key["message"]
    assert "keen_…" + API_KEY[-4:] in key["message"]
    assert "from --api-key" in key["message"]
    assert API_KEY not in res.out + res.err


def test_doctor_reads_the_saved_key(mcp):
    assert mcp("login", "--api-key", API_KEY, key=False).code == 0
    res = mcp("doctor", "--json", key=False)
    assert res.code == 0, res.out + res.err
    key = check(res.json(), "api_key")
    assert key["status"] == "ok", key
    assert "config.json" in key["message"]
    assert mcp("logout", key=False).code == 0


def test_doctor_invalid_key_fails(mcp):
    res = mcp("doctor", "--json", "--api-key", "keen_invalid_e2e_0000000000000000", key=False)
    assert res.code == 1, res.out + res.err
    report = res.json()
    assert report["ok"] is False
    key = check(report, "api_key")
    assert key["status"] == "fail"
    assert "keenable login" in key["fix"]
    assert "keen_invalid_e2e_0000000000000000" not in res.out + res.err


@pytest.mark.offline
def test_doctor_bad_ssl_cert_file_fails(mcp, tmp_path):
    bad = tmp_path / "bad.pem"
    bad.write_text("not a certificate\n")
    env = {name: None for name in PROXY_VARS + CERT_VARS}
    env["SSL_CERT_FILE"] = str(bad)
    res = mcp("doctor", "--json", key=False, env=env)
    assert res.code == 1, res.out + res.err
    report = res.json()
    assert_shape(report)
    certs = check(report, "certificates")
    assert certs["status"] == "fail"
    assert certs["message"].startswith("Invalid SSL_CERT_FILE")
    assert str(bad) in certs["message"]
    assert "SSL_CERT_FILE" in certs["fix"]
    assert check(report, "api_reachable")["status"] == "fail"
    assert "panicked" not in res.err

    res = mcp("doctor", key=False, env=env)
    assert res.code == 1
    assert "Invalid SSL_CERT_FILE" in res.err
    assert "checks failed" in res.err


@pytest.mark.offline
def test_doctor_invalid_api_url_is_a_failed_check(mcp):
    res = mcp("doctor", "--json", key=False, env={"KEENABLE_API_URL": "http://example.com"})
    assert res.code == 1, res.out + res.err
    report = res.json()
    assert_shape(report)
    url = check(report, "api_url")
    assert url["status"] == "fail"
    assert "KEENABLE_API_URL" in url["message"]
    assert "KEENABLE_API_URL" in url["fix"]
    for name in ("api_reachable", "api_key", "daemon"):
        assert check(report, name)["message"] == "Skipped: KEENABLE_API_URL is invalid"


def test_doctor_reports_client_configs_without_writing_them(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    cursor_cfg = home / ".cursor" / "mcp.json"
    cursor_cfg.write_text(json.dumps({"mcpServers": {
        "keenable": {"url": "https://api.keenable.ai/mcp", "type": "streamable-http"},
        "keenable-old": {"url": "https://api.keenable.ai/mcp"},
    }}))
    before = cursor_cfg.read_text()
    (home / ".codex").mkdir()  # detected, not configured

    res = mcp("doctor", "--json", key=False)
    assert res.code == 0, res.out + res.err
    clients = check(res.json(), "mcp_clients")
    assert clients["status"] == "warn"
    assert clients["fix"] == "Run `keenable configure-mcp --all`"
    by_name = {c["name"]: c for c in clients["clients"]}
    assert by_name["Cursor"] == {
        "name": "Cursor",
        "flag": "cursor",
        "configured": True,
        "issues": [
            "Outdated transport type: Cursor may not load this entry. Re-run configure-mcp to update it",
            "Duplicate entries: keenable-old",
        ],
    }
    assert by_name["Codex"]["configured"] is False
    assert cursor_cfg.read_text() == before
    assert not (home / ".codex" / "config.toml").exists()

    res = mcp("doctor", key=False)
    flat = " ".join(res.err.split())  # the issues share one wrapped line
    assert "Cursor: Outdated transport type: Cursor may not load this entry." in flat
    assert "Duplicate entries: keenable-old" in flat
    assert "Codex: not configured" in res.err
