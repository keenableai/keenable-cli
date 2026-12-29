"""`keenable update` — self-update guard rails, and the `--check` dry run.

The real download path would replace the binary under test, so the suite
only exercises the deterministic no-receipt path: AXOUPDATER_CONFIG_PATH
points at an empty dir, so the CLI must refuse and hint at the installer.
`--check` installs nothing, so it runs for real against GitHub.
"""

import hashlib
import os
import shutil

import pytest

from conftest import BIN


@pytest.mark.offline
def test_update_without_receipt_fails_with_hint(kn_fresh, tmp_path, monkeypatch):
    monkeypatch.setenv("AXOUPDATER_CONFIG_PATH", str(tmp_path / "no-receipt"))
    res = kn_fresh("update", key=False)
    assert res.code == 1
    err = " ".join(res.err.split())  # undo the terminal word-wrap
    assert "cannot self-update" in err
    assert "Reinstall with" in err


# `keenable update --check` asks the GitHub releases API for the latest
# version. GitHub limits unauthenticated calls per IP address (60 an hour),
# which shared CI runners can exhaust. Only that limit (the CLI's rate-limit
# hint) skips these tests: any other exit 7, such as a wrong release URL or
# an unreadable tag, fails them.
CHECK_KEYS = ["current", "latest", "update_available", "install_method", "update_command"]


def _binary_path() -> str:
    path = shutil.which(BIN) or BIN
    return os.path.realpath(path)


def _fingerprint(path: str) -> tuple:
    st = os.stat(path)
    with open(path, "rb") as f:
        digest = hashlib.sha256(f.read()).hexdigest()
    return (st.st_size, st.st_mtime_ns, digest)


def _check_or_skip(kn_fresh, *args):
    res = kn_fresh("update", "--check", *args, key=False)
    text = " ".join((res.out + res.err).split())
    if res.code == 7 and "limits how often one IP address can call its API" in text:
        pytest.skip(f"GitHub rate limit: {res.err.strip()}")
    return res


def test_update_check_json_shape(kn_fresh):
    res = _check_or_skip(kn_fresh, "--json")
    assert res.code == 0, res.err
    data = res.json()
    assert list(data) == CHECK_KEYS
    version = kn_fresh("--version", key=False).out.split()[-1]
    assert data["current"] == version
    assert data["latest"] and not data["latest"].startswith("v")
    assert isinstance(data["update_available"], bool)
    assert data["install_method"] in ("installer", "homebrew", "npm", "other")
    expected = {
        "installer": "keenable update",
        "homebrew": "brew update && brew upgrade keenable-cli",
    }
    if data["install_method"] == "npm":
        # Global install, a project's dependency, or a copy npx cached.
        assert data["update_command"] in (
            "npm install -g @keenable/cli@latest",
            "npm install @keenable/cli@latest",
            "npx @keenable/cli@latest",
        )
    elif data["install_method"] in expected:
        assert data["update_command"] == expected[data["install_method"]]
    else:
        assert "keenable-cli-installer" in data["update_command"]


def test_update_check_human_output_on_stderr(kn_fresh):
    res = _check_or_skip(kn_fresh)
    assert res.code == 0, res.err
    assert res.out == ""
    err = " ".join(res.err.split())
    assert "keenable update --check" in err
    assert "Installed with" in err


def test_update_check_never_modifies_the_binary(kn_fresh, tmp_path, monkeypatch):
    # Even with no receipt (the path where `update` itself refuses), --check
    # only reads: the binary stays byte-for-byte the same.
    monkeypatch.setenv("AXOUPDATER_CONFIG_PATH", str(tmp_path / "no-receipt"))
    path = _binary_path()
    before = _fingerprint(path)
    res = _check_or_skip(kn_fresh, "--json")
    assert res.code == 0, res.err
    assert _fingerprint(path) == before


@pytest.mark.offline
def test_update_json_requires_check(kn_fresh):
    res = kn_fresh("update", "--json", key=False)
    assert res.code == 2
    assert "--check" in res.err
