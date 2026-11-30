"""configure-mcp functional tests — local config-file manipulation, no API.

configure-mcp doesn't take --api-key; with no stored key it configures for the
free tier (no network call). Each test runs under an isolated KEENABLE_HOME
(the `mcp` fixture) with fake client config dirs, then asserts the exact
mutations the command makes to each client's config.

A client is "detected" when the parent dir of its config path exists (Claude
Code: ~/.claude or ~/.claude.json), so the tests create those dirs to opt a
client in. All commands run with key=False (configure-mcp has no --api-key
flag) and --yes (skip the interactive confirmation).
"""

import json
from pathlib import Path

import pytest

from conftest import API_KEY, MCP_PUBLIC_URL, MCP_URL


def read_json(path: Path) -> dict:
    return json.loads(path.read_text())


def cursor_cfg(home: Path) -> Path:
    return home / ".cursor" / "mcp.json"


# ── Adding the entry ────────────────────────────────────────────────


@pytest.mark.offline
def test_configure_cursor_adds_entry(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()  # makes Cursor "detected"

    res = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert res.code == 0, res.err

    entry = read_json(cursor_cfg(home))["mcpServers"]["keenable"]
    assert entry["url"] == MCP_URL
    assert "type" not in entry  # cursor-agent ignores "streamable-http"
    assert "headers" not in entry  # free tier → no API key embedded


@pytest.mark.offline
def test_configure_cursor_updates_an_old_streamable_http_entry(mcp):
    # CLI 0.11.0 and older wrote "type": "streamable-http", which Cursor
    # doesn't load: status mode flags it and configuring rewrites it.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    cursor_cfg(home).write_text(json.dumps({
        "mcpServers": {"keenable": {"url": MCP_URL, "type": "streamable-http"}}
    }))

    status = mcp("configure-mcp", key=False)
    assert "Outdated transport type" in status.err, status.err

    res = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert res.code == 0, res.err
    assert read_json(cursor_cfg(home))["mcpServers"]["keenable"] == {"url": MCP_URL}
    assert "Outdated transport type" not in mcp("configure-mcp", key=False).err


@pytest.mark.offline
def test_configure_is_idempotent(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()

    assert mcp("configure-mcp", "--cursor", "--yes", key=False).code == 0
    first = cursor_cfg(home).read_text()

    res = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert res.code == 0
    assert cursor_cfg(home).read_text() == first  # second run is a no-op
    assert "already configured" in res.err.lower()


@pytest.mark.offline
def test_configure_preserves_unrelated_mcp(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    cursor_cfg(home).write_text(json.dumps({
        "mcpServers": {"filesystem": {"command": "npx", "args": ["server-filesystem"]}}
    }))

    assert mcp("configure-mcp", "--cursor", "--yes", key=False).code == 0

    servers = read_json(cursor_cfg(home))["mcpServers"]
    assert "keenable" in servers
    assert servers["filesystem"]["command"] == "npx"  # untouched


@pytest.mark.offline
def test_configure_removes_duplicate_keenable_entries(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    # A differently-named entry that points at Keenable's URL is a duplicate.
    cursor_cfg(home).write_text(json.dumps({
        "mcpServers": {"old-keen": {"url": MCP_URL, "type": "streamable-http"}}
    }))

    res = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert res.code == 0, res.err

    servers = read_json(cursor_cfg(home))["mcpServers"]
    assert "keenable" in servers
    assert "old-keen" not in servers  # collapsed into the canonical entry


# ── Per-client formats ──────────────────────────────────────────────


@pytest.mark.offline
def test_configure_claude_code_disables_standard_tools(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()  # detect Claude Code

    res = mcp("configure-mcp", "--claude-code", "--yes", key=False)
    assert res.code == 0, res.err

    entry = read_json(home / ".claude.json")["mcpServers"]["keenable"]
    assert entry["url"] == MCP_URL and entry["type"] == "http"

    # Claude Code reads denies from ~/.claude/settings.json.
    deny = read_json(home / ".claude" / "settings.json")["permissions"]["deny"]
    assert "WebSearch" in deny and "WebFetch" in deny


@pytest.mark.offline
def test_configure_codex_writes_toml(mcp):
    home = Path(mcp.home)
    (home / ".codex").mkdir()

    res = mcp("configure-mcp", "--codex", "--yes", key=False)
    assert res.code == 0, res.err

    text = (home / ".codex" / "config.toml").read_text()
    assert "[mcp_servers.keenable]" in text
    # Keyless Codex gets /mcp-public (no OAuth discovery), and no key header.
    assert f'url = "{MCP_PUBLIC_URL}"' in text
    assert "http_headers" not in text

    # Re-running leaves one entry, and reset removes it.
    res = mcp("configure-mcp", "--codex", "--yes", key=False)
    assert res.code == 0, res.err
    assert (home / ".codex" / "config.toml").read_text().count("[mcp_servers.keenable]") == 1
    res = mcp("reset", "--codex", "--yes", key=False)
    assert res.code == 0, res.err
    assert "keenable" not in (home / ".codex" / "config.toml").read_text()


@pytest.mark.offline
def test_configure_devin_writes_url_entry(mcp):
    home = Path(mcp.home)
    devin_dir = home / ".config" / "devin"
    devin_dir.mkdir(parents=True)  # detect Devin Desktop
    devin_cfg = devin_dir / "mcp_config.json"
    # A differently-named entry pointing at Keenable is a duplicate.
    devin_cfg.write_text(json.dumps({
        "mcpServers": {
            "old-keen": {"serverUrl": MCP_URL},
            "github": {"command": "npx", "args": ["server-github"]},
        }
    }))

    res = mcp("configure-mcp", "--devin", "--yes", key=False)
    assert res.code == 0, res.err

    servers = read_json(devin_cfg)["mcpServers"]
    # Devin Desktop: URL under "url", no transport type; keyless uses /mcp-public.
    assert servers["keenable"] == {"url": MCP_PUBLIC_URL}
    assert "old-keen" not in servers
    assert servers["github"]["command"] == "npx"
    # The legacy Windsurf file is a separate client and stays untouched.
    assert not (home / ".codeium").exists()

    # Status mode lists it; reset removes the entry and keeps the rest.
    res = mcp("configure-mcp", key=False)
    assert res.code == 0, res.err
    assert "Devin Desktop" in res.err
    res = mcp("reset", "--devin", "--yes", key=False)
    assert res.code == 0, res.err
    servers = read_json(devin_cfg).get("mcpServers", {})
    assert "keenable" not in servers
    assert servers["github"]["command"] == "npx"


@pytest.mark.offline
def test_reset_devin_removes_a_renamed_keenable_entry(mcp):
    home = Path(mcp.home)
    devin_dir = home / ".config" / "devin"
    devin_dir.mkdir(parents=True)
    devin_cfg = devin_dir / "mcp_config.json"
    # Only a differently named entry points at Keenable.
    devin_cfg.write_text(json.dumps({
        "mcpServers": {
            "old-keen": {"url": MCP_URL},
            "github": {"command": "npx", "args": ["server-github"]},
        }
    }))

    res = mcp("reset", "--devin", "--yes", key=False)
    assert res.code == 0, res.err
    servers = read_json(devin_cfg)["mcpServers"]
    assert "old-keen" not in servers
    assert servers["github"]["command"] == "npx"


@pytest.mark.offline
def test_configure_windsurf_keeps_legacy_path(mcp):
    home = Path(mcp.home)
    (home / ".codeium" / "windsurf").mkdir(parents=True)

    res = mcp("configure-mcp", "--windsurf", "--yes", key=False)
    assert res.code == 0, res.err

    entry = read_json(home / ".codeium" / "windsurf" / "mcp_config.json")["mcpServers"]["keenable"]
    assert entry == {"serverUrl": MCP_URL}
    assert not (home / ".config" / "devin").exists()


@pytest.mark.offline
def test_configure_all_detected_clients(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    (home / ".codex").mkdir()
    (home / ".config" / "devin").mkdir(parents=True)
    (home / ".codeium" / "windsurf").mkdir(parents=True)

    res = mcp("configure-mcp", "--all", "--yes", key=False)
    assert res.code == 0, res.err

    assert "keenable" in read_json(cursor_cfg(home))["mcpServers"]
    devin = read_json(home / ".config" / "devin" / "mcp_config.json")
    assert devin["mcpServers"]["keenable"]["url"] == MCP_PUBLIC_URL
    windsurf = read_json(home / ".codeium" / "windsurf" / "mcp_config.json")
    assert windsurf["mcpServers"]["keenable"]["serverUrl"] == MCP_URL
    assert "[mcp_servers.keenable]" in (home / ".codex" / "config.toml").read_text()


# ── API key embedding (uses the live API for the pre-flight check) ───


@pytest.mark.skipif(not API_KEY, reason="needs KEENABLE_API_KEY for the authenticated path")
def test_configure_embeds_stored_api_key(mcp):
    """With a logged-in key, the entry carries it as an X-API-Key header.

    login --api-key and configure-mcp's pre-flight both validate the key
    against the live API, so this one exercises the authenticated path.
    """
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    assert mcp("login", "--api-key", API_KEY, key=False).code == 0

    res = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert res.code == 0, res.err

    entry = read_json(cursor_cfg(home))["mcpServers"]["keenable"]
    assert entry["headers"]["X-API-Key"] == API_KEY


# ── --verify (one live search against production) ───────────────────


def assert_keyless_verify_ok(res):
    """A keyless verify search passes, or hits the shared-IP rate limit of
    the public endpoint (exit 1 with the keyless 429 hint): the CI runner's
    IP can be out of quota. Success is covered deterministically in
    tests/tls_proxy.rs."""
    if res.code == 1 and "for a higher limit" in res.err:
        assert "Verify: search failed" in res.err, res.err
        return
    assert res.code == 0, res.err
    assert "Verify: search ok (" in res.err
    assert " ms)" in res.err


def test_configure_verify_runs_a_search_after_configuring(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()

    res = mcp("configure-mcp", "--cursor", "--yes", "--verify", key=False)
    assert "keenable" in read_json(cursor_cfg(home))["mcpServers"]
    assert_keyless_verify_ok(res)


def test_configure_verify_alone_configures_nothing(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()

    res = mcp("configure-mcp", "--verify", key=False)
    assert not cursor_cfg(home).exists()
    assert_keyless_verify_ok(res)


@pytest.mark.skipif(not API_KEY, reason="needs KEENABLE_API_KEY for the authenticated path")
def test_configure_verify_uses_the_stored_key(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    assert mcp("login", "--api-key", API_KEY, key=False).code == 0

    res = mcp("configure-mcp", "--cursor", "--yes", "--verify", key=False)
    assert res.code == 0, res.err
    assert "API key is valid" in res.err
    assert "Verify: search ok" in res.err


def test_configure_verify_alone_fails_on_a_rejected_stored_key(mcp):
    """Alone, --verify rewrites nothing, so clients configured earlier still
    send the stored key: a key the API rejects fails verify (exit 1, with the
    `keenable login` fix) instead of passing with a keyless search."""
    home = Path(mcp.home)
    keen = home / ".keenable"
    keen.mkdir(exist_ok=True)
    (keen / "config.json").write_text(json.dumps({"api_key": "keen_e2e_revoked_key"}))

    res = mcp("configure-mcp", "--verify", key=False)
    assert res.code == 1, res.err
    assert "Stored API key is invalid" in res.err
    assert "Verify: search failed" in res.err
    assert "Verify: search ok" not in res.err
    assert "keenable login" in res.err


@pytest.mark.offline
def test_configure_verify_failure_exits_1(mcp, tmp_path):
    """A verify search that can't be sent (here: an unusable SSL_CERT_FILE)
    fails configure-mcp after the clients were configured."""
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    bad = tmp_path / "bad.pem"
    bad.write_text("not a certificate\n")

    res = mcp("configure-mcp", "--cursor", "--yes", "--verify", key=False,
              env={"SSL_CERT_FILE": str(bad)})
    assert res.code == 1, res.err
    assert "Configuration complete" in res.err
    assert "Verify: search failed" in res.err
    assert "Invalid SSL_CERT_FILE" in res.err
    assert cursor_cfg(home).exists()


# ── Error / guard paths ─────────────────────────────────────────────


@pytest.mark.offline
def test_configure_no_detected_client_errors(mcp):
    # No client dirs created → nothing detected to configure.
    res = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert res.code == 1
    assert "no matching clients" in res.err.lower()


@pytest.mark.offline
def test_configure_without_yes_non_tty_exits(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    # No --yes and stdin is not a terminal (DEVNULL) → fail fast, don't hang.
    res = mcp("configure-mcp", "--cursor", key=False)
    assert res.code == 1
    assert "--yes" in res.err or "not a terminal" in res.err.lower()


# ── KEENABLE_YES (headless agents, CI) ──────────────────────────────


@pytest.mark.offline
@pytest.mark.parametrize("value", ["1", "TRUE", "yes", "On"])
def test_keenable_yes_configures_without_a_terminal(mcp, value):
    """KEENABLE_YES acts as --yes: with stdin not a terminal, every detected
    client is configured without the prompt."""
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    (home / ".codex").mkdir()

    res = mcp("configure-mcp", "--all", key=False, env={"KEENABLE_YES": value})
    assert res.code == 0, res.err

    assert "keenable" in read_json(cursor_cfg(home))["mcpServers"]
    assert "[mcp_servers.keenable]" in (home / ".codex" / "config.toml").read_text()
    assert "warning:" not in res.err


@pytest.mark.offline
@pytest.mark.parametrize("value,warns", [("0", False), ("", False), ("maybe", True)])
def test_keenable_yes_off_still_refuses_without_a_terminal(mcp, value, warns):
    """Off, empty or unrecognized: still the non-terminal refusal (it writes
    the user's client configs), whose hint names both ways to skip it. Only
    an unrecognized value warns."""
    home = Path(mcp.home)
    (home / ".cursor").mkdir()

    res = mcp("configure-mcp", "--cursor", key=False, env={"KEENABLE_YES": value})
    assert res.code == 1, res.err
    assert "not a terminal" in res.err.lower()
    assert "--yes" in res.err and "KEENABLE_YES=1" in res.err
    assert ('warning: ignoring KEENABLE_YES="maybe"' in res.err) == warns, res.err
    assert not cursor_cfg(home).exists()


@pytest.mark.offline
@pytest.mark.parametrize("cmd", ["configure-mcp", "reset"])
def test_keenable_yes_is_not_read_without_a_prompt(mcp, cmd):
    """Status-only runs ask nothing, so an unrecognized KEENABLE_YES there
    prints no warning (it warns only where it would skip a prompt)."""
    (Path(mcp.home) / ".cursor").mkdir()

    res = mcp(cmd, key=False, env={"KEENABLE_YES": "maybe"})
    assert res.code == 0, res.err
    assert "warning:" not in res.err, res.err


@pytest.mark.offline
def test_keenable_yes_is_not_read_when_yes_is_given(mcp):
    """--yes already skips the prompt: the variable is never read."""
    home = Path(mcp.home)
    (home / ".cursor").mkdir()

    res = mcp("configure-mcp", "--cursor", "--yes", key=False, env={"KEENABLE_YES": "maybe"})
    assert res.code == 0, res.err
    assert "warning:" not in res.err, res.err
    assert "keenable" in read_json(cursor_cfg(home))["mcpServers"]


@pytest.mark.offline
def test_saved_dont_ask_again_configures_without_a_terminal(mcp):
    """Choosing "Proceed and don't ask again" is remembered (skip_setup_confirmation):
    configure-mcp then runs without a terminal and without --yes."""
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    (home / ".keenable").mkdir(exist_ok=True)
    (home / ".keenable" / "config.json").write_text(
        json.dumps({"skip_setup_confirmation": True})
    )

    res = mcp("configure-mcp", "--cursor", key=False)
    assert res.code == 0, res.err
    assert "keenable" in read_json(cursor_cfg(home))["mcpServers"]
