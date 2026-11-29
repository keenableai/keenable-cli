"""`keenable completion <SHELL>`: shell completion scripts.

Local only (no API call, no key): each script is checked by the shell that
reads it when that shell is installed, and skipped otherwise.
"""

import os
import shutil
import subprocess

import pytest

pytestmark = pytest.mark.offline

SHELLS = ("bash", "zsh", "fish", "powershell", "elvish")

# The external shells are only run on POSIX: on Windows `bash` on PATH can be
# the WSL launcher, which fails without a distribution installed.
posix_shell = pytest.mark.skipif(os.name != "posix", reason="shell checks run on POSIX only")


def script_file(kn, shell, tmp_path):
    res = kn("completion", shell, key=False)
    assert res.code == 0, res.err
    path = tmp_path / f"keenable.{shell}"
    path.write_text(res.out, encoding="utf-8")
    return path


def needs(shell):
    path = shutil.which(shell)
    if not path:
        pytest.skip(f"{shell} is not installed")
    return path


@pytest.mark.parametrize("shell", SHELLS)
def test_completion_prints_a_script(kn, shell):
    res = kn("completion", shell, key=False)
    assert res.code == 0, res.err
    assert res.err == "", "completion prints nothing but the script (no update notice)"
    assert "keenable" in res.out
    for sub in ("search", "fetch", "monitors", "completion"):
        assert sub in res.out, f"{shell} script misses the {sub} subcommand"
    # The internal daemon subcommand is hidden: its about text (and bash case
    # label) must not reach any script.
    assert "Run the background daemon" not in res.out
    assert "keenable__daemon" not in res.out


@posix_shell
def test_bash_script_parses_and_completes(kn, tmp_path):
    bash = needs("bash")
    path = script_file(kn, "bash", tmp_path)
    check = subprocess.run([bash, "-n", str(path)], capture_output=True, text=True)
    assert check.returncode == 0, check.stderr
    # Source it and complete `keenable <Tab>` and `keenable completion <Tab>`.
    probe = (
        f'source "{path}" && complete -p keenable && '
        'COMP_WORDS=(keenable ""); COMP_CWORD=1; _keenable keenable "" keenable; '
        'echo "top: ${COMPREPLY[*]}"; '
        'COMP_WORDS=(keenable completion ""); COMP_CWORD=2; _keenable keenable "" completion; '
        'echo "shells: ${COMPREPLY[*]}"'
    )
    res = subprocess.run([bash, "--norc", "--noprofile", "-c", probe], capture_output=True, text=True)
    assert res.returncode == 0, res.stderr
    assert "-F _keenable keenable" in res.stdout
    top = next(line for line in res.stdout.splitlines() if line.startswith("top: ")).split()
    for sub in ("search", "fetch", "login", "monitors", "completion"):
        assert sub in top, f"`keenable <Tab>` misses {sub}: {top}"
    assert "daemon" not in top
    shells = next(line for line in res.stdout.splitlines() if line.startswith("shells: ")).split()
    for shell in SHELLS:
        assert shell in shells, f"`keenable completion <Tab>` misses {shell}: {shells}"


@posix_shell
def test_zsh_script_parses(kn, tmp_path):
    zsh = needs("zsh")
    path = script_file(kn, "zsh", tmp_path)
    check = subprocess.run([zsh, "-n", str(path)], capture_output=True, text=True)
    assert check.returncode == 0, check.stderr


@posix_shell
def test_fish_script_parses(kn, tmp_path):
    fish = needs("fish")
    path = script_file(kn, "fish", tmp_path)
    check = subprocess.run([fish, "--no-execute", str(path)], capture_output=True, text=True)
    assert check.returncode == 0, check.stderr


def test_completion_unknown_shell_is_a_usage_error(kn):
    res = kn("completion", "tcsh", key=False)
    assert res.code == 2
    assert "invalid value 'tcsh'" in res.err
    assert res.out == ""


def test_completion_needs_a_shell(kn):
    res = kn("completion", key=False)
    assert res.code == 2
    assert "<SHELL>" in res.err


def test_completion_in_top_level_help(kn):
    res = kn("--help", key=False)
    assert res.code == 0
    assert "keenable completion <SHELL>" in res.out
