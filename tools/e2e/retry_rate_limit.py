"""Pytest plugin for the nightly e2e workflow: retry one rate-limited CLI call.

Every leg of the nightly shares one KEENABLE_API_KEY, so its organization's
per-second limits (20 RPS for every non-search endpoint, monitors included)
are shared with whatever else that organization calls. A `keenable` call
that exits 4 (rate limited) with the code `rate_limit_per_second` is run
again after its retry_after, up to RETRIES times. The API refuses such a
request before acting on it, so running it again is what the API asks for.

Only that call is repeated: a test is never rerun, so a failure the test
found elsewhere still fails, and no second monitor is created. Other 429s
(`public_rate_limit_per_second`, `paid_rate_limit_per_second`, hourly or
credit limits) pass through unchanged.

The workflow loads it with `-p retry_rate_limit` from the workflow's own
commit, so release legs, which run the tests of their tag, get it too.
"""

import os
import re
import subprocess
import time

RETRIES = 3
MAX_WAIT = 10
RATE_LIMITED_EXIT = 4

CODE = re.compile(r"(?<![\w-])rate[_-]limit[_-]per[_-]second(?![\w-])")
RETRY_AFTER = re.compile(r"""["']?retry_after["']?\s*:\s*(\d+)""")
RETRY_PHRASE = re.compile(r"Retry after (\d+)s")

_original_run = subprocess.run
retried: list[str] = []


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


def is_org_rate_limited(result) -> bool:
    """A finished call refused by an organization's per-second limit."""
    if result.returncode != RATE_LIMITED_EXIT:
        return False
    return CODE.search(_text(result.stdout) + "\n" + _text(result.stderr)) is not None


def wait_seconds(result) -> int:
    text = _text(result.stdout) + "\n" + _text(result.stderr)
    found = RETRY_AFTER.search(text) or RETRY_PHRASE.search(text)
    seconds = int(found.group(1)) if found else 1
    return min(max(seconds, 1) + 1, MAX_WAIT)


def run(*popenargs, **kwargs):
    result = _original_run(*popenargs, **kwargs)
    args = popenargs[0] if popenargs else kwargs.get("args")
    if not _runs_keenable(args):
        return result
    for _ in range(RETRIES):
        if not is_org_rate_limited(result):
            break
        wait = wait_seconds(result)
        retried.append(f"{_describe(args)} (waited {wait}s)")
        time.sleep(wait)
        result = _original_run(*popenargs, **kwargs)
    return result


def _describe(args) -> str:
    if isinstance(args, (str, bytes)):
        return _text(args)
    words = [os.path.basename(_text(os.fspath(a))) if i == 0 else _text(os.fspath(a))
             for i, a in enumerate(args)]
    return " ".join(w for w in words if not w.startswith("keen_"))


def pytest_configure(config):
    subprocess.run = run


def pytest_unconfigure(config):
    subprocess.run = _original_run


def pytest_terminal_summary(terminalreporter):
    if retried:
        terminalreporter.section("rate_limit_per_second retries")
        for line in retried:
            terminalreporter.write_line(line)
