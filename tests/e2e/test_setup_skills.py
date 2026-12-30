"""`keenable setup skills`: installs the embedded agent skills into coding
agents' skills folders, records what it wrote, and removes exactly that.

Local file work under an isolated KEENABLE_HOME; no API calls.
"""

import hashlib
import importlib.util
import json
import os
from pathlib import Path

import pytest

pytestmark = pytest.mark.offline

SKILLS = ["keenable", "keenable-search", "keenable-fetch", "keenable-research", "keenable-docs-lookup", "keenable-monitors"]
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
    assert "Codex, Grok Build" in res.err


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
    assert (theirs / "SKILL.md").read_bytes() == (REPO_SKILLS / "keenable" / "SKILL.md").read_bytes()


def test_an_update_backs_up_an_edited_skill_file(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", key=False).code == 0
    skill = home / ".claude" / "skills" / "keenable" / "SKILL.md"
    skill.write_text("my own version")

    dry = mcp("setup", "skills", "--dry-run", key=False)
    assert "SKILL.md may hold your edits" in " ".join(dry.err.split())
    assert not (home / ".keenable" / "skill-backups").exists()

    res = mcp("setup", "skills", "--yes", key=False)
    assert res.code == 0, res.err
    assert "skill-backups" in res.err
    assert skill.read_bytes() == (REPO_SKILLS / "keenable" / "SKILL.md").read_bytes()
    kept = [p for p in (home / ".keenable" / "skill-backups").rglob("*") if p.is_file()]
    assert [p.read_text() for p in kept] == ["my own version"]


@pytest.mark.skipif(os.name != "posix", reason="symlinks")
def test_a_linked_backup_folder_is_refused_and_the_edit_kept(mcp, tmp_path):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", key=False).code == 0
    skill = home / ".claude" / "skills" / "keenable" / "SKILL.md"
    skill.write_text("my own version")
    shared = tmp_path / "shared"
    shared.mkdir()
    (home / ".keenable" / "skill-backups").symlink_to(shared)

    res = mcp("setup", "skills", "--yes", key=False)
    assert res.code == 1
    assert "is a link" in " ".join(res.err.split())
    assert skill.read_text() == "my own version"
    assert list(shared.iterdir()) == []


@pytest.mark.skipif(os.name != "posix", reason="uses ulimit")
def test_a_failed_backup_still_names_the_copies_already_made(mcp, tmp_path):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", key=False).code == 0
    folder = home / ".claude" / "skills" / "keenable"
    first, second = folder / "SKILL.md", folder / "rules" / "install.md"
    first.write_text("my own version")
    second.write_text("x" * 600_000)
    # No file may grow past 256 KiB, so the second copy fails.
    limited = tmp_path / "limited"
    limited.write_text(f"#!/bin/bash\ntrap '' XFSZ\nulimit -f 256\nexec '{mcp.bin}' \"$@\"\n")
    limited.chmod(0o755)

    res = type(mcp)(mcp.home, bin=str(limited))("setup", "skills", "--yes", key=False)
    assert res.code == 1
    copied = " ".join(res.err.split()).split("Copied to ")[1]
    assert "keenable/SKILL.md" in copied
    assert "keenable/rules/install.md" not in copied
    kept = [p for p in (home / ".keenable" / "skill-backups").rglob("*") if p.is_file()]
    assert [p.read_text() for p in kept] == ["my own version"]
    assert first.read_text() == "my own version"
    assert second.read_text() == "x" * 600_000


def test_an_older_versions_text_is_updated_without_a_backup(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", key=False).code == 0
    config_file = home / ".keenable" / "config.json"
    config = json.loads(config_file.read_text())
    record = next(r for r in config["managed_skills"] if r["dir"].endswith("keenable"))
    assert set(record["hashes"]) == set(record["files"])
    # An empty file as an older version's text: its FNV-1a hash is the offset basis.
    (Path(record["dir"]) / "SKILL.md").write_text("")
    record["hashes"]["SKILL.md"] = "cbf29ce484222325"
    config_file.write_text(json.dumps(config))

    res = mcp("setup", "skills", "--yes", key=False)
    assert res.code == 0, res.err
    assert "edits" not in res.err
    assert not (home / ".keenable" / "skill-backups").exists()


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
    cfg["managed_skills"].append({"dir": str(tmp_path), "real": str(tmp_path), "files": ["victim.txt"]})
    cfg_path.write_text(json.dumps(cfg))
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 0, res.err
    assert victim.read_text() == "keep me"
    assert "Ignoring a managed_skills entry" in res.err
    # The tampered record is refused whole: its skill stays installed.
    assert (home / ".claude" / "skills" / "keenable" / "SKILL.md").is_file()


def test_remove_with_an_unreadable_config_is_an_error(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", key=False).code == 0
    (home / ".keenable" / "config.json").write_text("{not json")
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 1
    assert "No skills installed" not in res.err
    assert (home / ".claude" / "skills" / "keenable" / "SKILL.md").is_file()


def test_read_only_runs_write_nothing_on_a_fresh_home(kn_fresh):
    home = Path(kn_fresh.home)
    (home / ".codex").mkdir()
    before = sorted(p.relative_to(home) for p in home.rglob("*"))
    assert kn_fresh("setup", key=False).code == 0
    assert kn_fresh("setup", "skills", "--agent", "codex", "--dry-run", key=False).code == 0
    assert sorted(p.relative_to(home) for p in home.rglob("*")) == before


def test_a_failed_force_never_claims_files_it_did_not_touch(mcp):
    home = Path(mcp.home)
    theirs = home / ".claude" / "skills" / "keenable"
    (theirs / "SKILL.md").mkdir(parents=True)  # a folder where the file goes
    (theirs / "rules").mkdir()
    (theirs / "rules" / "install.md").write_text("my notes")
    res = mcp("setup", "skills", "--yes", "--force", "--agent", "claude-code", key=False)
    assert res.code == 1
    assert "not a plain file" in res.err
    assert mcp("setup", "skills", "--remove", "--yes", key=False).code == 0
    assert (theirs / "rules" / "install.md").read_text() == "my notes"


@pytest.mark.skipif(os.name != "posix", reason="symlinks need no privilege on Unix")
def test_a_linked_file_is_never_written_through(mcp, tmp_path):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", "--agent", "claude-code", key=False).code == 0
    outside = tmp_path / "doc.md"
    outside.write_text("theirs")
    skill_md = home / ".claude" / "skills" / "keenable-search" / "SKILL.md"
    skill_md.unlink()
    skill_md.symlink_to(outside)
    res = mcp("setup", "skills", "--yes", "--agent", "claude-code", key=False)
    assert res.code == 0, res.err
    assert "left alone" in res.err
    assert outside.read_text() == "theirs"
    removed = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert removed.code == 0, removed.err
    assert outside.read_text() == "theirs"
    assert skill_md.is_symlink()


@pytest.mark.skipif(os.name != "posix", reason="symlinks need no privilege on Unix")
def test_remove_leaves_a_redirected_skills_folder_alone(mcp, tmp_path):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", "--agent", "claude-code", key=False).code == 0
    skills = home / ".claude" / "skills"
    source = tmp_path / "dotfiles-skills"
    skills.rename(source)
    skills.symlink_to(source, target_is_directory=True)
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 0, res.err
    assert "resolves to another place" in res.err
    assert (source / "keenable" / "SKILL.md").is_file()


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


def test_skills_allow_only_read_only_commands():
    for skill in SKILLS:
        text = (REPO_SKILLS / skill / "SKILL.md").read_text(encoding="utf-8")
        line = next(l for l in text.splitlines() if l.startswith("allowed-tools:"))
        assert "Bash(keenable *)" not in line
        for word in ("configure-mcp", "reset", "monitors", "logout", "login", "setup"):
            assert word not in line


def _load_render():
    tools = REPO_SKILLS.parent / "tools" / "skill-docs"
    spec = importlib.util.spec_from_file_location("render_skill_docs", tools / "render.py")
    render = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(render)
    return tools, render


def test_the_monitor_steps_equal_the_pinned_docs_file():
    """The text between the markers of keenable-monitors is the docs' monitors-setup.md at the
    pinned commit, rendered for the CLI route. Edit the docs, then tools/skill-docs/render.py."""
    tools, render = _load_render()
    source = (tools / "monitors-setup.md").read_text(encoding="utf-8")
    assert hashlib.sha256(source.encode()).hexdigest() == render.SOURCE_SHA256
    skill = (REPO_SKILLS / "keenable-monitors" / "SKILL.md").read_text(encoding="utf-8")
    assert render.START.format(route="cli") in skill and render.DOCS_COMMIT in skill
    assert render.between(skill, "cli") == render.render(source, "cli")
    assert render.between(skill, "cli").endswith(render.FALLBACK)
    kept = skill.replace(render.between(skill, "cli"), "")
    for section in ("## Sign in", "### Webhook secret", "allowed-tools: Bash(keenable --version)"):
        assert section in kept
    steps = render.between(skill, "cli")
    assert "or newer |" not in steps and "keenable update` first" not in steps


def test_render_write_moves_the_pin_forward():
    """--write finds the start marker of an older pin and replaces it with the current one."""
    _, render = _load_render()
    old = "<!-- monitors-setup:start keenable-external-docs@0000000 route=cli -->"
    skill = f"head\n{old}\n\nold steps\n\n{render.END}\ntail\n"
    out = render.replace_block(skill, "cli", "new steps")
    assert out == f"head\n{render.START.format(route='cli')}\n\nnew steps\n\n{render.END}\ntail\n"
    with pytest.raises(ValueError):
        render.replace_block(skill + old, "cli", "new steps")


def test_a_record_outside_an_agents_skills_folder_is_never_used(mcp, tmp_path):
    home = Path(mcp.home)
    checkout = tmp_path / "work" / "keenable-cli"
    checkout.mkdir(parents=True)
    (checkout / "README.md").write_text("keep me")
    keenable = home / ".keenable"
    keenable.mkdir(exist_ok=True)
    (keenable / "config.json").write_text(json.dumps({"managed_skills": [
        {"dir": str(checkout), "real": str(checkout), "files": ["README.md"]},
    ]}))
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 0, res.err
    assert "Ignoring a managed_skills entry" in res.err
    assert (checkout / "README.md").read_text() == "keep me"


def test_status_reports_drift_in_a_project(mcp, tmp_path):
    project = tmp_path / "proj"
    project.mkdir()
    assert mcp("setup", "skills", "--project", "--agent", "codex", "--yes",
               key=False, cwd=str(project)).code == 0
    (project / ".agents" / "skills" / "keenable-search" / "SKILL.md").write_text("edited")
    res = mcp("setup", key=False)
    assert res.code == 0, res.err
    assert "Project" in res.err and "From another CLI version, or edited: keenable-search" in res.err
    assert "--project" in res.err


def test_a_relative_keenable_home_round_trips(mcp, tmp_path):
    work = tmp_path / "work"
    (work / "sandbox" / ".codex").mkdir(parents=True)
    env = {"KEENABLE_HOME": "sandbox", "HOME": str(work / "sandbox")}
    res = mcp("setup", "skills", "--agent", "codex", "--yes", key=False, env=env, cwd=str(work))
    assert res.code == 0, res.err
    assert (work / "sandbox" / ".agents" / "skills" / "keenable" / "SKILL.md").is_file()
    removed = mcp("setup", "skills", "--remove", "--yes", key=False, env=env, cwd=str(work))
    assert removed.code == 0, removed.err
    assert "No skills installed" not in removed.err
    assert not (work / "sandbox" / ".agents" / "skills" / "keenable").exists()


def test_a_managed_skills_value_that_is_not_a_list_is_an_error(mcp):
    home = Path(mcp.home)
    (home / ".claude").mkdir()
    assert mcp("setup", "skills", "--yes", key=False).code == 0
    cfg_path = home / ".keenable" / "config.json"
    cfg = json.loads(cfg_path.read_text())
    cfg["managed_skills"] = cfg["managed_skills"][0]
    cfg_path.write_text(json.dumps(cfg))
    res = mcp("setup", "skills", "--remove", "--yes", key=False)
    assert res.code == 1
    assert "not a list" in res.err
    assert (home / ".claude" / "skills" / "keenable" / "SKILL.md").is_file()
