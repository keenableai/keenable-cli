"""`-q` / `--quiet` and `TERM=dumb`, offline.

A local stub API (plain HTTP on 127.0.0.1, reached through KEENABLE_API_URL)
answers every request with one canned reply. The key goes in the environment,
so each call is direct (no daemon). Quiet drops the stderr noise (header,
warnings, hints, balance line) and keeps errors, exit codes and stdout;
TERM=dumb leaves no escape bytes even with a terminal on stdout.
"""

import http.server
import json
import os
import subprocess
import sys
import threading

import pytest

pytestmark = pytest.mark.offline

from conftest import PROXY_VARS, Runner, seed_update_cache

STUB_KEY = "keen_offline_stub_quiet"
SEARCH_OK = {
    "results": [{"title": "T", "url": "https://stub.example/r", "snippet": "s"}],
    "warnings": [{"code": "deprecated_param", "message": "safety_mode is deprecated"}],
    "usage": {"credits_remaining": 42},
}


class _Stub(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, status: int, body: dict):
        self.reply = (status, json.dumps(body).encode())
        super().__init__(("127.0.0.1", 0), _Handler)


class _Handler(http.server.BaseHTTPRequestHandler):
    def _reply(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        status, body = self.server.reply
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("X-Request-Id", "req_stub")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = _reply

    def log_message(self, *args):
        pass


@pytest.fixture
def stub(short_home):
    """Start a stub answering `status`/`body`; returns (runner, env)."""
    servers = []
    seed_update_cache(short_home)

    def start(status: int, body: dict):
        server = _Stub(status, body)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        servers.append(server)
        env = {"KEENABLE_API_URL": f"http://127.0.0.1:{server.server_address[1]}",
               "KEENABLE_API_KEY": STUB_KEY,
               **{name: None for name in PROXY_VARS},
               "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}
        runner = Runner(short_home)

        def run(*args: str, extra: dict | None = None):
            return runner(*args, key=False, env={**env, **(extra or {})})

        run.env = env
        run.home = short_home
        run.bin = runner.bin
        return run

    yield start
    for server in servers:
        server.shutdown()


def test_quiet_pretty_search_prints_only_the_results(stub):
    run = stub(200, SEARCH_OK)
    loud = run("search", "q", "-p")
    assert loud.code == 0, loud.err
    assert "keenable search" in loud.err and "Credits left: 42" in loud.err
    quiet = run("search", "q", "-p", "-q")
    assert quiet.code == 0, quiet.err
    assert quiet.err == ""
    assert "https://stub.example/r" in quiet.out


def test_quiet_yaml_drops_warning_lines(stub):
    run = stub(200, SEARCH_OK)
    assert "warning: safety_mode is deprecated" in run("search", "q").err
    res = run("search", "q", "--quiet")
    assert res.code == 0 and res.err == ""
    assert res.yaml()["results"][0]["url"] == "https://stub.example/r"


def test_quiet_keeps_errors_and_exit_codes(stub):
    run = stub(401, {"error": "Invalid API key", "type": "authentication_error",
                     "code": "invalid_api_key"})
    res = run("search", "q", "-q", "--json")
    assert res.code == 3
    assert res.err.startswith("error: ")
    assert res.json()["code"] == "invalid_api_key"
    res = run("search", "q", "-q", "-p")
    assert res.code == 3
    assert "Invalid API key" in res.err and "keenable login" in res.err


@pytest.mark.skipif(sys.platform != "linux", reason="pseudo-terminal test runs on Linux")
@pytest.mark.parametrize("term,styled", [("xterm-256color", True), ("dumb", False)])
def test_term_dumb_means_no_escapes_on_a_terminal(stub, term, styled):
    import pty

    run = stub(200, SEARCH_OK)
    env = {**os.environ, "HOME": run.home, "KEENABLE_HOME": run.home, "TERM": term}
    for name in ("NO_COLOR", "CLICOLOR", "CLICOLOR_FORCE", "KEENABLE_YES",
                 "KEENABLE_NON_INTERACTIVE", "CLAUDECODE"):
        env.pop(name, None)
    for name, value in run.env.items():
        if value is None:
            env.pop(name, None)
        else:
            env[name] = value
    leader, follower = pty.openpty()
    try:
        proc = subprocess.run([run.bin, "search", "q", "-p"], stdin=subprocess.DEVNULL,
                              stdout=follower, stderr=subprocess.PIPE, timeout=60, env=env)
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
    assert proc.returncode == 0, proc.stderr
    assert b"https://stub.example/r" in out
    assert (b"\x1b" in out) is styled
    assert (b"\x1b" in proc.stderr) is styled
