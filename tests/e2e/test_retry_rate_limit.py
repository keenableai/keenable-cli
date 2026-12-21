"""The nightly's per-call retry of an organization's per-second 429
(tools/e2e/retry_rate_limit.py), with scripted results instead of the CLI."""

import importlib.util
import subprocess
from pathlib import Path
from types import SimpleNamespace

import pytest

_PATH = Path(__file__).resolve().parents[2] / "tools" / "e2e" / "retry_rate_limit.py"
_spec = importlib.util.spec_from_file_location("retry_rate_limit_under_test", _PATH)
plugin = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(plugin)

DOCS = "https://docs.keenable.ai/errors#rate-limit-per-second"
OK = (0, "data: []\n", "")
YAML_429 = (4, "error: Rate limit exceeded\ntype: rate_limit_error\ncode: rate_limit_per_second\n"
               "retry_after: 1\nstatus: 429\n",
            "error: Rate limit exceeded: Too many requests: this endpoint is limited to 20 RPS "
            "per organization. Retry after 1s\n")
JSON_429 = (4, '{"error":"Rate limit exceeded","code":"rate_limit_per_second","retry_after":3,"status":429}\n',
            "error: Rate limit exceeded. Retry after 3s\n")
PRETTY_429 = (4, "", "   ✗  Rate limit exceeded: Too many requests: this endpoint is limited to 20\n"
                     "      RPS per organization.\n\n"
                     "      Rate limit reached for your API key. Retry after 1s, or run keenable login\n"
                     f"      Docs: {DOCS}\n")
PUBLIC_429 = (4, "code: public_rate_limit_per_second\nretry_after: 1\nstatus: 429\n", "")
PUBLIC_PRETTY_429 = (4, "", "Docs: https://docs.keenable.ai/errors#public-rate-limit-per-second\n")
PAID_429 = (4, "code: paid_rate_limit_per_second\nstatus: 429\n", "")
HOURLY_429 = (4, "code: public_rate_limit_hourly\nstatus: 429\n", "")
WRONG_STATUS = (4, "type: rate_limit_error\ncode: rate_limit_per_second\nretry_after: 1\nstatus: 500\n", "")
CODE_ELSEWHERE = (4, "code: invalid_request\nmessage: see rate_limit_per_second\nstatus: 429\n", "")
OTHER_EXIT = (8, "code: rate_limit_per_second\nstatus: 429\n", "")
LONG_WAIT = (4, "code: rate_limit_per_second\nretry_after: 60\nstatus: 429\n", "")
LONG_WAIT_PRETTY = (4, "", f"Rate limit reached. Retry after 1m (60s), or run keenable login\nDocs: {DOCS}\n")
V012_429 = (4, "error: Rate limit exceeded\ntype: rate_limit_error\ncode: rate_limit_per_second\n"
               "retry_after: 1\nhint: Rate limit reached for your API key. Retry after 1s, or run "
               "`keenable login` to switch accounts.\n", "")
V012_500 = (4, "type: rate_limit_error\ncode: rate_limit_per_second\nretry_after: 1\n", "")
COLORED_PRETTY_429 = (4, "", "\x1b[31m   ✗  Rate limit exceeded\x1b[0m\n"
                             "\x1b[2m      Rate limit reached for your API key. Retry after 1s\x1b[0m\n"
                             f"\x1b[2m      Docs: {DOCS}\x1b[0m\n")
WAIT = lambda s: (4, f"code: rate_limit_per_second\nretry_after: {s}\nstatus: 429\n", "")
KEY = "keen_secret_abc"


@pytest.fixture
def scripted(monkeypatch):
    calls, slept = [], []

    def install(*answers, nodeid="tests/e2e/test_monitors.py::test_x", retry=True):
        script = iter(answers)

        def fake_run(args, **kwargs):
            calls.append((args, kwargs))
            code, out, err = next(script)
            return subprocess.CompletedProcess(args, code, out, err)

        monkeypatch.setattr(plugin, "_original_run", fake_run)
        monkeypatch.setattr(plugin.time, "sleep", slept.append)
        monkeypatch.setattr(plugin, "retried", [])
        monkeypatch.setattr(plugin, "current_test", {"nodeid": nodeid, "retry": retry})
        return calls, slept

    return install


@pytest.mark.offline
@pytest.mark.parametrize(("answer", "wait"), [(YAML_429, 2), (JSON_429, 4), (PRETTY_429, 2), (V012_429, 2), (COLORED_PRETTY_429, 2)],
                         ids=["yaml", "json", "pretty", "v0.12.0-no-status", "pretty-colored"])
def test_an_org_per_second_429_is_run_again_until_it_passes(scripted, answer, wait):
    calls, slept = scripted(answer, OK)
    res = plugin.run(["/x/keenable", "monitors", "restore", "mon_1"], capture_output=True)
    assert res.returncode == 0
    assert len(calls) == 2
    assert calls[0] == calls[1]
    assert slept == [wait]


@pytest.mark.offline
@pytest.mark.parametrize(
    "answer",
    [PUBLIC_429, PUBLIC_PRETTY_429, PAID_429, HOURLY_429, WRONG_STATUS, V012_500, CODE_ELSEWHERE, OTHER_EXIT],
    ids=["public", "public-pretty", "paid", "hourly", "status-500", "v0.12.0-no-429-hint",
         "code-only-in-text", "not-exit-4"],
)
def test_other_failures_are_returned_at_once(scripted, answer):
    calls, slept = scripted(answer, OK)
    res = plugin.run(["keenable", "search", "q"], capture_output=True)
    assert res.returncode == answer[0]
    assert len(calls) == 1
    assert slept == []


@pytest.mark.offline
@pytest.mark.parametrize("answer", [LONG_WAIT, LONG_WAIT_PRETTY], ids=["yaml", "pretty"])
def test_a_wait_over_the_budget_is_not_shortened_but_returned(scripted, answer):
    calls, slept = scripted(answer, OK)
    res = plugin.run(["keenable", "monitors", "list"], capture_output=True)
    assert res.returncode == 4
    assert len(calls) == 1
    assert slept == []


@pytest.mark.offline
@pytest.mark.parametrize(("seconds", "slept"), [(9, [10]), (10, [10]), (11, [])])
def test_the_wait_never_exceeds_the_budget(scripted, seconds, slept):
    calls, actual = scripted(WAIT(seconds), OK)
    plugin.run(["keenable", "monitors", "list"], capture_output=True)
    assert actual == slept
    assert len(calls) == (2 if slept else 1)


@pytest.mark.offline
def test_retries_stop_after_the_limit(scripted):
    calls, slept = scripted(*[YAML_429] * (plugin.RETRIES + 1))
    res = plugin.run(["keenable", "monitors", "list"], capture_output=True)
    assert res.returncode == 4
    assert len(calls) == plugin.RETRIES + 1
    assert len(slept) == plugin.RETRIES


@pytest.mark.offline
def test_a_test_that_checks_errors_or_timing_sees_the_refusal(scripted):
    calls, slept = scripted(YAML_429, OK, retry=False)
    res = plugin.run(["keenable", "search", "q"], capture_output=True)
    assert res.returncode == 4
    assert len(calls) == 1
    assert slept == []


@pytest.mark.offline
def test_other_programs_are_never_run_twice(scripted):
    calls, _ = scripted(YAML_429, OK)
    res = plugin.run(["/usr/bin/pwsh", "-c", "x"], capture_output=True)
    assert res.returncode == 4
    assert len(calls) == 1


@pytest.mark.offline
@pytest.mark.parametrize("args", [
    ["/x/keenable", "monitors", "list", "--api-key", KEY],
    ["/x/keenable", "monitors", "list", f"--api-key={KEY}"],
    ["/x/keenable", "monitors", "list", "--api-key", f"  {KEY}"],
    f"keenable monitors list --api-key {KEY}",
], ids=["separate", "attached", "leading-space", "shell-string"])
def test_the_summary_names_the_test_and_never_the_arguments(scripted, args):
    scripted(YAML_429, OK)
    plugin.run(args, capture_output=True, shell=isinstance(args, str))
    assert plugin.retried == ["tests/e2e/test_monitors.py::test_x: waited 2s"]
    assert KEY not in "".join(plugin.retried)


def _item(filename, *markers):
    return SimpleNamespace(
        path=Path("tests/e2e") / filename,
        get_closest_marker=lambda name: name if name in markers else None,
    )


@pytest.mark.offline
@pytest.mark.parametrize(("item", "allowed"), [
    (_item("test_monitors.py"), True),
    (_item("test_search.py", "semantic"), True),
    (_item("test_security.py"), False),
    (_item("test_rate_limit_errors.py"), False),
    (_item("test_latency.py"), False),
    (_item("test_search.py", "latency"), False),
], ids=["monitors", "semantic", "security", "rate-limit-errors", "latency-module", "latency-marker"])
def test_retries_are_off_where_the_test_checks_the_refusal_or_timing(item, allowed):
    assert plugin.retries_allowed(item) is allowed
