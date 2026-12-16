"""`keenable feedback`: what the CLI checks before any request.

Offline: every case here fails at argument parsing (exit 2) or is help text,
so nothing reaches the API. What the CLI sends and how it prints answers and
errors is covered against a loopback stub in `tests/feedback_stub.rs`.
"""

import pytest

pytestmark = pytest.mark.offline


def test_help_names_the_targets_the_verdict_and_the_result_labels(kn_offline):
    res = kn_offline("feedback", "--help", key=False)
    assert res.code == 0, res.err
    for flag in ("--search", "--fetch", "--session", "--monitor", "--delivery",
                 "--positive", "--negative", "--result", "--comment",
                 "--json", "--jq", "--pretty", "--api-key"):
        assert flag in res.out, f"{flag} missing from --help"
    assert "fbk_" in res.out


def test_top_level_help_lists_feedback(kn_offline):
    res = kn_offline("--help", key=False)
    assert res.code == 0, res.err
    assert "feedback" in res.out


@pytest.mark.parametrize("args", [
    ("--positive",),
    ("--search", "a"),
    ("--search", "a", "--fetch", "b", "--positive"),
    ("--search", "a", "--positive", "--negative"),
    ("--search", "", "--positive"),
    ("--search", "a", "--positive", "--result", "2"),
    ("--search", "a", "--positive", "--result", ":+"),
    ("--search", "a", "--positive", "--result", "a.2:x"),
    ("--search", "a", "--positive", "-p", "--json"),
])
def test_usage_errors_exit_2_without_a_request(kn_offline, args):
    # An unroutable API address: a request would fail with exit 7, not 2.
    res = kn_offline("feedback", *args, key=False,
                     env={"KEENABLE_API_URL": "http://127.0.0.1:9"})
    assert res.code == 2, res.err
    assert res.out == ""
