"""The nightly's per-call retry of an organization's per-second 429
(tools/e2e/retry_rate_limit.py), with scripted results instead of the CLI."""

import importlib.util
import subprocess
from pathlib import Path

import pytest

_PATH = Path(__file__).resolve().parents[2] / "tools" / "e2e" / "retry_rate_limit.py"
_spec = importlib.util.spec_from_file_location("retry_rate_limit_under_test", _PATH)
plugin = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(plugin)

OK = (0, "data: []\n", "")
YAML_429 = (4, "error: Rate limit exceeded\ntype: rate_limit_error\ncode: rate_limit_per_second\n"
               "retry_after: 1\nstatus: 429\n",
            "error: Rate limit exceeded: Too many requests: this endpoint is limited to 20 RPS "
            "per organization. Retry after 1s\n")
JSON_429 = (4, '{"error":"Rate limit exceeded","code":"rate_limit_per_second","retry_after":3,"status":429}\n',
            "error: Rate limit exceeded. Retry after 3s\n")
PRETTY_429 = (4, "", "   ✗  Rate limit exceeded: Too many requests: this endpoint is limited to 20\n"
                     "      RPS per organization.\n\n"
                     "      Docs: https://docs.keenable.ai/errors#rate-limit-per-second\n")
PUBLIC_429 = (4, "code: public_rate_limit_per_second\nretry_after: 1\n", "")
PUBLIC_PRETTY_429 = (4, "", "Docs: https://docs.keenable.ai/errors#public-rate-limit-per-second\n")
PAID_429 = (4, "code: paid_rate_limit_per_second\n", "")
HOURLY_429 = (4, "code: public_rate_limit_hourly\n", "")
OTHER_EXIT = (8, "code: rate_limit_per_second\n", "")


@pytest.fixture
def scripted(monkeypatch):
    calls, slept = [], []

    def install(*answers):
        script = iter(answers)

        def fake_run(args, **kwargs):
            calls.append((args, kwargs))
            code, out, err = next(script)
            return subprocess.CompletedProcess(args, code, out, err)

        monkeypatch.setattr(plugin, "_original_run", fake_run)
        monkeypatch.setattr(plugin.time, "sleep", slept.append)
        monkeypatch.setattr(plugin, "retried", [])
        return calls, slept

    return install


@pytest.mark.offline
@pytest.mark.parametrize("answer", [YAML_429, JSON_429, PRETTY_429], ids=["yaml", "json", "pretty"])
def test_an_org_per_second_429_is_run_again_until_it_passes(scripted, answer):
    calls, slept = scripted(answer, OK)
    res = plugin.run(["/x/keenable", "monitors", "restore", "mon_1"], capture_output=True)
    assert res.returncode == 0
    assert len(calls) == 2
    assert calls[0] == calls[1]
    assert len(slept) == 1
    assert len(plugin.retried) == 1


@pytest.mark.offline
@pytest.mark.parametrize("answer", [PUBLIC_429, PUBLIC_PRETTY_429, PAID_429, HOURLY_429, OTHER_EXIT],
                         ids=["public", "public-pretty", "paid", "hourly", "not-exit-4"])
def test_other_failures_are_returned_at_once(scripted, answer):
    calls, slept = scripted(answer, OK)
    res = plugin.run(["keenable", "search", "q"], capture_output=True)
    assert res.returncode == answer[0]
    assert len(calls) == 1
    assert slept == []


@pytest.mark.offline
def test_retries_stop_after_the_limit(scripted):
    calls, slept = scripted(*[YAML_429] * (plugin.RETRIES + 1))
    res = plugin.run(["keenable", "monitors", "list"], capture_output=True)
    assert res.returncode == 4
    assert len(calls) == plugin.RETRIES + 1
    assert len(slept) == plugin.RETRIES


@pytest.mark.offline
def test_other_programs_are_never_run_twice(scripted):
    calls, _ = scripted(YAML_429, OK)
    res = plugin.run(["/usr/bin/pwsh", "-c", "x"], capture_output=True)
    assert res.returncode == 4
    assert len(calls) == 1


@pytest.mark.offline
def test_the_wait_follows_retry_after_within_bounds():
    done = lambda out, err="": subprocess.CompletedProcess([], 4, out, err)
    assert plugin.wait_seconds(done("retry_after: 1\n")) == 2
    assert plugin.wait_seconds(done('{"retry_after":3}')) == 4
    assert plugin.wait_seconds(done("", "Retry after 2s, or run")) == 3
    assert plugin.wait_seconds(done("")) == 2
    assert plugin.wait_seconds(done("retry_after: 3600\n")) == plugin.MAX_WAIT


@pytest.mark.offline
def test_the_api_key_is_left_out_of_the_summary():
    line = plugin._describe(["/x/keenable", "monitors", "list", "--api-key", "keen_secret_abc"])
    assert line == "keenable monitors list --api-key"
