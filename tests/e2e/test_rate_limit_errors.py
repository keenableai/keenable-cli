"""Rate-limit and out-of-credits errors, offline.

A local stub API (plain HTTP on 127.0.0.1, reached through KEENABLE_API_URL,
which allows http to loopback) answers every request with one canned error,
so these run without the live API or a real key: the wait reads as minutes
("Retry after 10m 22s (622s)"), the stderr summary carries it, and
`billing_url` is in the error object only for exhausted credits and the
keyless (anonymous) 429s.
"""

import http.server
import json
import threading

import pytest

pytestmark = pytest.mark.offline

from conftest import PROXY_VARS, Runner, seed_update_cache

CONSOLE_URL = "https://keenable.ai/console"
OFFLINE_KEY = "keen_offline_stub"


class _Stub(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, status: int, headers: dict, body: dict | bytes):
        # Bytes are sent as they are (a gateway's page); anything else as JSON.
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.reply = (status, headers, raw)
        super().__init__(("127.0.0.1", 0), _Handler)


class _Handler(http.server.BaseHTTPRequestHandler):
    def _reply(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        status, headers, body = self.server.reply
        self.send_response(status)
        for name, value in {"Content-Type": "application/json",
                            "X-Request-Id": "req_stub", **headers}.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = _reply

    def log_message(self, *args):
        pass


@pytest.fixture
def stub(short_home):
    """Start a stub answering `status`/`headers`/`body`; returns a runner
    bound to it. Keyless calls start a daemon for the stub's base, so logout
    stops it afterwards."""
    servers = []
    # `-p` runs start a version check; the seeded cache answers it.
    seed_update_cache(short_home)

    def start(status: int, body: dict | bytes, headers: dict | None = None):
        server = _Stub(status, headers or {}, body)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        servers.append(server)
        # No proxy, and loopback bypassed explicitly, as tests/rate_limit_errors.rs
        # does: a system proxy (macOS) must never see the stub's requests.
        env = {"KEENABLE_API_URL": f"http://127.0.0.1:{server.server_address[1]}",
               **{name: None for name in PROXY_VARS},
               "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}
        runner = Runner(short_home)

        def run(*args: str, key: str | None = None):
            # A key goes in KEENABLE_API_KEY: `--api-key <KEY>` is refused.
            return runner(*args, key=False,
                          env={**env, "KEENABLE_API_KEY": key} if key else env)

        return run

    yield start
    for server in servers:
        Runner(short_home)("logout", key=False, env={
            "KEENABLE_API_URL": f"http://127.0.0.1:{server.server_address[1]}"})
        server.shutdown()
        server.server_close()


def test_keyless_429_wait_hint_and_billing_url(stub):
    run = stub(429, {"error": "Rate limit exceeded", "type": "rate_limit_error",
                     "code": "public_rate_limit_hourly",
                     "message": "Hourly limit for keyless requests reached.",
                     "fix": "Wait for Retry-After (up to an hour) before retrying."},
               {"Retry-After": "622"})
    hint = "Retry after 10m 22s (622s), or run `keenable login` for a higher limit."

    res = run("search", "q")
    assert res.code == 4, res.err
    data = res.yaml()
    assert data["retry_after"] == 622
    assert data["hint"] == hint
    assert data["billing_url"] == CONSOLE_URL
    # Added after every existing key.
    assert list(data)[-3:] == ["hint", "billing_url", "status"]
    assert res.err == (
        "error: Rate limit exceeded: Hourly limit for keyless requests reached. "
        "Retry after 10m 22s (622s)\n"
    )

    res = run("fetch", "https://example.com", "--json")
    assert res.code == 4, res.err
    assert res.json() == data

    res = run("search", "q", "-p")
    assert res.code == 4
    assert res.out == ""
    flat = " ".join(res.err.split())
    assert "Retry after 10m 22s (622s), or run" in flat, res.err
    assert "keenable login" in flat and "for a higher limit." in flat, res.err
    assert "Add credits" not in flat, res.err


def test_keyless_429_keeps_the_billing_url_the_api_sent(stub):
    run = stub(429, {"error": "Rate limit exceeded", "type": "rate_limit_error",
                     "code": "public_rate_limit_hourly",
                     "billing_url": "https://app.keenable.ai/console/billing"},
               {"Retry-After": "5"})
    res = run("search", "q")
    assert res.code == 4, res.err
    assert res.yaml()["billing_url"] == "https://app.keenable.ai/console/billing"


def test_keyed_429_has_no_billing_url(stub):
    run = stub(429, {"error": "Rate limit exceeded", "message": "Too many requests."},
               {"Retry-After": "3720"})
    res = run("search", "q", key=OFFLINE_KEY)
    assert res.code == 4, res.err
    data = res.yaml()
    assert "billing_url" not in data, data
    assert data["hint"] == (
        "Rate limit reached for your API key. Retry after 1h 2m (3720s), "
        "or run `keenable login` to switch accounts."
    )
    assert res.err == "error: Rate limit exceeded: Too many requests. Retry after 1h 2m (3720s)\n"


def test_short_wait_keeps_the_exact_seconds(stub):
    run = stub(429, {"error": "Rate limit exceeded"}, {"Retry-After": "2"})
    res = run("search", "q")
    assert res.code == 4, res.err
    assert res.yaml()["hint"].startswith("Retry after 2s, or run `keenable login`")
    assert res.err == "error: Rate limit exceeded. Retry after 2s\n"


def test_out_of_credits_has_billing_url(stub):
    run = stub(402, {"error": "Insufficient credits", "type": "billing_error",
                     "code": "insufficient_credits",
                     "message": "This month's free requests and the purchased credits are used up.",
                     "fix": "Retrying returns the same 402 until credits are added."})
    res = run("search", "q", key=OFFLINE_KEY)
    assert res.code == 5, res.err
    data = res.yaml()
    assert data["billing_url"] == CONSOLE_URL
    assert list(data)[-3:] == ["hint", "billing_url", "status"]
    assert "Out of credits" in data["hint"]

    res = run("search", "q", "-p", key=OFFLINE_KEY)
    assert res.code == 5
    assert f"Add credits: {CONSOLE_URL}" in res.err, res.err


@pytest.mark.parametrize("body,headers", [
    (b"", {}),
    (b"<html><body>502 Bad Gateway</body></html>", {"Content-Type": "text/html"}),
    ({}, {}),
], ids=["empty", "html", "json-without-error"])
def test_an_error_body_without_an_error_names_the_status(stub, body, headers):
    # A gateway's answer with no `error` in its body (none, an HTML page, or
    # JSON without the key): the status is all the CLI has, so the error
    # names it, and `status` is in the error object.
    run = stub(502, body, headers)
    res = run("search", "q")
    assert res.code == 9, res.err
    data = res.yaml()
    assert data["error"] == "Request failed (HTTP 502 Bad Gateway)"
    assert data["status"] == 502
    assert list(data)[-1] == "status"
    assert res.err == "error: Request failed (HTTP 502 Bad Gateway)\n"
