"""`keenable setup skills`: installs the embedded agent skills into coding
agents' skills folders, records what it wrote, and removes exactly that.

Local file work under an isolated KEENABLE_HOME; no API calls.
"""

import json
import os
from pathlib import Path

import pytest

pytestmark = pytest.mark.offline

SKILLS = ["keenable", "keenable-search", "keenable-fetch", "keenable-research", "keenable-docs-lookup"]
REPO_SKILLS = Path(__file__).resolve().parents[2] / "skills"


def skill_files(root: Path) -> dict[str, str]:
    """Every file under root, by slash-separated relative path."""
    return {
        p.relative_to(root).as_posix(): p.read_text(encoding="utf-8")
        for p in sorted(root.rglob("*"))
        if p.is_file()
    }


def test_status_without_agents(mcp):
    res = mcp("setup", key=False)
    assert res.code == 0, res.err
    assert "No coding agents detected" in res.err
    assert "keenable setup mcp" in res.err


def test_install_needs_an_agent(mcp):
    res = mcp("setup", "skills", "--yes", key=False)
    assert res.code == 1
    assert "No coding agents detected" in res.err
    assert "--agent" in res.err


def test_install_writes_the_repo_skills_for_detected_agents(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    (home / ".codex").mkdir()
    res = mcp("setup", "skills", "--yes", key=False)
    assert res.code == 0, res.err
    want = skill_files(REPO_SKILLS)
    for root in (home / ".claude" / "skills", home / ".agents" / "skills"):
        assert skill_files(root) == want, f"{root} matches skills/ in the repo"
    # Not detected: nothing written for Cursor.
    assert not (home / ".cursor").exists()

    records = json.loads((home / ".keenable" / "config.json").read_text())["managed_skills"]
    assert len(records) == 2 * len(SKILLS)
    log = (home / ".keenable" / "changes.jsonl").read_text().splitlines()
    assert len(log) == 2 * len(SKILLS)
    assert json.loads(log[0])["command"] == "setup skills"

    again = mcp("setup", "skills", "--yes", key=False)
    assert again.code == 0, again.err
    assert "Nothing to change" in again.err
    status = mcp("setup", key=False)
    assert "up to date" in status.err and "not installed" not in status.err


def test_dry_run_and_no_terminal_change_nothing(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    dry = mcp("setup", "skills", "--dry-run", key=False)
    assert dry.code == 0, dry.err
    assert "keenable: install" in dry.err
    refused = mcp("setup", "skills", key=False)
    assert refused.code == 1
    assert "--yes" in refused.err and "KEENABLE_YES" in refused.err
    assert not (home / ".claude" / "skills").exists()
    assert not (home / ".keenable" / "config.json").exists()


def test_keenable_yes_works_except_for_claude_code_inside_claude_code(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    inside = mcp("setup", "skills", key=False, env={"KEENABLE_YES": "1", "CLAUDECODE": "1"})
    assert inside.code == 1
    assert "KEENABLE_YES" not in inside.err.split("Confirmation needed")[-1]
    assert not (home / ".claude" / "skills").exists()
    ok = mcp("setup", "skills", key=False, env={"KEENABLE_YES": "1"})
    assert ok.code == 0, ok.err
    assert (home / ".claude" / "skills" / "keenable" / "SKILL.md").is_file()


def test_project_scope_shares_the_agents_folder(mcp, tmp_path):
    project = tmp_path / "proj"
    project.mkdir()
    res = mcp(
        "setup", "skills", "--project", "--agent", "codex,cursor,claude-code", "--yes",
        key=False, cwd=str(project),
    )
    assert res.code == 0, res.err
    assert (project / ".agents" / "skills" / "keenable" / "SKILL.md").is_file()
    assert (project / ".claude" / "skills" / "keenable-research" / "SKILL.md").is_file()
    assert "Codex, Cursor" in res.err


def test_foreign_folder_is_left_alone_unless_force(mcp):
    home = Path(mcp.home)
    theirs = home / ".claude" / "skills" / "keenable"
    theirs.mkdir(parents=True)
    (theirs / "SKILL.md").write_text("---\nname: keenable\ndescription: mine\n---\n")
    res = mcp("setup", "skills", "--yes", key=False)
    assert res.code == 0, res.err
    assert "left alone" in res.err
    assert (theirs / "SKILL.md").read_text().endswith("mine\n---\n")
    assert (home / ".claude" / "skills" / "keenable-research" / "SKILL.md").is_file()

    forced = mcp("setup", "skills", "--yes", "--force", key=False)
    assert forced.code == 0, forced.err
    assert (theirs / "SKILL.md").read_text() == (REPO_SKILLS / "keenable" / "SKILL.md").read_text(
        encoding="utf-8"
    )


def test_remove_deletes_only_what_it_wrote(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    (home / ".claude" / "skills" / "other").mkdir(parents=True)
    (home / ".claude" / "skills" / "other" / "SKILL.md").write_text("x")
    assert mcp("setup", "skills", "--yes", key=False).code == 0
    extra = home / ".claude" / "skills" / "keenable" / "notes.md"
    extra.write_text("my notes")

    refused = mcp("setup", "skills", "--remove", key=False)
    assert refused.code == 1
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 0, res.err
    skills = home / ".claude" / "skills"
    assert not (skills / "keenable-research").exists()
    assert not (skills / "keenable" / "SKILL.md").exists()
    assert extra.read_text() == "my notes", "a file keenable didn't write is kept"
    assert (skills / "other" / "SKILL.md").read_text() == "x"
    config = json.loads((home / ".keenable" / "config.json").read_text())
    assert "managed_skills" not in config

    nothing = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert nothing.code == 0
    assert "No skills installed by keenable" in nothing.err


def test_setup_mcp_is_configure_mcp(mcp):
    home = Path(mcp.home)
    (home / ".cursor").mkdir()
    res = mcp("setup", "mcp", "--cursor", "--yes", key=False)
    assert res.code == 0, res.err
    servers = json.loads((home / ".cursor" / "mcp.json").read_text())["mcpServers"]
    assert "keenable" in servers


def test_unknown_agent_is_a_usage_error(mcp):
    res = mcp("setup", "skills", "--agent", "notepad", key=False)
    assert res.code == 2


def test_remove_never_follows_a_tampered_record(mcp, tmp_path):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", "--agent", "claude-code", key=False).code == 0
    victim = tmp_path / "victim.txt"
    victim.write_text("keep me")
    cfg_path = home / ".keenable" / "config.json"
    cfg = json.loads(cfg_path.read_text())
    cfg["managed_skills"][0]["files"].append(str(Path("..") / ".." / ".." / ".." / victim))
    cfg["managed_skills"].append({"dir": str(tmp_path), "files": ["victim.txt"]})
    cfg_path.write_text(json.dumps(cfg))
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 0, res.err
    assert victim.read_text() == "keep me"


@pytest.mark.skipif(os.name != "posix", reason="symlinks need no privilege on Unix")
def test_remove_never_deletes_through_a_symlink(mcp, tmp_path):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", "--agent", "claude-code", key=False).code == 0
    skill = home / ".claude" / "skills" / "keenable-fetch"
    shared = tmp_path / "shared" / "keenable-fetch"
    shared.mkdir(parents=True)
    (shared / "SKILL.md").write_text("theirs")
    for p in sorted(skill.rglob("*"), reverse=True):
        p.unlink() if p.is_file() else p.rmdir()
    skill.rmdir()
    skill.symlink_to(shared, target_is_directory=True)

    status = mcp("setup", key=False)
    assert "keenable-fetch" in status.err
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 0, res.err
    assert (shared / "SKILL.md").read_text() == "theirs"
    assert "link that keenable didn't make" in res.err
