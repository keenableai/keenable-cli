# /// script
# requires-python = ">=3.10"
# dependencies = ["pyyaml", "keenable"]
# ///
"""Smoke checks: does Keenable work for users right now?

Runs a handful of basic calls through what users actually have: the installed
`keenable` CLI (KEENABLE_BIN, default `keenable` on PATH), the latest `keenable`
Python SDK from PyPI, and the hosted MCP server. Keyed and keyless paths. Only
the stable contract is checked (a call succeeds and returns real results or the
page body), so the checks hold across releases.

A failed check is retried once after a short pause, so a single blip doesn't
page anyone, except a keyed fetch: it bills every page, and the CLI never
resends one either. Exit 0 when every check passed, 1 otherwise. Writes a table
to $GITHUB_STEP_SUMMARY and the failed check names to $GITHUB_OUTPUT (`failed`).

    KEENABLE_API_KEY=keen_... uv run --no-project tests/smoke/smoke.py
"""

from __future__ import annotations

import ipaddress
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from importlib.metadata import version

import yaml

BIN = os.environ.get("KEENABLE_BIN", "keenable")
API_KEY = os.environ.get("KEENABLE_API_KEY", "")
MCP_BASE = os.environ.get("KEENABLE_MCP_BASE", "https://api.keenable.ai").rstrip("/")
QUERY = "python programming language"
FETCH_URL = "https://example.com"
# The page body (tests/e2e/test_fetch.py uses the same marker). Not the title
# "Example Domain": extracted content no longer repeats the title.
FETCH_BODY = "This domain is for use in documentation examples"
RETRY_PAUSE_S = int(os.environ.get("SMOKE_RETRY_PAUSE_S", "20"))
# Keyless limits per IP address. Runners share IPs with other GitHub users, so
# hitting one says nothing about our service. Every other rate limit
# (Keenable-side search_rate_limited, fetch_rate_limited, ...) is a failure.
SHARED_IP_LIMITS = ("public_rate_limit_hourly", "public_rate_limit_per_second")
# Every CLI call runs under an empty temporary home (set in main, removed at
# exit), so no stored key or running daemon of the person running the script
# can turn a keyless check into a keyed one.
CLI_HOME = ""
MCP_DEADLINE_S = 60
MCP_MAX_BYTES = 5 * 1024 * 1024


class Note(Exception):
    """A check that passes with a note (a shared-IP keyless limit)."""


# -- CLI ---------------------------------------------------------------------

def cli(*args: str, key: bool) -> subprocess.CompletedProcess:
    env = {k: v for k, v in os.environ.items() if k != "KEENABLE_API_KEY"}
    env["KEENABLE_HOME"] = env["HOME"] = CLI_HOME
    if key:
        # The environment, not argv: argv ends up in timeout messages and logs.
        env["KEENABLE_API_KEY"] = API_KEY
    try:
        return subprocess.run([BIN, *args], capture_output=True, text=True, encoding="utf-8",
                              stdin=subprocess.DEVNULL, env=env, timeout=90)
    except subprocess.TimeoutExpired:
        raise AssertionError(f"`keenable {args[0]}` did not finish within 90 s") from None


def check_cli(proc: subprocess.CompletedProcess, key: bool) -> dict:
    data = yaml.safe_load(proc.stdout) if proc.stdout.strip() else {}
    data = data if isinstance(data, dict) else {}
    if proc.returncode == 4 and not key and data.get("code") in SHARED_IP_LIMITS:
        raise Note(f"{data['code']} on the shared runner IP")
    assert proc.returncode == 0, f"exit {proc.returncode}: {proc.stderr.strip()[:300]}"
    return data


def cli_search(key: bool) -> str:
    data = check_cli(cli("search", QUERY, key=key), key)
    results = data.get("results") or []
    assert results and all(r.get("url") for r in results), f"no results: {str(data)[:300]}"
    return f"{len(results)} results"


def cli_fetch(key: bool) -> str:
    data = check_cli(cli("fetch", FETCH_URL, key=key), key)
    assert FETCH_BODY in (data.get("content") or ""), f"page body missing: {str(data)[:300]}"
    return "page read"


# -- Python SDK --------------------------------------------------------------

def sdk_search() -> str:
    from keenable import Keenable
    results = list(Keenable(API_KEY).search(QUERY))
    assert results and all(r.url for r in results), "no results"
    return f"{len(results)} results"


def sdk_fetch() -> str:
    from keenable import Keenable
    page = Keenable(API_KEY).fetch([FETCH_URL]).results[0]
    assert not page.error, f"page error: {page.error}"
    assert FETCH_BODY in (page.content or ""), "page body missing"
    return "page read"


# -- Hosted MCP server -------------------------------------------------------

class NoRedirect(urllib.request.HTTPRedirectHandler):
    """urllib copies X-API-Key onto a redirect to any host; never follow one."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise AssertionError(f"MCP server redirected ({code}) to {newurl}")


OPENER = urllib.request.build_opener(NoRedirect)


def check_mcp_base() -> None:
    """The key only goes over https, or plain http to this machine (tests).

    The value is never echoed: it may hold a user or password.
    """
    problem = "KEENABLE_MCP_BASE must be https://host[/path], or http:// to localhost or a loopback IP"
    try:
        url = urllib.parse.urlsplit(MCP_BASE)
        host = url.hostname or ""
    except ValueError:
        raise SystemExit(problem + "; the value given is not a valid URL") from None
    if url.username is not None or url.password is not None:
        raise SystemExit(problem + ", without a user or password")
    if url.scheme == "https" and host:
        return
    try:
        loopback = host == "localhost" or ipaddress.ip_address(host).is_loopback
    except ValueError:
        loopback = False
    if not (url.scheme == "http" and loopback):
        raise SystemExit(problem)


def sse_message(res, want_id: int) -> dict:
    """Read SSE events as they arrive; stop at the answer to want_id.

    A server may keep the stream open after answering (heartbeats), so never
    read to the end. Reads small chunks (never a whole line, which could be
    endless) and checks MCP_DEADLINE_S and MCP_MAX_BYTES after every one.
    """
    deadline, seen, buf, data = time.monotonic() + MCP_DEADLINE_S, 0, b"", []
    while True:
        if time.monotonic() >= deadline or seen >= MCP_MAX_BYTES:
            break
        chunk = res.read1(min(4096, MCP_MAX_BYTES - seen))
        if not chunk:
            break
        seen += len(chunk)
        buf += chunk
        *lines, buf = buf.split(b"\n")
        for raw in lines:
            line = raw.decode("utf-8", "replace").rstrip("\r")
            if line.startswith("data:"):
                data.append(line[5:].lstrip(" "))
            elif not line and data:
                try:
                    msg = json.loads("\n".join(data))
                except json.JSONDecodeError:
                    msg = None
                data = []
                if isinstance(msg, dict) and msg.get("id") == want_id:
                    return msg
    raise AssertionError(f"no answer to MCP request {want_id} within {MCP_DEADLINE_S} s / {MCP_MAX_BYTES} bytes")


def mcp_post(url: str, headers: dict, msg: dict) -> tuple[dict | None, dict]:
    req = urllib.request.Request(url, data=json.dumps(msg).encode(), method="POST", headers={
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
        **headers,
    })
    try:
        res = OPENER.open(req, timeout=MCP_DEADLINE_S)
    except urllib.error.HTTPError as e:
        body = e.read(2000).decode("utf-8", "replace")
        if e.code == 429 and "X-API-Key" not in headers:
            for code in SHARED_IP_LIMITS:
                if code in body:
                    raise Note(f"{code} on the shared runner IP") from None
        raise AssertionError(f"HTTP {e.code}: {body[:300]}") from None
    with res:
        resp_headers = dict(res.headers)
        if "id" not in msg:  # a notification: no answer expected
            return None, resp_headers
        if "text/event-stream" in res.headers.get("content-type", ""):
            return sse_message(res, msg["id"]), resp_headers
        return json.loads(res.read(MCP_MAX_BYTES)), resp_headers


def mcp_call(key: bool, tool: str, arguments: dict) -> list[str]:
    url = f"{MCP_BASE}/mcp" if key else f"{MCP_BASE}/mcp-public"
    headers = {"X-API-Key": API_KEY} if key else {}
    init, resp_headers = mcp_post(url, headers, {
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-03-26", "capabilities": {},
                   "clientInfo": {"name": "keenable-smoke", "version": "1"}},
    })
    assert init and "result" in init, f"initialize failed: {init}"
    session = {k: v for k, v in resp_headers.items() if k.lower() == "mcp-session-id"}
    headers = {**headers, **session}
    mcp_post(url, headers, {"jsonrpc": "2.0", "method": "notifications/initialized"})
    res, _ = mcp_post(url, headers, {
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": tool, "arguments": arguments},
    })
    assert res and "result" in res, f"JSON-RPC error: {res}"
    blocks = [c.get("text", "") for c in res["result"].get("content", [])]
    text = "".join(blocks)
    if res["result"].get("isError"):
        if not key:
            for code in SHARED_IP_LIMITS:
                if code in text:
                    raise Note(f"{code} on the shared runner IP")
        raise AssertionError(f"tool error: {text[:300]}")
    return blocks


def mcp_search(key: bool) -> str:
    # The first block is the response; a later one carries the session_id hint.
    blocks = mcp_call(key, "search_web_pages", {"query": QUERY, "output_format": "json"})
    text = blocks[0] if blocks else ""
    try:
        data = json.loads(text)
    except json.JSONDecodeError:
        raise AssertionError(f"not JSON: {text[:300]}") from None
    results = data.get("results") if isinstance(data, dict) else None
    assert results and all(isinstance(r, dict) and r.get("url") for r in results), \
        f"no results: {text[:300]}"
    return f"{len(results)} results"


def mcp_fetch() -> str:
    assert FETCH_BODY in "".join(mcp_call(True, "fetch_page_content", {"urls": [FETCH_URL]})), \
        "page body missing"
    return "page read"


# (name, check, retry). A keyed fetch is never retried: it bills every page.
CHECKS = [
    ("cli search (key)", lambda: cli_search(True), True),
    ("cli search (keyless)", lambda: cli_search(False), True),
    ("cli fetch (key)", lambda: cli_fetch(True), False),
    ("cli fetch (keyless)", lambda: cli_fetch(False), True),
    ("python sdk search (key)", sdk_search, True),
    ("python sdk fetch (key)", sdk_fetch, False),
    ("mcp search (key)", lambda: mcp_search(True), True),
    ("mcp search (keyless)", lambda: mcp_search(False), True),
    ("mcp fetch (key)", mcp_fetch, False),
]


def run(fn) -> tuple[str, str, int]:
    start = time.monotonic()
    try:
        detail, status = fn(), "pass"
    except Note as e:
        detail, status = str(e), "note"
    except Exception as e:  # noqa: BLE001 - any failure is a failed check
        detail, status = f"{type(e).__name__}: {e}", "fail"
    return status, detail.replace(API_KEY, "***") if API_KEY else detail, round((time.monotonic() - start) * 1000)


def main() -> int:
    if not API_KEY:
        print("KEENABLE_API_KEY must be set", file=sys.stderr)
        return 2
    check_mcp_base()
    global CLI_HOME
    with tempfile.TemporaryDirectory(prefix="keenable-smoke-") as home:
        CLI_HOME = home
        return run_checks()


def run_checks() -> int:
    cli_version = subprocess.run([BIN, "--version"], capture_output=True, text=True).stdout.strip()
    tested = f"{cli_version or 'keenable (unknown version)'} · keenable (Python SDK) {version('keenable')}"
    print(tested)

    rows, failed = [], []
    for name, fn, retry in CHECKS:
        status, detail, ms = run(fn)
        if status == "fail" and retry:
            print(f"retrying {name} in {RETRY_PAUSE_S}s: {detail}", file=sys.stderr)
            time.sleep(RETRY_PAUSE_S)
            status, detail, ms = run(fn)
            if status != "fail":
                detail += " (passed on retry)"
        if status == "fail":
            failed.append(name)
        icon = {"pass": "✅", "note": "⚠️", "fail": "❌"}[status]
        rows.append(f"| {icon} | {name} | {ms} ms | {detail.replace('|', '/')} |")
        print(f"{icon} {name:<26} {ms:>6} ms  {detail}")

    table = (f"Tested: {tested}\n\n| | check | time | detail |\n|---|---|---|---|\n"
             + "\n".join(rows) + "\n")
    if path := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(path, "a", encoding="utf-8") as f:
            f.write(table)
    if path := os.environ.get("GITHUB_OUTPUT"):
        with open(path, "a", encoding="utf-8") as f:
            f.write(f"failed={', '.join(failed)}\n")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
