"""E2E suite for the keenable CLI.

Runs the real binary (KEENABLE_BIN, default `keenable` on PATH) against the
live API. Requires KEENABLE_API_KEY. Every test runs under an isolated HOME so
config/daemon state never touches the real user and never leaks between runs.

Assertions are grounded against observed behavior of keenable 0.1.16
(probed live on 2026-06-06), per the spec at
https://paste.keenable.ai/keenable-cli-test-suite — updated where 0.1.16
already fixed the 0.1.15 quirks the spec guards (exit codes, single-URL fetch).
"""

import json
import os
import shutil
import subprocess
import tempfile
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import urlparse

import pytest
import yaml

BIN = os.environ.get("KEENABLE_BIN", "keenable")
# A path with a directory part (./target/release/keenable) is made absolute, so a
# test that runs the binary in another working directory still finds it; a bare
# name stays a PATH lookup.
if os.sep in BIN or (os.altsep and os.altsep in BIN):
    BIN = os.path.abspath(BIN)
API_KEY = os.environ.get("KEENABLE_API_KEY", "")

# Seeds basic_search
SEARCH_QUERY = "rust async patterns"

# Body text of example.com. The page is not frozen: in Sep 2026 it dropped its
# <h1> and reworded this paragraph (was "...for use in illustrative examples in
# documents"). When it changes again, update this one line.
EXAMPLE_BODY = "This domain is for use in documentation examples"

# Every monitor or URL this suite makes up is named with this prefix.
E2E_PREFIX = "keenable-cli-e2e-"


# Proxy variables a test clears so a request goes direct.
PROXY_VARS = ("HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy",
              "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy")


def seed_update_cache(home) -> None:
    """Write a fresh update-check cache under `home`, so a human-facing
    command (which starts a version check) makes no GitHub call."""
    keen = Path(home) / ".keenable"
    keen.mkdir(parents=True, exist_ok=True)
    (keen / ".update_check").write_text(json.dumps({
        "last_check": int(time.time()),
        "latest_version": "0.0.0",  # never newer than the installed build → no notice, no fetch
        "fetched": True,  # a confirmed version, so doctor trusts it too
    }))


def e2e_name() -> str:
    """A name no earlier run used: E2E_PREFIX plus 12 random hex digits."""
    return E2E_PREFIX + uuid.uuid4().hex[:12]


# Tests that rely on Unix-only behavior — the Unix-domain-socket daemon and the
# POSIX shell installer. On Windows the CLI stubs the daemon out and ships a
# PowerShell installer instead, so these self-skip there.
requires_posix = pytest.mark.skipif(
    os.name != "posix", reason="requires a POSIX platform (Unix daemon / shell installer / shell checks)"
)


def needs(tool: str) -> str:
    """The path of `tool` on PATH, or skip the test when it is not installed."""
    path = shutil.which(tool)
    if not path:
        pytest.skip(f"{tool} is not installed")
    return path


class Result:
    def __init__(self, proc: subprocess.CompletedProcess):
        self.code = proc.returncode
        self.out = proc.stdout
        self.err = proc.stderr

    def yaml(self) -> dict:
        data = yaml.safe_load(self.out)
        assert isinstance(data, dict), f"stdout is not a YAML map:\n{self.out[:500]}"
        return data

    def json(self) -> dict:
        """stdout of a `--json` run: exactly one line holding a JSON object."""
        # Count "\n" only: str.splitlines() also splits on U+2028/U+2029/U+0085,
        # which serde_json leaves unescaped inside strings taken from page text.
        assert self.out.endswith("\n") and self.out.count("\n") == 1, (
            f"--json is one line:\n{self.out[:500]}"
        )
        data = json.loads(self.out)
        assert isinstance(data, dict), f"stdout is not a JSON object:\n{self.out[:500]}"
        return data


ESC = "\x1b"


def assert_pretty_on_stdout(res: Result) -> None:
    """A successful `-p` run: the results on stdout, with no escape bytes
    (stdout is a pipe here), and the 👀 header on stderr."""
    assert res.code == 0, res.err
    assert res.out.strip(), "pretty results belong on stdout"
    assert ESC not in res.out, "no ANSI styling on a piped stdout"
    assert "keenable" in res.err


class Runner:
    """Runs the keenable binary under an isolated HOME."""

    def __init__(self, home: str, bin: str = BIN):
        self.home = home
        self.bin = bin

    def __call__(
        self,
        *args: str,
        key: bool = True,
        timeout: int = 90,
        env: dict | None = None,
        input: str | None = None,
        cwd: str | None = None,
    ) -> Result:
        cmd = [self.bin, *args]
        if key:
            assert API_KEY, "KEENABLE_API_KEY must be set for API tests"
        # KEENABLE_HOME redirects every keenable file path (config, daemon,
        # MCP client configs) under this temp dir. HOME is set too, but on
        # Windows `dirs::home_dir()` ignores it and queries the real profile —
        # KEENABLE_HOME is what actually isolates the run on every platform.
        overrides = env or {}
        env = {**os.environ, "HOME": self.home, "KEENABLE_HOME": self.home}
        # Tests control auth explicitly: key=True passes the suite's key in
        # KEENABLE_API_KEY (it overrides a stored key and skips the daemon;
        # `--api-key <KEY>` is refused, as other users can read arguments),
        # key=False keeps it out of the environment.
        env.pop("KEENABLE_API_KEY", None)
        if key:
            env["KEENABLE_API_KEY"] = API_KEY
        # The headless switches change what a command does (KEENABLE_YES skips
        # confirmations, KEENABLE_NON_INTERACTIVE turns `login` into step 1);
        # tests that want them pass them per call.
        env.pop("KEENABLE_YES", None)
        env.pop("KEENABLE_NON_INTERACTIVE", None)
        # An exported model id would attribute live calls to it, and an
        # unusable one adds a warning to stderr; tests that want it pass it.
        env.pop("KEENABLE_CLIENT_MODEL", None)
        # Set when the suite itself runs inside Claude Code; it makes
        # configure-mcp insist on an explicit --yes for Claude Code changes.
        env.pop("CLAUDECODE", None)
        # Per-call overrides; None removes the variable.
        for name, value in overrides.items():
            if value is None:
                env.pop(name, None)
            else:
                env[name] = value
        # The CLI always emits UTF-8 (YAML results, the 👀 brand mark). Decode
        # as UTF-8 explicitly: `text=True` alone uses the locale encoding, which
        # on Windows is cp1252 and chokes on any non-Latin-1 byte (e.g. the
        # continuation bytes of a “smart quote” in a result), killing the
        # reader thread and leaving stdout as None.
        return Result(subprocess.run(
            cmd, capture_output=True, text=True, encoding="utf-8",
            # No stdin unless `input` is given: an interactive prompt reached
            # by mistake (e.g. a configure/reset run that forgot --yes) must
            # fail fast on a non-terminal rather than hang the suite.
            input=input, stdin=subprocess.DEVNULL if input is None else None,
            env=env, timeout=timeout, cwd=cwd,
        ))


@pytest.fixture(scope="session")
def kn(tmp_path_factory) -> Runner:
    return Runner(str(tmp_path_factory.mktemp("keenable-home")))


@pytest.fixture
def kn_fresh(tmp_path) -> Runner:
    """Per-test HOME for tests that mutate config."""
    return Runner(str(tmp_path))


@pytest.fixture
def short_home(tmp_path):
    """A home dir under a short base path, for tests that exercise the daemon.

    The daemon's Unix-domain socket lives at `<home>/.keenable/daemon.sock`,
    and macOS caps `sun_path` at 104 bytes. pytest's default tmp dir on macOS
    (`/private/var/folders/...`) blows past that, so the daemon can't bind and
    silently falls back to direct HTTP — failing any "daemon started" assert.
    Anchor the home under `/tmp` on POSIX to keep the socket path short.
    Windows has no daemon, so the default `tmp_path` is fine there.
    """
    if os.name != "posix":
        yield str(tmp_path)
        return
    home = tempfile.mkdtemp(prefix="kn-e2e-", dir="/tmp")
    try:
        yield home
    finally:
        shutil.rmtree(home, ignore_errors=True)


# The MCP endpoint configure-mcp writes into client configs ({API_BASE}/mcp).
MCP_URL = "https://api.keenable.ai/mcp"
# The exception: a keyless Codex entry gets the public endpoint.
MCP_PUBLIC_URL = "https://api.keenable.ai/mcp-public"


@pytest.fixture
def kn_offline(tmp_path) -> Runner:
    """Per-test HOME with a fresh update-check cache, for `offline` tests.

    Human-facing commands (config, configure-mcp, reset, login) start a version
    check; the seeded cache answers it, so they make no GitHub call.
    """
    seed_update_cache(tmp_path)
    return Runner(str(tmp_path))


@pytest.fixture
def mcp(kn_offline) -> Runner:
    """Per-test HOME for configure-mcp / reset tests. The client config files
    they read and write all live under this home via KEENABLE_HOME."""
    return kn_offline


@pytest.fixture(scope="session")
def basic_search(kn) -> dict:
    """T-01 search output, reused by schema/count tests."""
    res = kn("search", SEARCH_QUERY)
    assert res.code == 0, res.err
    return res.yaml()


def results_of(data: dict) -> list:
    results = data.get("results")
    assert isinstance(results, list), f"missing results list: {list(data)}"
    return results


def search_results(kn, *args: str, key: bool = True) -> list:
    """Run a search and return its results list (asserts exit 0)."""
    res = kn("search", *args, key=key)
    assert res.code == 0, res.out + res.err
    return results_of(res.yaml())


def parse_ts(value) -> datetime:
    # PyYAML resolves unquoted ISO timestamps to datetime already.
    if isinstance(value, datetime):
        dt = value
    else:
        dt = datetime.fromisoformat(str(value).replace("Z", "+00:00"))
    return dt if dt.tzinfo else dt.replace(tzinfo=timezone.utc)


def host_of(url: str) -> str:
    return urlparse(url).hostname or ""


def host_under(host: str, domain: str) -> bool:
    return host == domain or host.endswith("." + domain)


def utc(y, m, d) -> datetime:
    return datetime(y, m, d, tzinfo=timezone.utc)
