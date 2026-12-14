"""`--client-model` and KEENABLE_CLIENT_MODEL, offline.

A local stub API (plain HTTP on 127.0.0.1, through KEENABLE_API_URL) records
the X-Keenable-Client-Model header and body of every request: the model id
goes in the header, never the body (older servers refuse unknown body
fields), through the daemon and on the direct path, and the flag wins over
the variable.
"""

import http.server
import json
import threading

import pytest

pytestmark = pytest.mark.offline

from conftest import PROXY_VARS, Runner

SEARCH_OK = {"query": "q", "results": []}
FETCH_OK = {"status": "ok", "results": [
    {"url": "https://example.com/", "title": "t", "content": "c", "status": "ok"}]}


class _Stub(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        self.seen = []
        super().__init__(("127.0.0.1", 0), _Handler)


class _Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)))
        self.server.seen.append((self.path, self.headers.get("X-Keenable-Client-Model"), body))
        raw = json.dumps(SEARCH_OK if "search" in self.path else FETCH_OK).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(raw)

    def log_message(self, *args):
        pass


@pytest.fixture
def stub(short_home):
    server = _Stub()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    env = {"KEENABLE_API_URL": base, "KEENABLE_CLIENT_MODEL": None,
           **{name: None for name in PROXY_VARS},
           "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}
    runner = Runner(short_home)

    def run(*args: str, **extra_env):
        return runner(*args, key=False, env={**env, **extra_env})

    run.seen = server.seen
    yield run
    runner("logout", key=False, env={"KEENABLE_API_URL": base})
    server.shutdown()
    server.server_close()


@pytest.mark.parametrize("extra", [[], ["-v"]], ids=["daemon", "direct"])
def test_the_model_goes_in_the_header_not_the_body(stub, extra):
    r = stub("search", "q", "--client-model", "claude-opus-5-5", *extra)
    assert r.code == 0, r.err
    path, header, body = stub.seen[-1]
    assert (path, header) == ("/v1/search/public", "claude-opus-5-5")
    assert "client_model" not in body

    r = stub("fetch", "https://example.com/", "--client-model", "gpt-5.5", *extra)
    assert r.code == 0, r.err
    path, header, body = stub.seen[-1]
    assert (path, header) == ("/v1/fetch/public", "gpt-5.5")
    assert "client_model" not in body


def test_no_header_without_the_flag_or_the_variable(stub):
    assert stub("search", "q").code == 0
    assert stub.seen[-1][1] is None


def test_the_variable_applies_and_the_flag_wins(stub):
    assert stub("search", "q", KEENABLE_CLIENT_MODEL=" gemini-2.5-pro ").code == 0
    assert stub.seen[-1][1] == "gemini-2.5-pro"
    assert stub("search", "q", "--client-model", "gpt-5.5",
                KEENABLE_CLIENT_MODEL="gemini-2.5-pro").code == 0
    assert stub.seen[-1][1] == "gpt-5.5"


def test_an_unusable_variable_is_ignored_with_a_warning(stub):
    r = stub("search", "q", KEENABLE_CLIENT_MODEL="Claude Opus 4.5")
    assert r.code == 0
    assert "warning: ignoring KEENABLE_CLIENT_MODEL" in r.err
    assert stub.seen[-1][1] is None


@pytest.mark.parametrize("value", ["Claude Opus", "x" * 101, " "])
def test_a_flag_that_cannot_be_a_model_id_is_a_usage_error(stub, value):
    r = stub("search", "q", "--client-model", value)
    assert r.code == 2
    assert "--client-model" in r.err
    assert stub.seen == []
