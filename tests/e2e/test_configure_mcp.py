"""configure-mcp functional tests — local config-file manipulation, no API.

configure-mcp doesn't take --api-key; with no stored key it configures for the
free tier (no network call). Each test runs under an isolated KEENABLE_HOME
(the `mcp` fixture) with fake client config dirs, then asserts the exact
mutations the command makes to each client's config.

A client is "detected" when the parent dir of its config path exists (Claude
Code: ~/.claude or ~/.claude.json), so the tests create those dirs to opt a
client in. The app lookup is off under KEENABLE_HOME, so the clients installed
on the machine running the suite don't count. All commands run with key=False (configure-mcp has no --api-key
flag) and --yes (skip the interactive confirmation).
"""

import json
import shutil
from pathlib import Path

import pytest

from conftest import API_KEY, MCP_PUBLIC_URL, MCP_URL, requires_posix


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
    assert "type" not in entry  # cursor-agent ignores "streamable-http" (AL-090)
    assert "headers" not in entry  # free tier → no API key embedded


@pytest.mark.offline
def test_a_named_client_is_configured_before_its_folder_exists(mcp):
    # A fresh setup: the app is there, but has never run. Naming one missing
    # client next to a detected one used to skip it and exit 0.
    home = Path(mcp.home)
    (home / ".codex").mkdir()
    res = mcp("configure-mcp", "--cursor", "--codex", "--yes", key=False)
    assert res.code == 0, res.err
    assert "Grok Build was not found" in res.err and "Codex was not found" not in res.err, res.err
    assert read_json(cursor_cfg(home))["mcpServers"]["keenable"] == {"url": MCP_URL}
    assert (home / ".codex" / "config.toml").exists()


@pytest.mark.offline
def test_all_without_a_detected_client_fails_and_says_to_name_one(mcp):
    res = mcp("configure-mcp", "--all", "--yes", key=False)
    assert res.code == 1, res.err
    assert "keenable configure-mcp --cursor" in " ".join(res.err.split()), res.err
    assert not cursor_cfg(Path(mcp.home)).exists()
    status = mcp("configure-mcp", key=False)
    assert status.code == 0
    assert "keenable configure-mcp --cursor" in " ".join(status.err.split()), status.err


@pytest.mark.offline
def test_all_plus_a_named_client_configures_both(mcp):
    home = Path(mcp.home)
    (home / ".codex").mkdir()
    res = mcp("configure-mcp", "--all", "--cursor", "--yes", key=False)
    assert res.code == 0, res.err
    assert (home / ".codex" / "config.toml").exists() and cursor_cfg(home).exists()


def fresh_client(mcp, command: str, **env) -> dict:
    """Puts `command` on an otherwise empty PATH, and the env that turns the
    app lookup on (no KEENABLE_HOME; HOME isolates)."""
    # The binary under test may itself be a PATH lookup.
    mcp.bin = shutil.which(mcp.bin) or mcp.bin
    tool = Path(mcp.home) / "tools" / command
    tool.parent.mkdir()
    tool.write_text("#!/bin/sh\n")
    tool.chmod(0o755)
    # The npm launcher runs on node.
    if node := shutil.which("node"):
        (tool.parent / "node").symlink_to(node)
    unset = ("KEENABLE_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "XDG_CONFIG_HOME")
    return {**dict.fromkeys(unset), "PATH": str(tool.parent), **env}


@requires_posix
@pytest.mark.offline
def test_all_finds_an_installed_command_without_its_config_folder(mcp):
    # Claude Code has no desktop bundle that could be found instead on a Mac.
    env = fresh_client(mcp, "claude")
    res = mcp("configure-mcp", "--all", "--yes", key=False, env=env)
    assert res.code == 0, res.err
    entry = read_json(Path(mcp.home) / ".claude.json")["mcpServers"]["keenable"]
    assert entry["url"] == MCP_URL


@requires_posix
@pytest.mark.offline
def test_a_client_with_a_relocated_profile_is_not_set_up_silently(mcp, tmp_path):
    # Codex reads CODEX_HOME: a new ~/.codex would never be loaded.
    home = Path(mcp.home)
    env = fresh_client(mcp, "codex", CODEX_HOME=str(tmp_path / "work"))
    (home / ".cursor").mkdir()
    res = mcp("configure-mcp", "--all", "--yes", key=False, env=env)
    assert res.code == 0 and cursor_cfg(home).exists(), res.err
    assert "CODEX_HOME is set, so Codex reads another config" in " ".join(res.err.split()), res.err
    assert not (home / ".codex").exists()
    named = mcp("configure-mcp", "--codex", "--yes", key=False, env=env)
    assert "CODEX_HOME is set" in named.err, named.err


@requires_posix
@pytest.mark.offline
def test_a_set_claude_config_dir_keeps_the_builtin_tools(mcp):
    # Even set to ~/.claude, Claude Code reads the settings there but not
    # ~/.claude.json: denies without the entry would leave it no search.
    home = Path(mcp.home)
    env = fresh_client(mcp, "claude", CLAUDE_CONFIG_DIR=str(home / ".claude"))
    res = mcp("configure-mcp", "--claude-code", "--yes", key=False, env=env)
    assert res.code == 0 and "CLAUDE_CONFIG_DIR is set" in res.err, res.err
    assert not (home / ".claude" / "settings.json").exists()
    # Running it again would change nothing, so neither command offers it.
    status = mcp("configure-mcp", key=False, env=env)
    assert "CLAUDE_CONFIG_DIR is set" in status.err, status.err
    assert "--claude-code" not in status.err and "not disabled" not in status.err, status.err
    doctor = mcp("doctor", "--json", key=False, env={**env, "KEENABLE_API_URL": "http://example.com"})
    check = next(c for c in json.loads(doctor.out)["checks"] if c["name"] == "mcp_clients")
    assert "CLAUDE_CONFIG_DIR" in check["fix"] and "--claude-code" not in check["fix"], check


@pytest.mark.offline
@pytest.mark.parametrize("name", ["keenable", "my-search"])
def test_reset_after_an_older_setup_still_removes_its_deny(mcp, name):
    # Set up before ownership was recorded, or interrupted before it was.
    path = Path(mcp.home) / ".config" / "opencode" / "opencode.json"
    path.parent.mkdir(parents=True)
    entry = {"type": "remote", "url": MCP_URL}
    path.write_text(json.dumps({"mcp": {name: entry}, "permission": {"websearch": "deny"}}))
    for command in ("configure-mcp", "reset"):
        res = mcp(command, "--opencode", "--yes", key=False)
        assert res.code == 0, res.err
    assert "websearch" not in read_json(path).get("permission", {})


@pytest.mark.offline
@pytest.mark.parametrize("flag,file,own", [
    ("--claude-code", ".claude/settings.json", {"permissions": {"deny": ["WebSearch", "WebFetch"]}}),
    ("--opencode", ".config/opencode/opencode.json", {"permission": {"websearch": "deny"}}),
])
def test_reset_after_a_fresh_setup_keeps_the_users_own_denies(mcp, flag, file, own):
    path = Path(mcp.home) / file
    path.parent.mkdir(parents=True)
    path.write_text(json.dumps(own))
    for command in ("configure-mcp", "reset"):
        res = mcp(command, flag, "--yes", key=False)
        assert res.code == 0, res.err
    (key, value), = own.items()
    assert read_json(path)[key] == value


@pytest.mark.offline
@pytest.mark.parametrize("flag,folder,off", [
    ("--claude-code", ".claude", "Claude Code's built-in WebSearch and WebFetch are off"),
    ("--opencode", ".config/opencode", "OpenCode's built-in websearch is off"),
])
def test_configure_says_the_builtin_tools_are_off(mcp, flag, folder, off):
    (Path(mcp.home) / folder).mkdir(parents=True)
    kept = mcp("configure-mcp", flag, "--yes", "--keep-builtin-tools", key=False)
    assert kept.code == 0 and off not in " ".join(kept.err.split()), kept.err
    res = mcp("configure-mcp", flag, "--yes", key=False)
    assert res.code == 0, res.err
    assert off in " ".join(res.err.split()), res.err
    # Each command whole on its own line, and following them gives both.
    lines = [line.strip() for line in res.err.splitlines()]
    undo = [f"keenable reset {flag}", f"keenable configure-mcp {flag} --keep-builtin-tools"]
    for command in undo:
        assert command in lines, res.err
        assert mcp(*command.split()[1:], "--yes", key=False).code == 0
    assert "kept on (--keep-builtin-tools)" in mcp("configure-mcp", key=False).err


@requires_posix
@pytest.mark.offline
def test_tools_turned_off_are_named_when_adding_keenable_fails(mcp):
    # ~/.claude/settings.json is written before ~/.claude.json, whose write
    # fails here: a link to a path under a plain file.
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    (home / "blocker").write_text("")
    (home / ".claude.json").symlink_to(home / "blocker" / "claude.json")
    res = mcp("configure-mcp", "--claude-code", "--yes", key=False)
    assert res.code == 1, res.err
    text = " ".join(res.err.split())
    assert "WebSearch and WebFetch are off, although its setup did not finish" in text, res.err
    assert "keenable reset --claude-code" in [line.strip() for line in res.err.splitlines()]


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


# An invalid KEENABLE_API_URL makes doctor skip every live check, so these
# runs stay offline. Keyless configure-mcp status mode sends no request.
NO_API = {"KEENABLE_API_URL": "http://example.com"}


def mcp_clients_check(mcp) -> dict:
    res = mcp("doctor", "--json", key=False, env=NO_API)
    return [c for c in res.json()["checks"] if c["name"] == "mcp_clients"][0]


def client_issues(mcp, flag: str) -> list:
    return {c["flag"]: c for c in mcp_clients_check(mcp)["clients"]}[flag]["issues"]


def cursor_issues(mcp) -> list:
    return client_issues(mcp, "cursor")


@pytest.mark.offline
def test_streamable_http_cursor_entry_is_an_issue_until_rewritten(mcp):
    # CLI 0.14.0 and earlier wrote "type": "streamable-http", which
    # cursor-agent ignores (AL-090): status and doctor must not call it healthy.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    cursor_cfg(home).write_text(json.dumps({
        "mcpServers": {"keenable": {"url": MCP_URL, "type": "streamable-http"}}
    }))

    issues = cursor_issues(mcp)
    assert any('"streamable-http"' in i and "keenable configure-mcp --cursor" in i for i in issues), issues
    status = mcp("configure-mcp", key=False)
    assert '"streamable-http"' in status.err, status.err
    assert "keenable configure-mcp --cursor" in status.err, status.err

    assert mcp("configure-mcp", "--cursor", "--yes", key=False).code == 0
    entry = read_json(cursor_cfg(home))["mcpServers"]["keenable"]
    assert entry == {"url": MCP_URL}
    assert cursor_issues(mcp) == []
    assert "streamable-http" not in mcp("configure-mcp", key=False).err


@pytest.mark.offline
def test_an_explicit_http_type_is_healthy_for_cursor(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    cursor_cfg(home).write_text(json.dumps({
        "mcpServers": {"keenable": {"url": MCP_URL, "type": "http"}}
    }))
    assert cursor_issues(mcp) == []


@pytest.mark.offline
def test_an_unknown_type_is_reported_without_its_value(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    cursor_cfg(home).write_text(json.dumps({
        "mcpServers": {"keenable": {"url": MCP_URL, "type": {"X-API-Key": "keen_SENTINEL0000"}}}
    }))
    issues = cursor_issues(mcp)
    assert any("Transport type invalid" in i for i in issues), issues
    assert "SENTINEL" not in json.dumps(issues)
    assert "SENTINEL" not in mcp("configure-mcp", key=False).err


@pytest.mark.offline
def test_streamable_http_is_healthy_for_claude_code(mcp):
    # Claude Code documents "streamable-http" as an alias of "http".
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0
    cfg = read_json(home / ".claude.json")
    cfg["mcpServers"]["keenable"]["type"] = "streamable-http"
    (home / ".claude.json").write_text(json.dumps(cfg))
    assert client_issues(mcp, "claude-code") == []
    assert "Transport type" not in mcp("configure-mcp", key=False).err


@pytest.mark.offline
def test_a_cursor_sibling_with_streamable_http_stays_an_issue_after_repair(mcp):
    # cursor-agent drops the whole file when any entry has "streamable-http"
    # (forum.cursor.com/t/158521/5): repairing Keenable's entry isn't enough,
    # and configure-mcp never rewrites another server's entry.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    other = {"url": "https://example.com/mcp", "type": "streamable-http"}
    cursor_cfg(home).write_text(json.dumps({"mcpServers": {
        "keenable": {"url": MCP_URL, "type": "streamable-http"},
        "other": other,
    }}))
    configured = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert configured.code == 0, configured.err
    assert 'set "type" on other to "http"' in configured.err, configured.err
    servers = read_json(cursor_cfg(home))["mcpServers"]
    assert servers["keenable"] == {"url": MCP_URL}
    assert servers["other"] == other

    issues = cursor_issues(mcp)
    assert len(issues) == 1 and "while other has a transport type it rejects" in issues[0], issues
    check = mcp_clients_check(mcp)
    assert check["status"] == "warn"
    assert 'set "type" on other to "http"' in check["fix"], check
    assert "configure-mcp" not in check["fix"], check
    status = mcp("configure-mcp", key=False)
    assert 'set "type" on other to "http"' in status.err, status.err

    servers["other"]["type"] = "http"
    cursor_cfg(home).write_text(json.dumps({"mcpServers": servers}))
    assert cursor_issues(mcp) == []


@pytest.mark.offline
def test_a_rejected_cursor_sibling_is_reported_before_keenable_is_configured(mcp):
    # Configuring alone won't make the file load: doctor and status say so
    # up front, with the install command and the hand edit. Any type but
    # http/sse/stdio counts, and an unknown one is never echoed.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    sentinel = "kn_sentinel_type_7q"
    cursor_cfg(home).write_text(json.dumps({"mcpServers": {
        "other": {"url": "https://example.com/mcp", "type": sentinel},
    }}))
    check = mcp_clients_check(mcp)
    cursor = {c["flag"]: c for c in check["clients"]}["cursor"]
    assert not cursor["configured"]
    assert any("while other has a transport type it rejects" in i for i in cursor["issues"]), cursor
    assert check["fix"].startswith("Run `keenable configure-mcp --cursor`"), check
    assert 'set "type" on other to "http" or "sse"' in check["fix"], check
    assert sentinel not in json.dumps(check)
    raw = mcp("configure-mcp", key=False).err
    assert sentinel not in raw
    status = " ".join(raw.split())
    assert "keenable configure-mcp --cursor" in status, status
    assert "while other has a transport type it rejects" in status, status


@pytest.mark.offline
def test_a_hand_edit_alone_offers_no_configure_command(mcp):
    # Cursor's only issue is another server's entry, and Claude Code keeps
    # its tools: status must not offer --all, which fixes neither and would
    # turn Claude Code's tools off.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--cursor", "--yes", "--keep-builtin-tools",
               key=False).code == 0
    cfg = read_json(cursor_cfg(home))
    cfg["mcpServers"]["other"] = {"url": "https://example.com/mcp", "type": "streamable-http"}
    cursor_cfg(home).write_text(json.dumps(cfg))

    status = mcp("configure-mcp", key=False).err
    assert 'set "type" on other to "http"' in " ".join(status.split()), status
    assert "--all" not in status, status
    check = mcp_clients_check(mcp)
    assert "configure-mcp" not in check["fix"], check


@pytest.mark.offline
def test_a_cursor_sibling_fix_follows_the_entry_shape(mcp):
    # Cursor takes "stdio" for a command and "http" / "sse" for a url: a
    # command entry typed "http" is rejected too, and the fix says "stdio".
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    cursor_cfg(home).write_text(json.dumps({"mcpServers": {
        "keenable": {"url": MCP_URL},
        "local": {"command": "some-mcp", "type": "http"},
        "remote": {"url": "https://example.com/mcp", "type": "stdio"},
        "fine": {"command": "other-mcp", "type": "stdio"},
    }}))
    check = mcp_clients_check(mcp)
    # Past the "In <config path>, " prefix: the path may hold any name.
    prefix = f"In {cursor_cfg(home)}, "
    # On Windows the CLI prints the end of the path with "/", str(Path) with "\\".
    assert check["fix"][:len(prefix)].replace("\\", "/") == prefix.replace("\\", "/"), check
    edits = check["fix"][len(prefix):]
    assert 'set "type" on local to "stdio"' in edits, check
    assert 'set "type" on remote to "http" or "sse"' in edits, check
    assert "fine" not in edits, check


@pytest.mark.offline
def test_another_search_mcp_alone_offers_no_configure_command(mcp):
    # Other search MCPs are only reported: configure-mcp never removes them,
    # so neither status mode nor doctor offers it as the fix.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    assert mcp("configure-mcp", "--cursor", "--yes", key=False).code == 0
    cfg = read_json(cursor_cfg(home))
    cfg["mcpServers"]["tavily"] = {"url": "https://mcp.tavily.com/mcp"}
    cursor_cfg(home).write_text(json.dumps(cfg))
    issues = cursor_issues(mcp)
    assert issues and all("tavily" in i.lower() for i in issues), issues
    check = mcp_clients_check(mcp)
    assert check["status"] == "warn" and "fix" not in check, check
    assert "keenable configure-mcp --" not in mcp("configure-mcp", key=False).err


@pytest.mark.offline
def test_each_repair_command_is_printed_on_a_line_of_its_own(mcp):
    # Two clients need work and one keeps its tools, so --all is out: each
    # command is printed whole on its own line, never wrapped.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--yes", "--keep-builtin-tools",
               key=False).code == 0
    cfg = read_json(home / ".claude.json")
    del cfg["mcpServers"]["keenable"]["type"]
    (home / ".claude.json").write_text(json.dumps(cfg))
    # doctor without the network (NO_API: an invalid base it only reports).
    for args, env in ((["configure-mcp"], None), (["doctor"], NO_API)):
        lines = [l.strip() for l in mcp(*args, key=False, env=env).err.splitlines()]
        assert "keenable configure-mcp --claude-code --keep-builtin-tools" in lines, (args, lines)
        assert "keenable configure-mcp --cursor" in lines, (args, lines)


@pytest.mark.offline
def test_the_transport_repair_keeps_builtin_tools_on(mcp):
    # The repair command keeps a recorded --keep-builtin-tools, so following
    # it fixes the entry without turning the built-in tools off.
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--yes", "--keep-builtin-tools",
               key=False).code == 0
    cfg = read_json(home / ".claude.json")
    del cfg["mcpServers"]["keenable"]["type"]
    (home / ".claude.json").write_text(json.dumps(cfg))

    repair = "keenable configure-mcp --claude-code --keep-builtin-tools"
    issues = client_issues(mcp, "claude-code")
    assert any("Transport type missing" in i and repair in i for i in issues), issues
    assert mcp_clients_check(mcp)["fix"] == f"Run `{repair}`"
    # doctor prints a lone command unwrapped too, on a line of its own.
    doctor = mcp("doctor", key=False, env=NO_API).err.splitlines()
    assert repair in [l.strip() for l in doctor], doctor
    # Status mode wraps the issue to the terminal width.
    assert repair in " ".join(mcp("configure-mcp", key=False).err.split())

    args = repair.split()[1:]
    assert mcp(*args, "--yes", key=False).code == 0
    assert read_json(home / ".claude.json")["mcpServers"]["keenable"]["type"] == "http"
    assert not (home / ".claude" / "settings.json").exists()
    assert client_issues(mcp, "claude-code") == []
    assert "kept on (--keep-builtin-tools)" in mcp("configure-mcp", key=False).err


@pytest.mark.offline
def test_entry_names_reach_the_terminal_without_control_characters(mcp):
    # Entry names come from the client's config: an escape sequence in one
    # must not reach the terminal, in status mode or while configuring.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    evil = "dup\x1b]0;pwned\x07"
    cursor_cfg(home).write_text(json.dumps({"mcpServers": {
        "keenable": {"url": MCP_URL},
        evil: {"url": MCP_URL},
        "tavily\x1b[31m": {"command": "npx"},
    }}))
    status = mcp("configure-mcp", key=False)
    assert "Duplicate entries: dup" in status.err, status.err
    configured = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert configured.code == 0, configured.err
    assert "Removed duplicate entries: dup" in configured.err, configured.err
    for res in (status, configured):
        assert "\x1b]" not in res.err and "\x07" not in res.err and "\x1b[31m" not in res.err, res.err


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
    assert mcp("login", "--api-key", "-", key=False, input=API_KEY + "\n").code == 0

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
    assert mcp("login", "--api-key", "-", key=False, input=API_KEY + "\n").code == 0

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


# ── Plan, change log, restoring allow lists, --keep-builtin-tools ───


def claude_project(home: Path, allow: list) -> Path:
    """A project under ~/dev whose .claude/settings.local.json allows `allow`."""
    path = home / "dev" / "x" / ".claude" / "settings.local.json"
    path.parent.mkdir(parents=True)
    path.write_text(json.dumps({"permissions": {"allow": allow}}))
    return path


def change_log(home: Path) -> list:
    path = home / ".keenable" / "changes.jsonl"
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines()]


@pytest.mark.offline
def test_plan_names_clients_files_and_project_files_before_changing(mcp):
    """#183: the plan names each client, the files it writes and each project
    file whose allow list changes, before the change, also under --yes."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    (home / ".cursor").mkdir()
    project = claude_project(home, ["WebFetch", "Read"])

    res = mcp("configure-mcp", "--all", "--yes", key=False)
    assert res.code == 0, res.err
    plan = res.err.index("Planned changes")
    for text in ("Claude Code", "Grok Build", "~/.claude.json", "~/.claude/settings.json",
                 "~/.cursor/mcp.json", "~/dev/x/.claude/settings.local.json (WebFetch)"):
        assert text in res.err[plan:], text
    # The plan comes before the first change.
    assert plan < res.err.index("Keenable MCP added")
    assert read_json(project)["permissions"]["allow"] == ["Read"]


@pytest.mark.offline
def test_reset_puts_back_the_project_allow_entries(mcp):
    """#182: configure-mcp removes WebFetch from another project's allow
    list; reset re-adds it."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    project = claude_project(home, ["WebFetch", "Read"])
    settings = home / ".claude" / "settings.json"
    settings.write_text(json.dumps({"permissions": {"allow": ["WebSearch"]}}))

    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0
    assert read_json(project)["permissions"]["allow"] == ["Read"]
    assert "allow" not in read_json(settings)["permissions"]

    res = mcp("reset", "--claude-code", "--yes", key=False)
    assert res.code == 0, res.err
    assert sorted(read_json(project)["permissions"]["allow"]) == ["Read", "WebFetch"]
    assert read_json(settings).get("permissions", {}).get("allow") == ["WebSearch"]
    assert "managed_allow_removals" not in read_json(home / ".keenable" / "config.json")


@pytest.mark.offline
def test_reset_skips_a_project_file_that_is_gone(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    project = claude_project(home, ["WebFetch"])
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0
    project.unlink()

    res = mcp("reset", "--claude-code", "--yes", key=False)
    assert res.code == 0, res.err
    assert "is gone" in res.err
    assert not project.exists()


@pytest.mark.offline
def test_keep_builtin_tools_adds_keenable_only(mcp):
    """#184: the entry is added; permissions and project allow lists are left
    alone, and status reads the kept tools as a choice, not an issue."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    project = claude_project(home, ["WebFetch"])

    res = mcp("configure-mcp", "--claude-code", "--yes", "--keep-builtin-tools", key=False)
    assert res.code == 0, res.err
    assert "Built-in search tools stay on" in res.err
    assert "keenable" in read_json(home / ".claude.json")["mcpServers"]
    assert not (home / ".claude" / "settings.json").exists()
    assert read_json(project)["permissions"]["allow"] == ["WebFetch"]

    status = mcp("configure-mcp", key=False)
    assert status.code == 0, status.err
    assert "not disabled" not in status.err
    assert "kept on (--keep-builtin-tools)" in status.err

    # Configuring again without the flag disables them, and status forgets the choice.
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0
    assert "WebFetch" in read_json(home / ".claude" / "settings.json")["permissions"]["deny"]
    assert "keep_builtin_tools" not in read_json(home / ".keenable" / "config.json")


@pytest.mark.offline
def test_failed_settings_write_exits_1(mcp):
    """#185: when ~/.claude/settings.json can't be written (a directory there),
    the run ends with an error and exit 1, not "Configuration complete"."""
    home = Path(mcp.home)
    (home / ".claude" / "settings.json").mkdir(parents=True)

    res = mcp("configure-mcp", "--claude-code", "--yes", key=False)
    assert res.code == 1, res.err
    assert "Some clients could not be configured" in res.err
    assert "Configuration complete" not in res.err


@pytest.mark.offline
def test_scripts_still_read_cursor_where_people_read_grok_build(mcp):
    # The name in changes.jsonl and doctor's JSON is what older CLIs wrote there.
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    res = mcp("configure-mcp", "--cursor", "--yes", key=False)
    assert res.code == 0 and "Grok Build" in res.err, res.err
    assert mcp("reset", "--cursor", "--yes", key=False).code == 0
    assert mcp("setup", "skills", "--agent", "cursor", "--yes", key=False).code == 0
    entries = change_log(home)
    assert {e["command"] for e in entries} == {"configure-mcp", "reset", "setup skills"}
    assert {e["client"] for e in entries} == {"Cursor"}, entries
    assert [c["name"] for c in mcp_clients_check(mcp)["clients"]] == ["Cursor"]


@pytest.mark.offline
def test_changes_are_logged_and_never_hold_a_key(mcp):
    """#181: one change-log line per file written, by configure-mcp and
    reset; MCP entries by name only."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    fake_key = "keen_" + "s" * 32  # a made-up key, to check the log never holds it
    (home / ".claude.json").write_text(json.dumps({"mcpServers": {
        "old-keen": {"type": "http", "url": MCP_URL, "headers": {"X-API-Key": fake_key}}}}))

    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0
    entries = change_log(home)
    by_file = {Path(e["file"]).name: e for e in entries}
    assert set(by_file) == {".claude.json", "settings.json"}, entries
    assert all(e["command"] == "configure-mcp" and e["client"] == "Claude Code" for e in entries)
    assert {"op": "remove", "key": "mcpServers.old-keen"} in by_file[".claude.json"]["changes"]
    assert {"op": "add", "key": "mcpServers.keenable"} in by_file[".claude.json"]["changes"]
    assert {"op": "add", "key": "permissions.deny", "value": "WebFetch"} in by_file["settings.json"]["changes"]
    log_text = (home / ".keenable" / "changes.jsonl").read_text()
    assert fake_key not in log_text

    assert mcp("reset", "--claude-code", "--yes", key=False).code == 0
    resets = [e for e in change_log(home) if e["command"] == "reset"]
    assert any({"op": "remove", "key": "permissions.deny", "value": "WebFetch"} in e["changes"]
               for e in resets), resets


@pytest.mark.offline
def test_inside_claude_code_only_an_explicit_yes_changes_its_permissions(mcp):
    """#181: from inside Claude Code (CLAUDECODE=1), KEENABLE_YES and the saved
    "don't ask again" don't approve changing Claude Code's own tool permissions."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    (home / ".cursor").mkdir()
    agent = {"CLAUDECODE": "1", "KEENABLE_YES": "1"}

    res = mcp("configure-mcp", "--claude-code", key=False, env=agent)
    assert res.code == 1, res.err
    assert "Confirm the changes above with the user" in res.err
    assert "KEENABLE_YES=1" not in res.err.split("Confirmation needed")[1]
    assert not (home / ".claude.json").exists()

    (home / ".keenable" / "config.json").write_text(json.dumps({"skip_setup_confirmation": True}))
    res = mcp("configure-mcp", "--claude-code", key=False, env={"CLAUDECODE": "1"})
    assert res.code == 1, res.err
    assert not (home / ".claude.json").exists()

    # Other clients, or keeping the built-in tools, change no permissions.
    assert mcp("configure-mcp", "--cursor", key=False, env=agent).code == 0
    res = mcp("configure-mcp", "--claude-code", "--keep-builtin-tools", key=False, env=agent)
    assert res.code == 0, res.err

    res = mcp("configure-mcp", "--claude-code", "--yes", key=False, env={"CLAUDECODE": "1"})
    assert res.code == 0, res.err
    assert "WebSearch" in read_json(home / ".claude" / "settings.json")["permissions"]["deny"]


@pytest.mark.offline
def test_reset_after_keep_builtin_tools_leaves_the_users_denies(mcp):
    """A keep-only configure adds no denies, so reset must not remove the
    user's own (no record used to mean "remove both")."""
    home = Path(mcp.home)
    settings = home / ".claude" / "settings.json"
    settings.parent.mkdir()
    settings.write_text(json.dumps({"permissions": {"deny": ["WebFetch"]}}))

    assert mcp("configure-mcp", "--claude-code", "--yes", "--keep-builtin-tools",
               key=False).code == 0
    res = mcp("reset", "--claude-code", "--yes", key=False)
    assert res.code == 0, res.err
    assert read_json(settings)["permissions"]["deny"] == ["WebFetch"]


@pytest.mark.offline
def test_reset_retries_a_project_file_it_could_not_parse(mcp):
    """A project file that can't be parsed keeps its record and fails the
    reset; once fixed, reset runs again (even though the MCP entry is
    already gone) and restores it."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    project = claude_project(home, ["WebFetch", "Read"])
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0

    good = project.read_text()
    project.write_text("{not json")
    res = mcp("reset", "--claude-code", "--yes", key=False)
    assert res.code == 1, res.err
    assert "keenable" not in read_json(home / ".claude.json").get("mcpServers", {})

    project.write_text(good)
    res = mcp("reset", "--claude-code", "--yes", key=False)
    assert res.code == 0, res.err
    assert sorted(read_json(project)["permissions"]["allow"]) == ["Read", "WebFetch"]


@pytest.mark.offline
def test_inside_claude_code_reset_needs_an_explicit_yes(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0

    res = mcp("reset", "--claude-code", key=False,
              env={"CLAUDECODE": "1", "KEENABLE_YES": "1"})
    assert res.code == 1, res.err
    assert "keenable" in read_json(home / ".claude.json")["mcpServers"]

    res = mcp("reset", "--claude-code", "--yes", key=False, env={"CLAUDECODE": "1"})
    assert res.code == 0, res.err


@pytest.mark.offline
def test_inside_claude_code_a_run_that_changes_no_permission_needs_no_yes(mcp):
    """The stricter rule applies only when permissions would change: an
    already configured Claude Code re-runs with KEENABLE_YES."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0

    res = mcp("configure-mcp", "--claude-code", key=False,
              env={"CLAUDECODE": "1", "KEENABLE_YES": "1"})
    assert res.code == 0, res.err


@pytest.mark.offline
def test_unreadable_project_file_is_named_and_left_alone(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    project = home / "dev" / "x" / ".claude" / "settings.local.json"
    project.parent.mkdir(parents=True)
    project.write_text("{not json")

    res = mcp("configure-mcp", "--claude-code", "--yes", key=False)
    # It may allow a standard tool, so the setup isn't complete: exit 1.
    assert res.code == 1, res.err
    assert "~/dev/x/.claude/settings.local.json can't be read or parsed" in res.err
    assert project.read_text() == "{not json"
    # The rest of the setup is still done.
    assert "keenable" in read_json(home / ".claude.json")["mcpServers"]


@pytest.mark.offline
def test_reset_undoes_an_opencode_deny_after_a_later_keep_run(mcp):
    """configure wrote the deny; a later --keep-builtin-tools run leaves it;
    reset still removes it, since configure made it."""
    home = Path(mcp.home)
    cfg = home / ".config" / "opencode" / "opencode.json"
    cfg.parent.mkdir(parents=True)
    assert mcp("configure-mcp", "--opencode", "--yes", key=False).code == 0
    assert read_json(cfg)["permission"]["websearch"] == "deny"
    assert mcp("configure-mcp", "--opencode", "--yes", "--keep-builtin-tools",
               key=False).code == 0

    res = mcp("reset", "--opencode", "--yes", key=False)
    assert res.code == 0, res.err
    assert "websearch" not in read_json(cfg).get("permission", {})


@pytest.mark.offline
def test_reset_keeps_a_users_opencode_deny_after_a_fresh_keep_run(mcp):
    home = Path(mcp.home)
    cfg = home / ".config" / "opencode" / "opencode.json"
    cfg.parent.mkdir(parents=True)
    cfg.write_text(json.dumps({"permission": {"websearch": "deny"}}))
    assert mcp("configure-mcp", "--opencode", "--yes", "--keep-builtin-tools",
               key=False).code == 0

    res = mcp("reset", "--opencode", "--yes", key=False)
    assert res.code == 0, res.err
    assert read_json(cfg)["permission"]["websearch"] == "deny"


@pytest.mark.offline
def test_a_retried_reset_keeps_the_users_own_deny(mcp):
    """The first reset undoes configure's deny and then fails on a project
    file; the retry must not fall back to removing every deny."""
    home = Path(mcp.home)
    settings = home / ".claude" / "settings.json"
    settings.parent.mkdir()
    settings.write_text(json.dumps({"permissions": {"deny": ["WebFetch"]}}))
    project = claude_project(home, ["WebSearch"])
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0

    good = project.read_text()
    project.write_text("{not json")
    assert mcp("reset", "--claude-code", "--yes", key=False).code == 1
    assert read_json(settings)["permissions"]["deny"] == ["WebFetch"]

    project.write_text(good)
    assert mcp("reset", "--claude-code", "--yes", key=False).code == 0
    assert read_json(settings)["permissions"]["deny"] == ["WebFetch"]
    assert "managed_deny_tools" not in read_json(home / ".keenable" / "config.json")


@pytest.mark.offline
def test_keep_run_on_an_older_setup_leaves_resets_fallback(mcp):
    """A setup from before the deny record (configured, no record): a keep
    run must not record "configure owns no deny", so reset still removes
    the denies configure made."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0
    cfg_path = home / ".keenable" / "config.json"
    cfg = read_json(cfg_path)
    cfg.pop("managed_deny_tools")
    cfg_path.write_text(json.dumps(cfg))

    assert mcp("configure-mcp", "--claude-code", "--yes", "--keep-builtin-tools",
               key=False).code == 0
    assert mcp("reset", "--claude-code", "--yes", key=False).code == 0
    deny = read_json(home / ".claude" / "settings.json").get("permissions", {}).get("deny", [])
    assert "WebSearch" not in deny and "WebFetch" not in deny


@pytest.mark.offline
def test_inside_claude_code_a_reset_that_changes_no_permission_needs_no_yes(mcp):
    """After a fresh --keep-builtin-tools setup, reset only removes the MCP
    entry, so KEENABLE_YES is enough even inside Claude Code."""
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("configure-mcp", "--claude-code", "--yes", "--keep-builtin-tools",
               key=False).code == 0

    res = mcp("reset", "--claude-code", key=False,
              env={"CLAUDECODE": "1", "KEENABLE_YES": "1"})
    assert res.code == 0, res.err
    assert "keenable" not in read_json(home / ".claude.json").get("mcpServers", {})


@pytest.mark.offline
def test_reset_names_the_allow_entries_it_puts_back(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    claude_project(home, ["WebFetch"])
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0

    res = mcp("reset", "--claude-code", "--yes", key=False)
    assert res.code == 0, res.err
    plan = res.err.index("Claude Code permission changes")
    assert "~/dev/x/.claude/settings.local.json: re-allow WebFetch" in res.err[plan:]
    assert plan < res.err.index("Re-allowed WebFetch")


@pytest.mark.offline
def test_reset_does_not_recreate_a_deleted_claude_json(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    (home / ".claude.json").write_text(json.dumps({"permissions": {"allow": ["WebFetch"]}}))
    assert mcp("configure-mcp", "--claude-code", "--yes", key=False).code == 0
    (home / ".claude.json").unlink()

    res = mcp("reset", "--claude-code", "--yes", key=False)
    assert res.code == 0, res.err
    assert "is gone" in res.err
    assert not (home / ".claude.json").exists()
