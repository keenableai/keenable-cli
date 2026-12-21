"""Pytest plugin for the nightly e2e workflow: retry one rate-limited CLI call.

Every leg of the nightly shares one KEENABLE_API_KEY, so its organization's
per-second limits (20 RPS for every non-search endpoint, monitors included)
are shared with whatever else that organization calls. A `keenable` call
refused with HTTP 429 `rate_limit_per_second` is run again after its
retry_after, up to RETRIES times. The API refuses such a request before
acting on it, so running it again is what the API asks for.

What counts as that refusal:
- machine output (YAML or JSON on stdout): an error object whose `code` is
  `rate_limit_per_second` and whose `status` is 429, with exit code 4. CLIs
  before 0.13.0 print no `status`; for them the object's `hint` must be the
  one those CLIs give only to a keyed HTTP 429 (KEYED_429_HINT);
- pretty output (nothing parseable on stdout): exit code 4 and the catalog's
  docs link for that code on stderr, colors stripped.

Only that call is repeated: a test is never rerun, so a failure the test
found elsewhere still fails, and no second monitor is created. A call is
returned as it is, with no retry, when:
- it is any other failure, other 429s included;
- the server asks for a wait over MAX_WAIT seconds (the wait itself, cushion
  included, never exceeds MAX_WAIT);
- its test checks error output or timing (NO_RETRY_MODULES, the `latency`
  marker), where the refused answer is what the test must see.

The summary lists the test and the wait, never the command or its arguments.

The workflow loads it with `-p retry_rate_limit` from the workflow's own
commit, so release legs, which run the tests of their tag, get it too.
"""

import json
import os
import re
import subprocess
import time

import pytest
import yaml

RETRIES = 3
MAX_WAIT = 10
RATE_LIMITED_EXIT = 4
CODE = "rate_limit_per_second"
DOCS_LINK = "https://docs.keenable.ai/errors#rate-limit-per-second"
KEYED_429_HINT = "Rate limit reached for your API key."
NO_RETRY_MODULES = frozenset({"test_security.py", "test_rate_limit_errors.py", "test_latency.py"})
NO_RETRY_MARKERS = ("latency",)

RETRY_PHRASE = re.compile(r"Retry after (?:[^()\n]*?\((\d+)s\)|(\d+)s)")
ANSI = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")

_original_run = subprocess.run
retried: list[str] = []
current_test = {"nodeid": None, "retry": True}


def _text(value) -> str:
    if value is None:
        return ""
    if isinstance(value, bytes):
        return value.decode("utf-8", "replace")
    return value


def _runs_keenable(args) -> bool:
    if isinstance(args, (str, bytes)):
        return "keenable" in _text(args)
    try:
        first = os.fspath(list(args)[0])
    except (IndexError, TypeError):
        return False
    return os.path.basename(_text(first)).startswith("keenable")


def _envelope(stdout: str):
    text = stdout.strip()
    if not text:
        return None
    for parse in (json.loads, yaml.safe_load):
        try:
            value = parse(text)
        except (ValueError, yaml.YAMLError):
            continue
        if isinstance(value, dict):
            return value
    return None


def _is_429(envelope: dict) -> bool:
    if "status" in envelope:
        status = envelope["status"]
        return status == 429 and not isinstance(status, bool)
    hint = envelope.get("hint")
    return isinstance(hint, str) and hint.startswith(KEYED_429_HINT)


def retry_after(result) -> int | None:
    """The wait a refused call asks for, or None when it is not that refusal."""
    if result.returncode != RATE_LIMITED_EXIT:
        return None
    envelope = _envelope(_text(result.stdout))
    if envelope is not None:
        if envelope.get("code") != CODE or not _is_429(envelope):
            return None
        seconds = envelope.get("retry_after")
        return seconds if isinstance(seconds, int) and not isinstance(seconds, bool) else 1
    stderr = ANSI.sub("", _text(result.stderr))
    if DOCS_LINK not in stderr.split():
        return None
    found = RETRY_PHRASE.search(" ".join(stderr.split()))
    return int(found.group(1) or found.group(2)) if found else 1


def run(*popenargs, **kwargs):
    result = _original_run(*popenargs, **kwargs)
    args = popenargs[0] if popenargs else kwargs.get("args")
    if not current_test["retry"] or not _runs_keenable(args):
        return result
    for _ in range(RETRIES):
        seconds = retry_after(result)
        if seconds is None or seconds > MAX_WAIT:
            break
        wait = min(max(seconds, 1) + 1, MAX_WAIT)
        retried.append(f"{current_test['nodeid'] or '(outside a test)'}: waited {wait}s")
        time.sleep(wait)
        result = _original_run(*popenargs, **kwargs)
    return result


def retries_allowed(item) -> bool:
    if item.path.name in NO_RETRY_MODULES:
        return False
    return not any(item.get_closest_marker(name) for name in NO_RETRY_MARKERS)


def pytest_configure(config):
    subprocess.run = run


def pytest_unconfigure(config):
    subprocess.run = _original_run


@pytest.hookimpl(tryfirst=True)
def pytest_runtest_setup(item):
    current_test["nodeid"] = item.nodeid
    current_test["retry"] = retries_allowed(item)


def pytest_runtest_logfinish(nodeid, location):
    current_test["nodeid"] = None
    current_test["retry"] = True


def pytest_terminal_summary(terminalreporter):
    if retried:
        terminalreporter.section("rate_limit_per_second retries")
        for line in retried:
            terminalreporter.write_line(line)
