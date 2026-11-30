"""T-37..T-40 — config. Each test gets its own HOME (kn_fresh) so mutable
config state never bleeds into other tests."""

import pytest


@pytest.mark.offline
def test_set_get_unset_roundtrip(kn_offline):
    res = kn_offline("config", "set", "default_search_mode", "realtime", key=False)
    assert res.code == 0
    assert "default_search_mode = realtime" in res.err

    res = kn_offline("config", "get", "default_search_mode", key=False)
    assert res.code == 0
    assert res.out.strip() == "realtime"

    res = kn_offline("config", "unset", "default_search_mode", key=False)
    assert res.code == 0
    assert "default_search_mode unset" in res.err

    res = kn_offline("config", key=False)
    assert "default_search_mode (not set" in res.err


@pytest.mark.offline
def test_list_all(kn_offline):
    res = kn_offline("config", key=False)
    assert res.code == 0
    assert "default_search_mode" in res.err
    assert "forced_search_mode" in res.err
    assert "realtime, pro" in res.err


@pytest.mark.offline
def test_invalid_value(kn_offline):
    res = kn_offline("config", "set", "default_search_mode", "bogus", key=False)
    assert res.code == 2  # usage error, like clap's
    assert 'Invalid value "bogus"' in res.err
    assert "Allowed: realtime, pro" in res.err


@pytest.mark.offline
def test_unknown_key_is_usage_error(kn_offline):
    for args in (("set", "nonsense", "1"), ("get", "nonsense"), ("unset", "nonsense")):
        res = kn_offline("config", *args, key=False)
        assert res.code == 2, args
        assert 'Unknown config key "nonsense"' in res.err
        assert "default_search_mode" in res.err


@pytest.mark.offline
def test_skip_setup_confirmation_is_shown_and_can_be_unset(kn_offline):
    """ "Proceed and don't ask again" stores a boolean; `config` shows it and
    `config unset` turns the configure-mcp question back on."""
    import json
    from pathlib import Path

    cfg = Path(kn_offline.home) / ".keenable" / "config.json"
    cfg.write_text(json.dumps({"skip_setup_confirmation": True}))

    res = kn_offline("config", key=False)
    assert res.code == 0, res.err
    assert "skip_setup_confirmation = true" in res.err

    res = kn_offline("config", "get", "skip_setup_confirmation", key=False)
    assert res.code == 0 and res.out.strip() == "true"

    res = kn_offline("config", "unset", "skip_setup_confirmation", key=False)
    assert res.code == 0, res.err
    assert "skip_setup_confirmation" not in json.loads(cfg.read_text())

    res = kn_offline("config", "set", "skip_setup_confirmation", "false", key=False)
    assert res.code == 0, res.err
    assert json.loads(cfg.read_text())["skip_setup_confirmation"] is False

    res = kn_offline("config", "set", "skip_setup_confirmation", "yes", key=False)
    assert res.code == 2
    assert "Allowed: true, false" in res.err


# A closed local port: the search fails after the mode is chosen, so only
# stderr matters and no key or network is needed. No proxy, so nothing
# leaves the machine.
CLOSED_API = {
    "KEENABLE_API_URL": "http://127.0.0.1:9",
    **{v: None for v in ("HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy",
                         "ALL_PROXY", "all_proxy")},
    "NO_PROXY": "127.0.0.1,localhost",
    "no_proxy": "127.0.0.1,localhost",
}


@pytest.mark.offline
def test_forced_mode_that_drops_a_different_flag_warns(kn_offline):
    assert kn_offline("config", "set", "forced_search_mode", "pro", key=False).code == 0
    res = kn_offline("search", "x", "--mode", "realtime", key=False, env=CLOSED_API)
    assert ("warning: --mode realtime ignored: forced_search_mode is pro "
            "(keenable config unset forced_search_mode)") in res.err
    assert "ignored" not in res.out


@pytest.mark.offline
@pytest.mark.parametrize("flags", [["--mode", "pro"], []])
def test_forced_mode_matching_or_without_a_flag_does_not_warn(kn_offline, flags):
    assert kn_offline("config", "set", "forced_search_mode", "pro", key=False).code == 0
    res = kn_offline("search", "x", *flags, key=False, env=CLOSED_API)
    assert "ignored" not in res.err


def test_forced_mode_overrides_flag(kn_fresh):
    assert kn_fresh("config", "set", "forced_search_mode", "realtime", key=False).code == 0
    res = kn_fresh("search", "x", "--mode", "pro")
    # Check the exit first: an API error body has no "mode", and a bare
    # KeyError hid the cause (macOS nightly, 2026-11-27).
    assert res.code == 0, res.err
    data = res.yaml()
    assert data["mode"] == "realtime"


def test_default_search_mode_applies_without_flag(kn_fresh):
    assert kn_fresh("config", "set", "default_search_mode", "realtime", key=False).code == 0
    res = kn_fresh("search", "x")
    # Check the exit first: an API error body has no "mode", and a bare
    # KeyError hid the cause (macOS nightly, 2026-11-27).
    assert res.code == 0, res.err
    data = res.yaml()
    assert data["mode"] == "realtime"
