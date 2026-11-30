"""`keenable completion <SHELL>`: shell completion scripts.

Local only (no API call, no key): each script is checked by the shell that
reads it when that shell is installed, and skipped otherwise.
"""

import os
import shutil
import subprocess

import pytest
from conftest import requires_posix

pytestmark = pytest.mark.offline

SHELLS = ("bash", "zsh", "fish", "powershell", "elvish")

# The external shells are only run on POSIX (`requires_posix`): on Windows
# `bash` on PATH can be the WSL launcher, which fails without a distribution
# installed.


def script_file(kn, shell, tmp_path):
    res = kn("completion", shell, key=False)
    assert res.code == 0, res.err
    # PowerShell only runs a file as a script when it ends in .ps1.
    ext = "ps1" if shell == "powershell" else shell
    path = tmp_path / f"keenable.{ext}"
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


@requires_posix
@pytest.mark.parametrize("shell,flag", [("bash", "-n"), ("zsh", "-n"), ("fish", "--no-execute")])
def test_script_parses(kn, tmp_path, shell, flag):
    exe = needs(shell)
    path = script_file(kn, shell, tmp_path)
    check = subprocess.run([exe, flag, str(path)], capture_output=True, text=True)
    assert check.returncode == 0, check.stderr


@requires_posix
def test_bash_script_completes(kn, tmp_path):
    bash = needs("bash")
    path = script_file(kn, "bash", tmp_path)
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


@requires_posix
def test_bash_completes_flags_after_a_positional(kn, tmp_path):
    bash = needs("bash")
    path = script_file(kn, "bash", tmp_path)
    probe = (
        f'source "{path}" && '
        'COMP_WORDS=(keenable search rust --pre); COMP_CWORD=3; _keenable keenable --pre rust; '
        'echo "${COMPREPLY[*]}"'
    )
    res = subprocess.run([bash, "--norc", "--noprofile", "-c", probe], capture_output=True, text=True)
    assert res.returncode == 0, res.stderr
    assert "--pretty" in res.stdout.split(), res.stdout


# Runs wherever pwsh is installed (GitHub's Linux, macOS and Windows runners
# have it). `TabExpansion2` is what PowerShell calls on Tab. PowerShell only
# runs a native completer for a command it can resolve, so `keenable` must be
# on PATH; `$ErrorActionPreference = 'Stop'` turns an error while loading the
# script into a non-zero exit instead of silently empty completions.
@pytest.mark.parametrize(
    "line,cursor,expected,absent",
    [
        ("keenable ", None, "search", "daemon"),
        # A positional (the query) before the flag: clap_complete's own loop
        # looked up `keenable;search;rust` and offered nothing.
        ("keenable search rust --pre", None, "--pretty", None),
        ("keenable -v monitors cre", None, "create", None),
        ("keenable monitors get abc --js", None, "--json", None),
        # The cursor on the empty word between the two spaces: the words to
        # its right must not count, so this completes top-level subcommands.
        ("keenable  monitors create", 9, "search", "--every"),
    ],
)
def test_powershell_completes(kn, tmp_path, line, cursor, expected, absent):
    pwsh = needs("pwsh")
    path = script_file(kn, "powershell", tmp_path)
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    exe = "keenable.exe" if os.name == "nt" else "keenable"
    src = shutil.which(kn.bin)
    assert src, f"keenable binary not found: {kn.bin}"
    shutil.copy(src, bin_dir / exe)
    probe = (
        "$ErrorActionPreference = 'Stop'; "
        f". '{path}'; "
        "if (-not (Get-Command keenable -CommandType Application)) { throw 'keenable not on PATH' }; "
        f"(TabExpansion2 -inputScript '{line}' -cursorColumn {len(line) if cursor is None else cursor}).CompletionMatches"
        " | ForEach-Object { $_.CompletionText }"
    )
    env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}"}
    res = subprocess.run(
        [pwsh, "-NoProfile", "-NonInteractive", "-Command", probe],
        capture_output=True,
        text=True,
        env=env,
    )
    assert res.returncode == 0, res.stderr
    got = res.stdout.split()
    assert expected in got, f"`{line}<Tab>` gave {got}; stderr: {res.stderr}"
    if absent:
        assert absent not in got


@requires_posix
def test_bash_does_not_offer_hidden_flags(kn, tmp_path):
    bash = needs("bash")
    path = script_file(kn, "bash", tmp_path)
    probe = (
        f'source "{path}" && '
        "COMP_WORDS=(keenable fetch https://example.com --); COMP_CWORD=3; "
        "_keenable keenable -- https://example.com; "
        'echo "${COMPREPLY[*]}"'
    )
    res = subprocess.run([bash, "--norc", "--noprofile", "-c", probe], capture_output=True, text=True)
    assert res.returncode == 0, res.stderr
    flags = res.stdout.split()
    assert "--max-age-hours" in flags, flags
    assert "--live" not in flags, "the hidden, deprecated --live is completed"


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
