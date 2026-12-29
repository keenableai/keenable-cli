"""Security hygiene — the CLI handles API keys, so three invariants matter:

1. The key never leaks into stdout/stderr (what users and agents capture/log).
2. The config file that stores it is owner-only on disk (0600).
3. A key is never taken as a command-line argument: other users of the
   machine can read arguments in the process list.

All run against the real binary; the key-leak error case, the argument
refusal and the perms case need no valid key. Perms are Unix-only (Windows
has no equivalent mode bits).
"""

import http.server
import stat
import threading
from pathlib import Path

import pytest

from conftest import API_KEY, PROXY_VARS, requires_posix

# Syntactically plausible but not a real key — used to prove the CLI never
# echoes a provided key back, even when it rejects it.
SENTINEL = "keen_sentinel_DEADBEEF_not_a_real_key"


def test_api_key_not_echoed_on_error(kn_fresh):
    res = kn_fresh("search", "test query", key=False, env={"KEENABLE_API_KEY": SENTINEL})
    assert res.code != 0, "an invalid key should be rejected"
    assert SENTINEL not in res.out, "API key leaked into stdout"
    assert SENTINEL not in res.err, "API key leaked into stderr"


@pytest.mark.skipif(not API_KEY, reason="needs a valid key to exercise success output")
def test_api_key_not_echoed_on_success(kn_fresh):
    res = kn_fresh("search", "rust async patterns")
    # Whether it returns results or is rate-limited, the key must not appear.
    assert API_KEY not in res.out, "API key leaked into stdout"
    assert API_KEY not in res.err, "API key leaked into stderr"


@requires_posix
def test_config_file_is_owner_only(kn_fresh):
    # config.json holds the API key (the api_key field), so it must never be
    # group/world-readable — atomic_write restricts it to 0600.
    res = kn_fresh("config", "set", "default_search_mode", "pro", key=False)
    assert res.code == 0, res.err
    cfg = Path(kn_fresh.home) / ".keenable" / "config.json"
    assert cfg.exists(), "config set did not write config.json"
    mode = stat.S_IMODE(cfg.stat().st_mode)
    assert mode == 0o600, f"config.json is {oct(mode)}, expected 0o600"


# A blank key is never a silent fallback. These exit before any request, so
# they need no API key and no network.
BLANK_KEYS = ["", " ", "\t"]


@pytest.mark.parametrize("blank", BLANK_KEYS)
@pytest.mark.parametrize("cmd", [["search", "q"], ["fetch", "https://example.com"]])
def test_blank_api_key_flag_is_an_error(kn_fresh, cmd, blank):
    r = kn_fresh(*cmd, "--api-key", blank, key=False)
    assert r.code == 1
    data = r.yaml()
    assert data["error"] == "Empty API key"
    assert "hint" in data
    assert r.err.strip() == "error: Empty API key: --api-key was given an empty value."

    pretty = kn_fresh(*cmd, "-p", "--api-key", blank, key=False)
    assert pretty.code == 1
    assert pretty.out == ""
    assert "Empty API key" in pretty.err


@pytest.mark.offline
@pytest.mark.parametrize("blank", BLANK_KEYS)
@pytest.mark.parametrize("cmd", [["status"], ["feedback", "--search", "srh_1", "--positive"],
                                 ["monitors", "list"]])
def test_blank_api_key_flag_on_other_tool_commands_is_an_error(kn_offline, cmd, blank):
    """A blank value is not a key in the process list: the empty-key error
    (exit 1), not the argument refusal (exit 2)."""
    r = kn_offline(*cmd, "--api-key", blank, key=False)
    assert r.code == 1, r.out + r.err
    assert "Empty API key" in r.out + r.err
    assert "not accepted" not in r.err


class _RecordingApi(http.server.ThreadingHTTPServer):
    """A loopback stand-in for the API that answers 500 and records every
    request, to show the refused commands sent nothing."""

    daemon_threads = True

    def __init__(self):
        self.seen = []
        super().__init__(("127.0.0.1", 0), _Record)


class _Record(http.server.BaseHTTPRequestHandler):
    def _reply(self):
        self.server.seen.append(f"{self.command} {self.path}")
        self.send_response(500)
        self.send_header("Content-Length", "0")
        self.send_header("Connection", "close")
        self.end_headers()

    do_GET = do_POST = do_PATCH = do_DELETE = _reply

    def log_message(self, *args):
        pass


@pytest.fixture
def recording_api():
    server = _RecordingApi()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield server
    server.shutdown()
    server.server_close()


# Every command that takes --api-key, other than login.
TOOL_COMMANDS = [
    ["search", "q"],
    ["fetch", "https://example.com"],
    ["status"],
    ["doctor"],
    ["feedback", "--search", "srh_1", "--positive"],
    ["monitors", "list"],
    ["monitors", "get", "mon_1"],
]


@pytest.mark.offline
@pytest.mark.parametrize("cmd", TOOL_COMMANDS, ids=lambda c: "-".join(c[:2]))
def test_a_key_given_as_an_argument_is_refused_by_tool_commands(kn_offline, recording_api, cmd):
    """L3: `--api-key <KEY>` on a tool command exits 2 before any request,
    names KEENABLE_API_KEY instead, and never prints the key, even with a
    usable key in the environment."""
    env = {"KEENABLE_API_URL": f"http://127.0.0.1:{recording_api.server_address[1]}",
           **{name: None for name in PROXY_VARS},
           "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}
    for extra_env in ({}, {"KEENABLE_API_KEY": "keen_env_key"}):
        r = kn_offline(*cmd, "--api-key", SENTINEL, key=False, env={**env, **extra_env})
        assert r.code == 2, r.out + r.err
        assert r.out == ""
        said = " ".join(r.err.split())
        assert "An API key given as an argument is not accepted — nothing sent." in said, r.err
        assert "Set KEENABLE_API_KEY in the environment" in said, r.err
        assert SENTINEL not in r.err, "API key leaked into stderr"
    assert recording_api.seen == [], recording_api.seen
    keen = Path(kn_offline.home) / ".keenable"
    assert not list(keen.glob("daemon*")), list(keen.iterdir())


@pytest.mark.parametrize("blank", BLANK_KEYS)
def test_login_with_a_blank_key_keeps_the_stored_key(kn_fresh, blank):
    config = Path(kn_fresh.home) / ".keenable" / "config.json"
    config.parent.mkdir(parents=True, exist_ok=True)
    config.write_text('{"api_key": "keen_stored_key"}')

    r = kn_fresh("login", "--api-key", blank, key=False)
    assert r.code == 1
    assert "The API key is empty" in r.err
    assert r.out == ""
    assert '"keen_stored_key"' in config.read_text()


def test_blank_api_key_env_warns_and_goes_anonymous(kn_fresh):
    """Live: the request itself goes to the public endpoint."""
    r = kn_fresh("search", "rust", key=False, env={"KEENABLE_API_KEY": "  "})
    assert "KEENABLE_API_KEY is set but empty" in r.err
    assert "KEENABLE_API_KEY" not in r.out
